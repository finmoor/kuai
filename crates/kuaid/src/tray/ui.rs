//! 图标进程（`kuai --tray`）：一个看不见的窗口、通知区里的图标、点它出来的菜单。
//!
//! 左键打开 Kuai，右键出菜单。常驻进程给的情况（[`Say`]）从标准输入读，读到头（它退出了）就跟着退出。

use std::cell::RefCell;
use std::io::{BufRead as _, Write as _};
use std::path::Path;
use std::time::Duration;

use anyhow::{Result, bail};
use fr_core::i18n::{Lang, tr};
use fr_core::tf;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetSystemMetricsForDpi,
    MDT_EFFECTIVE_DPI, SetThreadDpiAwarenessContext,
};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NIN_SELECT, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, NOTIFYICONDATAW_0, Shell_NotifyIconW,
    ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    EndMenu, GetMessageW, KillTimer, MSG, MSGFLT_ALLOW, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SM_CXSMICON, SW_SHOWNORMAL, SetForegroundWindow,
    SetTimer, TranslateMessage, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_DISPLAYCHANGE,
    WM_DRAWITEM, WM_MEASUREITEM, WM_NULL, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
};

use super::icon::{Icon, badged};
use super::menu::{self, Mark, Row, glyph};
use super::{App, Do, Say, State};

/// 图标上的鼠标、键盘操作
const WM_TRAY: u32 = WM_APP + 1;
/// 常驻进程给了新的：参数是一个盒子
const WM_SAY: u32 = WM_APP + 2;
/// 用键盘选中图标（`shellapi.h`）
const NIN_KEYSELECT: u32 = NIN_SELECT + 1;
/// 图标没挂上（登录时资源管理器还没起来），隔这么久再试
const AGAIN: Duration = Duration::from_secs(2);
/// 有会话等人处理：图标上的圆点、菜单里那一行前面的
const AMBER: u32 = 0xe8930c;

/// 菜单各行的编号。
mod id {
    pub const OPEN: usize = 1;
    pub const BROWSE: usize = 2;
    pub const AWAKE: usize = 3;
    pub const SLEEP: usize = 4;
    pub const LOG: usize = 5;
    pub const RESTART: usize = 6;
    pub const CLOSE: usize = 7;
}

#[derive(Default)]
struct Tray {
    state: State,
    /// 挂上了
    added: bool,
    /// 现在的图标：有没有圆点，换下来的要释放
    icon: Option<(bool, Icon)>,
    /// 资源管理器（重新）起来时发的消息
    created: u32,
}

thread_local! {
    static TRAY: RefCell<Tray> = RefCell::default();
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// `kuai --tray`。
pub fn run() -> Result<()> {
    crate::cli::set_lang();
    let _ = std::env::set_current_dir(crate::dirs::home_dir());
    let name = wide("KuaiTray");
    // SAFETY: 照系统接口的要求填，名字活到调用以后
    let hwnd = unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let mut class: WNDCLASSW = std::mem::zeroed();
        class.lpfnWndProc = Some(on_message);
        class.hInstance = GetModuleHandleW(std::ptr::null());
        class.lpszClassName = name.as_ptr();
        RegisterClassW(&class);
        // 普通的窗口（不是只收消息的）：资源管理器重新起来的广播只发给它们
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            name.as_ptr(),
            name.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            class.hInstance,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        bail!("建不了窗口：{}", std::io::Error::last_os_error());
    }
    // SAFETY: 名字以 0 结尾，窗口有效
    let created = unsafe {
        let created = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        // 以管理员身份运行时，资源管理器发来的这两样默认收不到
        for message in [created, WM_TRAY] {
            ChangeWindowMessageFilterEx(hwnd, message, MSGFLT_ALLOW, std::ptr::null_mut());
        }
        created
    };
    TRAY.with_borrow_mut(|tray| tray.created = created);
    follow_theme();
    listen(hwnd);
    // SAFETY: 平常的消息循环
    unsafe {
        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

/// 读常驻进程给的，交给窗口；读到头了叫窗口关掉。
fn listen(hwnd: HWND) {
    let to = hwnd as usize;
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            let Ok(said) = serde_json::from_str::<Say>(&line) else {
                continue;
            };
            let said = Box::into_raw(Box::new(said));
            // SAFETY: 盒子由收的那头接手；没发出去就自己收回来
            unsafe {
                if PostMessageW(to as HWND, WM_SAY, 0, said as LPARAM) == 0 {
                    drop(Box::from_raw(said));
                }
            }
        }
        // SAFETY: 只是发消息
        unsafe { PostMessageW(to as HWND, WM_CLOSE, 0, 0) };
    });
}

/// 交给常驻进程办。
fn tell(what: &Do) {
    if let Ok(line) = serde_json::to_string(what) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{line}").and_then(|()| out.flush());
    }
}

unsafe extern "system" fn on_message(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_SAY => {
            // SAFETY: `listen` 发来的盒子，只接手一次
            match *unsafe { Box::from_raw(l as *mut Say) } {
                Say::State(state) => {
                    TRAY.with_borrow_mut(|tray| tray.state = state);
                    refresh(hwnd);
                }
                Say::Browse(url) => browse(&url),
            }
        }
        // 图标上：低 16 位是哪种操作，坐标在另一个参数里
        WM_TRAY => match (l & 0xffff) as u32 {
            NIN_SELECT | NIN_KEYSELECT => match App::read() {
                Some(app) => open(&app.exe),
                None => show_menu(hwnd, at(w)),
            },
            WM_CONTEXTMENU => show_menu(hwnd, at(w)),
            _ => {}
        },
        WM_MEASUREITEM => {
            // SAFETY: 只有我们的菜单会发这个
            unsafe { menu::measure(l as *mut _) };
            return 1;
        }
        WM_DRAWITEM => {
            // SAFETY: 同上
            unsafe { menu::draw(l as *const _) };
            return 1;
        }
        // 没挂上的再试
        WM_TIMER => {
            // SAFETY: 自己设的，用完就停
            unsafe { KillTimer(hwnd, w) };
            refresh(hwnd);
        }
        // 缩放可能变了，图标照新的大小换
        WM_DISPLAYCHANGE => {
            TRAY.with_borrow_mut(|tray| tray.icon = None);
            refresh(hwnd);
        }
        WM_CLOSE => {
            // SAFETY: 菜单开着就收起来，窗口是我们的
            unsafe {
                EndMenu();
                DestroyWindow(hwnd);
            }
        }
        WM_DESTROY => {
            let data = notice(hwnd);
            // SAFETY: 结构体填好了
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &data);
                PostQuitMessage(0);
            }
        }
        _ if message != 0 && message == TRAY.with_borrow(|tray| tray.created) => {
            TRAY.with_borrow_mut(|tray| tray.added = false);
            refresh(hwnd);
        }
        // SAFETY: 别的照系统的办
        _ => return unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
    0
}

/// 消息里的屏幕坐标：低 16 位是横的，都带正负号。
fn at(w: WPARAM) -> POINT {
    POINT {
        x: i32::from(w as u16 as i16),
        y: i32::from((w >> 16) as u16 as i16),
    }
}

fn notice(hwnd: HWND) -> NOTIFYICONDATAW {
    // SAFETY: 全零是合法初值
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = 1;
    data
}

/// 图标、悬停提示照现在的情况；没挂上就挂上，挂不上过一会儿再试。
///
/// 和资源管理器说话时可能插进来别的消息，再进到这里：说话时不占着 [`TRAY`]。
fn refresh(hwnd: HWND) {
    speak();
    let (state, was, dotted) = TRAY.with_borrow_mut(|tray| {
        let dotted = tray.state.waiting > 0;
        let old = (tray.icon.as_ref()).is_none_or(|(now, _)| *now != dotted);
        (tray.state.clone(), tray.added, old.then_some(dotted))
    });
    // 常驻进程还没说过话
    if state.version.is_empty() {
        return;
    }
    let mut data = notice(hwnd);
    data.uFlags = NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP | NIF_ICON;
    data.uCallbackMessage = WM_TRAY;
    // 换下来的图标：换上新的以后才能释放
    let mut _old = None;
    if let Some(dotted) = dotted {
        // SAFETY: 只问系统
        let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi_at(POINT { x: 0, y: 0 })) };
        let icon = badged(size, dotted.then_some(AMBER)).map(|icon| (dotted, icon));
        _old = TRAY.with_borrow_mut(|tray| std::mem::replace(&mut tray.icon, icon));
    }
    data.hIcon = TRAY
        .with_borrow(|tray| (tray.icon.as_ref()).map_or(std::ptr::null_mut(), |(_, icon)| icon.0));
    let tip = wide(&tip(&state));
    let len = tip.len().min(data.szTip.len()) - 1;
    data.szTip[..len].copy_from_slice(&tip[..len]);
    // SAFETY: 结构体填好了
    let added = unsafe {
        let mut added = was && Shell_NotifyIconW(NIM_MODIFY, &data) != 0;
        if !added {
            // 以前那个（资源管理器没重新起来过的话）还在就先去掉
            Shell_NotifyIconW(NIM_DELETE, &data);
            added = Shell_NotifyIconW(NIM_ADD, &data) != 0;
            data.Anonymous = NOTIFYICONDATAW_0 {
                uVersion: NOTIFYICON_VERSION_4,
            };
            match added {
                true => drop(Shell_NotifyIconW(NIM_SETVERSION, &data)),
                false => drop(SetTimer(hwnd, 1, AGAIN.as_millis() as u32, None)),
            }
        }
        added
    };
    TRAY.with_borrow_mut(|tray| tray.added = added);
}

/// 用 Kuai 界面的语言说话；没有 Kuai 的照系统。
fn speak() {
    if let Some(lang) = App::read().and_then(|app| Lang::parse(&app.lang)) {
        fr_core::i18n::set_lang(lang);
    }
}

fn dpi_at(point: POINT) -> u32 {
    let (mut x, mut y) = (0, 0);
    // SAFETY: 两个指针在调用期间有效
    let got = unsafe {
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTOPRIMARY);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y)
    };
    if got == 0 && x > 0 { x } else { 96 }
}

fn show_menu(hwnd: HWND, point: POINT) {
    speak();
    follow_theme();
    let state = TRAY.with_borrow(|tray| tray.state.clone());
    let app = App::read();
    let rows = rows(&state, app.is_some(), now());
    // SAFETY: 窗口有效。不先把它叫到前面，点别处菜单关不掉；之后发一条空消息，下一次才弹得出来（系统的老规矩）
    let picked = unsafe {
        SetForegroundWindow(hwnd);
        let picked = menu::pick(hwnd, &rows, point, dpi_at(point), dark());
        PostMessageW(hwnd, WM_NULL, 0, 0);
        picked
    };
    match picked {
        Some(id::OPEN) => {
            if let Some(app) = app {
                open(&app.exe);
            }
        }
        Some(id::BROWSE) => tell(&Do::Browse),
        Some(id::AWAKE) => tell(&Do::Awake(!state.awake)),
        Some(id::SLEEP) => tell(&Do::Sleep(!state.sleep)),
        Some(id::LOG) => shell(&state.log.to_string_lossy()),
        Some(id::RESTART) => tell(&Do::Restart),
        Some(id::CLOSE) => tell(&Do::Close),
        _ => {}
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// 悬停提示：名称，下面是要留意的。
fn tip(state: &State) -> String {
    let mut parts = vec![tf!("{n} 个会话", n = state.sessions)];
    if state.waiting > 0 {
        parts.push(tf!("{n} 个等待确认", n = state.waiting));
    } else if state.working > 0 {
        parts.push(tf!("{n} 个正在工作", n = state.working));
    }
    format!("{}\n{}", tr("Kuai 常驻进程"), parts.join(" · "))
}

fn rows(state: &State, app: bool, now: u64) -> Vec<Row> {
    let item = |id: usize, mark: Mark, text: String| Row::Item {
        id,
        mark,
        text,
        main: false,
        danger: false,
        switch: None,
    };
    let mut facts = vec![
        tf!(
            "已运行 {time}",
            time = crate::cli::out::span(now.saturating_sub(state.since))
        ),
        tf!("{n} 个会话", n = state.sessions),
    ];
    if state.working > 0 {
        facts.push(tf!("{n} 个正在工作", n = state.working));
    }
    let mut rows = vec![
        Row::Head {
            title: format!("{} {}", tr("Kuai 常驻进程"), state.version),
            note: facts.join(" · "),
        },
        Row::Rule,
    ];
    if app {
        // 等人处理的点了也是打开 Kuai：它的左栏把这些排在最前面
        if state.waiting > 0 {
            let text = tf!("{n} 个会话等待确认", n = state.waiting);
            rows.push(item(id::OPEN, Mark::Dot(AMBER), text));
        }
        rows.push(Row::Item {
            id: id::OPEN,
            mark: Mark::Logo,
            text: tr("打开 Kuai").into(),
            main: true,
            danger: false,
            switch: None,
        });
    }
    if state.web {
        let text = tr("在浏览器中打开").to_string();
        rows.push(item(id::BROWSE, Mark::Glyph(glyph::GLOBE), text));
    }
    if app || state.web {
        rows.push(Row::Rule);
    }
    let switch = |id: usize, mark: char, text: &str, on: bool| Row::Item {
        id,
        mark: Mark::Glyph(mark),
        text: text.into(),
        main: false,
        danger: false,
        switch: Some(on),
    };
    let mut lost = Vec::new();
    if state.alive > 0 {
        lost.push(Row::Note(tf!("将结束 {n} 个终端", n = state.alive)));
    }
    if state.agents > 0 {
        lost.push(Row::Note(tr("其中的 AI 会话转为休眠，启动后可恢复").into()));
    }
    if state.tasks > 0 {
        lost.push(Row::Note(tf!("{n} 个定时任务停止运行", n = state.tasks)));
    }
    if !lost.is_empty() {
        lost.push(Row::Rule);
    }
    lost.push(Row::Item {
        id: id::CLOSE,
        mark: Mark::Glyph(glyph::POWER),
        text: tr("关闭常驻进程").into(),
        main: false,
        danger: true,
        switch: None,
    });
    rows.extend([
        switch(
            id::AWAKE,
            glyph::SUN,
            tr("AI 工作时阻止系统睡眠"),
            state.awake,
        ),
        switch(
            id::SLEEP,
            glyph::MOON,
            tr("休眠闲置的 AI 会话"),
            state.sleep,
        ),
        Row::Rule,
        item(id::LOG, Mark::Glyph(glyph::PAGE), tr("查看日志").into()),
        item(id::RESTART, Mark::Glyph(glyph::RESTART), tr("重启").into()),
        Row::More {
            mark: Mark::Glyph(glyph::POWER),
            text: fr_core::i18n::trc("常驻进程", "关闭").into(),
            rows: lost,
        },
    ]);
    rows
}

/// 菜单的几种样子，画成图看（见 `menu` 的测试）。
#[cfg(test)]
pub fn samples() -> Vec<(&'static str, Vec<Row>)> {
    let state = State {
        version: "3.2.0".into(),
        since: 0,
        sessions: 5,
        working: 1,
        waiting: 2,
        alive: 4,
        agents: 3,
        tasks: 2,
        awake: true,
        sleep: false,
        web: true,
        log: "kuaid.log".into(),
    };
    fr_core::i18n::set_lang(Lang::Zh);
    let mut main = rows(&state, true, 3 * 3600 + 120);
    let close = match main.pop() {
        Some(Row::More { mark, text, rows }) => {
            let rest = Vec::new();
            main.push(Row::More {
                mark,
                text,
                rows: rest,
            });
            rows
        }
        _ => Vec::new(),
    };
    vec![("main", main), ("close", close)]
}

/// 打开 Kuai：已经在运行的由后启动的那个叫到前面。
fn open(exe: &Path) {
    shell(&exe.to_string_lossy());
}

fn browse(url: &str) {
    if ["http://", "https://"]
        .iter()
        .any(|start| url.starts_with(start))
    {
        shell(url);
    }
}

/// 照双击它那样打开。
fn shell(what: &str) {
    let (verb, what) = (wide("open"), wide(what));
    // SAFETY: 两段文字以 0 结尾
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            what.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
}

/// 系统的应用是不是深色。
fn dark() -> bool {
    let (key, name) = (
        wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
        wide("AppsUseLightTheme"),
    );
    let (mut light, mut size) = (1u32, 4u32);
    // SAFETY: 缓冲区的大小照实给
    let got = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut light).cast(),
            &mut size,
        )
    };
    got == 0 && light == 0
}

/// 菜单的边框、阴影由系统画：让它也跟着系统的浅色深色。这两个函数没有名字、只有编号（资源管理器、记事本
/// 都用），没有的系统就算了。
fn follow_theme() {
    const SET_PREFERRED_APP_MODE: usize = 135;
    const FLUSH_MENU_THEMES: usize = 136;
    const ALLOW_DARK: i32 = 1;
    // SAFETY: 两个函数的参数、返回照各处公开的用法
    unsafe {
        let library = LoadLibraryW(wide("uxtheme.dll").as_ptr());
        if library.is_null() {
            return;
        }
        if let (Some(set), Some(flush)) = (
            GetProcAddress(library, SET_PREFERRED_APP_MODE as *const u8),
            GetProcAddress(library, FLUSH_MENU_THEMES as *const u8),
        ) {
            let set: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set);
            let flush: unsafe extern "system" fn() = std::mem::transmute(flush);
            set(ALLOW_DARK);
            flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(rows: &[Row]) -> Vec<usize> {
        (rows.iter())
            .flat_map(|row| match row {
                Row::Item { id, .. } => vec![*id],
                Row::More { rows, .. } => ids(rows),
                _ => Vec::new(),
            })
            .collect()
    }

    fn notes(rows: &[Row]) -> usize {
        (rows.iter())
            .map(|row| match row {
                Row::Note(_) => 1,
                Row::More { rows, .. } => notes(rows),
                _ => 0,
            })
            .sum()
    }

    #[test]
    fn 菜单里只列做得到的_关闭前写明会结束什么() {
        let mut state = State {
            version: "3.2.0".into(),
            ..State::default()
        };
        let always = [id::AWAKE, id::SLEEP, id::LOG, id::RESTART, id::CLOSE];
        // 这台电脑上没有 Kuai、没开网页、没有会话
        let few = rows(&state, false, 0);
        assert_eq!(ids(&few), always);
        assert_eq!(notes(&few), 0);
        state.web = true;
        state.waiting = 1;
        state.alive = 2;
        assert_eq!(notes(&rows(&state, true, 0)), 1);
        state.agents = 1;
        state.tasks = 1;
        let all = rows(&state, true, 0);
        assert_eq!(
            ids(&all),
            [&[id::OPEN, id::OPEN, id::BROWSE], &always[..]].concat()
        );
        assert_eq!(notes(&all), 3);
        // 等人处理的打开 Kuai 才处理得了：没有 Kuai 就不列
        assert_eq!(
            ids(&rows(&state, false, 0)),
            [&[id::BROWSE], &always[..]].concat()
        );
    }

    #[test]
    fn 屏幕坐标有负的() {
        let point = at(((-20i16 as u16 as usize) << 16) | (-1500i16 as u16 as usize));
        assert_eq!((point.x, point.y), (-1500, -20));
    }
}
