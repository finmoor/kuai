//! Windows：系统自带的 WebView2。
//!
//! 网页装在主窗口的一个子窗口（[`Host`]）里，系统把它画在 GPUI 的画面上面；子窗口摆在哪、什么形状
//! 见 [`crate::layout`]。这里只和系统打交道，什么时候显示、被盖住了怎么办由 [`crate::view`] 定。
//!
//! 系统的回调随时会来（正在调它的接口时也会），所以只往外报 [`Event`]，不直接动界面。挪焦点、关网页
//! 会带出别的窗口消息，不能在 GPUI 更新界面的过程中做：[`Page::focus`]、[`Page::leave`] 由调用方放到
//! 更新之外，关网页靠给子窗口投一条消息（[`CLOSE`]）。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::{ManuallyDrop, size_of};
use std::path::Path;
use std::rc::Rc;
use std::sync::Once;

use fr_core::i18n::tr;
use fr_core::tf;
use fr_ui::win::Hwnd;
use futures::channel::oneshot;
use gpui_kit::{Pixels, Point, RenderImage, Rgba, SharedString, point, px};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Error, HSTRING, Interface as _, PCWSTR, PWSTR, Result, w};

use super::{Enter, Event, Load, Setup};
use crate::layout::{Frame, Rect};
use crate::policy::{Access, STATIC_CSP, STATIC_URL, Verdict, same_page};
use crate::script;

#[cfg(test)]
#[path = "windows_tests.rs"]
mod tests;

/// 去掉选中文字时冒出来的 Edge 小菜单（复制、搜索……）。
const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI";

/// 让子窗口关掉网页再销毁自己。
const CLOSE: u32 = WM_APP + 1;

/// 装没装 WebView2 运行库。
pub(crate) fn installed() -> bool {
    let mut version = PWSTR::null();
    let found =
        unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut version) };
    let version = take_pwstr(version);
    match found {
        Ok(()) if !version.is_empty() => {
            log::info!("WebView2 {version}");
            true
        }
        Ok(()) => false,
        Err(err) => {
            log::info!("WebView2 runtime unavailable: {err}");
            false
        }
    }
}

// ---------- 浏览器环境 ----------

/// 整个程序共用一个：各个网页的进程都在它下面，最后一个网页关掉以后它自己退。
enum Engine {
    Idle,
    /// 正在启动，这几处等着
    Starting(Vec<oneshot::Sender<Result<ICoreWebView2Environment>>>),
    Ready(ICoreWebView2Environment),
}

thread_local! {
    // 不析构：退出时 COM 可能已经关了
    static ENGINE: ManuallyDrop<RefCell<Engine>> = const { ManuallyDrop::new(RefCell::new(Engine::Idle)) };
    /// 各个子窗口的状态，窗口过程按句柄找
    static HOSTS: ManuallyDrop<RefCell<HashMap<isize, Rc<Host>>>> = ManuallyDrop::new(RefCell::default());
}

async fn environment(data: &Path, language: &str) -> Result<ICoreWebView2Environment> {
    let (done, wait) = oneshot::channel();
    let first = ENGINE.with(|engine| {
        let mut engine = engine.borrow_mut();
        match &mut *engine {
            Engine::Ready(env) => {
                let _ = done.send(Ok(env.clone()));
                false
            }
            Engine::Starting(waiting) => {
                waiting.push(done);
                false
            }
            Engine::Idle => {
                *engine = Engine::Starting(vec![done]);
                true
            }
        }
    });
    if first && let Err(err) = start(data, language) {
        started(Err(err));
    }
    wait.await.unwrap_or_else(|_| Err(E_ABORT.into()))
}

fn start(data: &Path, language: &str) -> Result<()> {
    if let Err(err) = std::fs::create_dir_all(data) {
        log::warn!("Could not create web view data directory: {err}");
    }
    let mut args = BROWSER_ARGS.to_string();
    if only_detects_proxy() {
        args += " --no-proxy-server";
    }
    let options = CoreWebView2EnvironmentOptions::default();
    unsafe {
        options.set_language(language.to_string());
        options.set_additional_browser_arguments(args);
    }
    let options: ICoreWebView2EnvironmentOptions = options.into();
    let done = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(|code, env| {
        started(code.and_then(|()| env.ok_or_else(|| E_POINTER.into())));
        Ok(())
    }));
    let data = HSTRING::from(data.as_os_str());
    unsafe { CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &data, &options, &done) }
}

/// 系统没配代理，只开着「自动检测设置」（默认就是）。浏览器的头一个请求会先等它检测完，一两秒，本机的
/// 地址也等；这样的就不用代理。
fn only_detects_proxy() -> bool {
    let mut config = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
    if unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut config) }.is_err() {
        return false;
    }
    let given = [
        config.lpszAutoConfigUrl,
        config.lpszProxy,
        config.lpszProxyBypass,
    ]
    .map(|text| {
        if !text.is_null() {
            let _ = unsafe { GlobalFree(Some(HGLOBAL(text.0.cast()))) };
        }
        !text.is_null()
    });
    config.fAutoDetect.as_bool() && !given[0] && !given[1]
}

fn started(result: Result<ICoreWebView2Environment>) {
    if let Ok(env) = &result
        && let Ok(env) = env.cast::<ICoreWebView2Environment5>()
    {
        // 浏览器进程退了（网页都关了，或者崩了），这个环境就不能再用
        let exited = BrowserProcessExitedEventHandler::create(Box::new(|_, _| {
            forget_environment();
            Ok(())
        }));
        let _ = unsafe { env.add_BrowserProcessExited(&exited, &mut 0) };
    }
    let next = match &result {
        Ok(env) => Engine::Ready(env.clone()),
        Err(_) => Engine::Idle,
    };
    let before = ENGINE.with(|engine| engine.replace(next));
    if let Engine::Starting(waiting) = before {
        for wait in waiting {
            let _ = wait.send(result.clone());
        }
    }
}

fn forget_environment() {
    let before = ENGINE.with(|engine| {
        let mut engine = engine.borrow_mut();
        match &*engine {
            Engine::Ready(_) => Some(std::mem::replace(&mut *engine, Engine::Idle)),
            _ => None,
        }
    });
    drop(before);
}

// ---------- 子窗口 ----------

/// 装网页的子窗口。
struct Host {
    window: HWND,
    parent: HWND,
    web: RefCell<Option<Web>>,
    frame: RefCell<Frame>,
    scale: Cell<f32>,
    shown: Cell<bool>,
    awake: Cell<bool>,
    report: Rc<dyn Fn(Event)>,
}

#[derive(Clone)]
struct Web {
    env: ICoreWebView2Environment,
    controller: ICoreWebView2Controller,
    core: ICoreWebView2,
    rules: Rc<Rules>,
}

/// 这个网页能去哪。
struct Rules {
    access: RefCell<Access>,
    /// 静态网页的内容，载入时现取
    html: RefCell<String>,
    /// 刚拦下的那次整页跳转
    refused: RefCell<Option<Refused>>,
}

struct Refused {
    navigation: u64,
    url: String,
}

impl Host {
    fn new(parent: HWND, report: Rc<dyn Fn(Event)>) -> Result<Rc<Host>> {
        static CLASS: Once = Once::new();
        let class = w!("KuaiWebView");
        CLASS.call_once(|| {
            let class = WNDCLASSW {
                lpfnWndProc: Some(host_proc),
                lpszClassName: class,
                hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
                ..Default::default()
            };
            unsafe { RegisterClassW(&class) };
        });
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class,
                PCWSTR::null(),
                WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                0,
                0,
                1,
                1,
                Some(parent),
                None,
                None,
                None,
            )
        }?;
        let host = Rc::new(Host {
            window,
            parent,
            web: RefCell::default(),
            frame: RefCell::default(),
            scale: Cell::new(0.),
            shown: Cell::new(false),
            awake: Cell::new(true),
            report,
        });
        HOSTS.with(|hosts| hosts.borrow_mut().insert(window.0 as isize, host.clone()));
        Ok(host)
    }

    fn of(window: HWND) -> Option<Rc<Host>> {
        HOSTS.with(|hosts| hosts.borrow().get(&(window.0 as isize)).cloned())
    }

    fn close(&self) {
        let web = self.web.borrow_mut().take();
        if let Some(web) = web
            && let Err(err) = unsafe { web.controller.Close() }
        {
            log::warn!("Could not close web page: {err}");
        }
    }

    /// 网页里按下了鼠标（系统只告诉子窗口的上一级）。
    fn pressed(&self, wparam: WPARAM, lparam: LPARAM) {
        let button = wparam.0 as u32 & 0xffff;
        if !matches!(button, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
            return;
        }
        let area = self.frame.borrow().area;
        let x = i32::from(lparam.0 as i16) + area.left;
        let y = i32::from((lparam.0 >> 16) as i16) + area.top;
        (self.report)(Event::Pressed(self.logical(x, y)));
    }

    fn logical(&self, x: i32, y: i32) -> Point<Pixels> {
        let scale = self.scale.get().max(0.1);
        point(px(x as f32 / scale), px(y as f32 / scale))
    }
}

unsafe extern "system" fn host_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_PARENTNOTIFY => {
            if let Some(host) = Host::of(window) {
                host.pressed(wparam, lparam);
            }
        }
        WM_ERASEBKGND => return LRESULT(1),
        CLOSE => {
            if let Some(host) = Host::of(window) {
                let focused = holds_focus(window);
                host.close();
                if focused {
                    let _ = unsafe { SetFocus(Some(host.parent)) };
                }
            }
            let _ = unsafe { DestroyWindow(window) };
            return LRESULT(0);
        }
        // 主窗口先关了，子窗口跟着没：网页也要关，浏览器进程才退
        WM_DESTROY => {
            if let Some(host) = Host::of(window) {
                host.close();
            }
        }
        WM_NCDESTROY => {
            let host = HOSTS.with(|hosts| hosts.borrow_mut().remove(&(window.0 as isize)));
            drop(host);
        }
        _ => {}
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

// ---------- 网页 ----------

/// 一个打开着的网页。丢掉就关。
pub(crate) struct Page(Rc<Host>);

impl Drop for Page {
    fn drop(&mut self) {
        unsafe {
            let _ = ShowWindow(self.0.window, SW_HIDE);
            let _ = PostMessageW(Some(self.0.window), CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

impl Page {
    pub(crate) async fn open(
        parent: Hwnd,
        setup: Setup,
        report: Rc<dyn Fn(Event)>,
    ) -> std::result::Result<Page, String> {
        Self::open_in(HWND(parent.raw() as *mut c_void), setup, report).await
    }

    async fn open_in(
        parent: HWND,
        setup: Setup,
        report: Rc<dyn Fn(Event)>,
    ) -> std::result::Result<Page, String> {
        let page = Page(Host::new(parent, report).map_err(reason)?);
        let env = environment(&setup.data, &setup.language)
            .await
            .map_err(reason)?;
        let controller = controller(&env, page.0.window, &setup)
            .await
            .map_err(reason)?;
        page.adopt(env, controller, &setup).map_err(reason)?;
        Ok(page)
    }

    fn adopt(
        &self,
        env: ICoreWebView2Environment,
        controller: ICoreWebView2Controller,
        setup: &Setup,
    ) -> Result<()> {
        let core = unsafe { controller.CoreWebView2() }?;
        let web = Web {
            env,
            controller,
            core,
            rules: Rc::new(Rules {
                access: RefCell::new(Access::Static),
                html: RefCell::default(),
                refused: RefCell::default(),
            }),
        };
        // 先收下：下面哪一步不成，关窗口时也会把它关掉
        *self.0.web.borrow_mut() = Some(web.clone());
        let Web {
            env,
            controller,
            core,
            rules,
        } = web;
        unsafe {
            if let Ok(controller) = controller.cast::<ICoreWebView2Controller3>() {
                controller.SetBoundsMode(COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS)?;
                controller.SetShouldDetectMonitorScaleChanges(false)?;
            }
            if let Ok(controller) = controller.cast::<ICoreWebView2Controller4>() {
                controller.SetAllowExternalDrop(false)?;
            }
            controller.SetIsVisible(true)?;
        }
        restrict(&core)?;
        self.watch_controller(&controller, setup)?;
        self.watch_core(&core, &rules)?;
        answer(&env, &core, rules)
    }

    /// 焦点、按键。
    fn watch_controller(&self, controller: &ICoreWebView2Controller, setup: &Setup) -> Result<()> {
        let token = &mut 0;
        let (report, window) = (self.0.report.clone(), self.0.window);
        let focused = FocusChangedEventHandler::create(Box::new(move |_, _| {
            // 切窗口时会先来一次、马上又走：留住了的才算
            if holds_focus(window) {
                report(Event::Focused);
            }
            Ok(())
        }));
        let report = self.0.report.clone();
        let leave = MoveFocusRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut reason = COREWEBVIEW2_MOVE_FOCUS_REASON::default();
            unsafe {
                args.Reason(&mut reason)?;
                args.SetHandled(true)?;
            }
            let forward = reason != COREWEBVIEW2_MOVE_FOCUS_REASON_PREVIOUS;
            report(Event::TabbedOut { forward });
            Ok(())
        }));
        let (report, keys) = (self.0.report.clone(), setup.keys.clone());
        let pressed = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
            let mut key = 0;
            unsafe {
                args.KeyEventKind(&mut kind)?;
                args.VirtualKey(&mut key)?;
            }
            let down = kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN;
            if let Some(name) = down.then(|| pressed_name(key as u16)).flatten()
                && keys.borrow().contains(&name)
            {
                unsafe { args.SetHandled(true) }?;
                report(Event::Key(name));
            }
            Ok(())
        }));
        unsafe {
            controller.add_GotFocus(&focused, token)?;
            controller.add_MoveFocusRequested(&leave, token)?;
            controller.add_AcceleratorKeyPressed(&pressed, token)
        }
    }

    /// 跳转、新窗口、下载、权限，载入到哪了。
    fn watch_core(&self, core: &ICoreWebView2, rules: &Rc<Rules>) -> Result<()> {
        let token = &mut 0;
        let (report, to) = (self.0.report.clone(), rules.clone());
        let navigate = NavigationStartingEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let url = text(|url| unsafe { args.Uri(url) })?;
            let user = flag(|user| unsafe { args.IsUserInitiated(user) })?;
            let verdict = to.access.borrow().navigate(&url, user);
            if verdict != Verdict::Allow {
                *to.refused.borrow_mut() = Some(Refused {
                    navigation: number(|id| unsafe { args.NavigationId(id) })?,
                    url: url.clone(),
                });
                unsafe { args.SetCancel(true) }?;
            }
            if verdict == Verdict::External {
                report(Event::Open(url));
            }
            Ok(())
        }));
        let to = rules.clone();
        let frame = NavigationStartingEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let url = text(|url| unsafe { args.Uri(url) })?;
            match to.access.borrow().frame(&url) {
                Verdict::Allow => Ok(()),
                _ => unsafe { args.SetCancel(true) },
            }
        }));
        let (report, to) = (self.0.report.clone(), rules.clone());
        let popup = NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            unsafe { args.SetHandled(true) }?;
            let url = text(|url| unsafe { args.Uri(url) })?;
            let user = flag(|user| unsafe { args.IsUserInitiated(user) })?;
            if to.access.borrow().popup(&url, user) == Verdict::External {
                report(Event::Open(url));
            }
            Ok(())
        }));
        let report = self.0.report.clone();
        let loading = ContentLoadingEventHandler::create(Box::new(move |_, _| {
            report(Event::Load(Load::Started));
            Ok(())
        }));
        let report = self.0.report.clone();
        let parsed = DOMContentLoadedEventHandler::create(Box::new(move |_, _| {
            report(Event::Load(Load::Parsed));
            Ok(())
        }));
        let (report, to) = (self.0.report.clone(), rules.clone());
        let completed = NavigationCompletedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            // 自己拦下的也会报一次没成
            let id = number(|id| unsafe { args.NavigationId(id) })?;
            let refused = |it: &mut Refused| it.navigation == id;
            if to.refused.borrow_mut().take_if(refused).is_some() {
                return Ok(());
            }
            let done = flag(|done| unsafe { args.IsSuccess(done) })?;
            let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
            unsafe { args.WebErrorStatus(&mut status) }?;
            let mut code = 0;
            if let Ok(args) = args.cast::<ICoreWebView2NavigationCompletedEventArgs2>() {
                unsafe { args.HttpStatusCode(&mut code) }?;
            }
            // 又点了别的、中途换走的不算没打开；服务器回了话的（404 之类），照它回的显示
            let failed =
                !done && code == 0 && status != COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED;
            match failed {
                true => report(Event::Load(Load::Failed(status_text(status)))),
                false => report(Event::Load(Load::Done)),
            }
            Ok(())
        }));
        let permission = PermissionRequestedEventHandler::create(Box::new(|_, args| {
            let Some(args) = args else { return Ok(()) };
            unsafe { args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY) }?;
            if let Ok(args) = args.cast::<ICoreWebView2PermissionRequestedEventArgs2>() {
                unsafe { args.SetHandled(true) }?;
            }
            Ok(())
        }));
        let report = self.0.report.clone();
        let failed = ProcessFailedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
            unsafe { args.ProcessFailedKind(&mut kind) }?;
            log::warn!("Web process error: {}", kind.0);
            if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
                forget_environment();
            }
            // 画图、插件这些辅助进程没了，它自己会再起
            if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED
                || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
            {
                report(Event::Crashed);
            }
            Ok(())
        }));
        unsafe {
            core.add_NavigationStarting(&navigate, token)?;
            core.add_FrameNavigationStarting(&frame, token)?;
            core.add_NewWindowRequested(&popup, token)?;
            core.add_ContentLoading(&loading, token)?;
            core.add_NavigationCompleted(&completed, token)?;
            core.add_PermissionRequested(&permission, token)?;
            core.add_ProcessFailed(&failed, token)?;
            if let Ok(core) = core.cast::<ICoreWebView2_2>() {
                core.add_DOMContentLoaded(&parsed, token)?;
            }
        }
        refuse_others(core)
    }

    fn web<R>(&self, f: impl FnOnce(&Web) -> R) -> Option<R> {
        // 先拿出来再调：调的时候可能又绕回这里
        let web = self.0.web.borrow().clone()?;
        Some(f(&web))
    }

    /// 叫网页做一件事，没成的写进日志。
    fn tell(&self, what: &str, f: impl FnOnce(&Web) -> Result<()>) {
        if let Some(Err(err)) = self.web(f) {
            log::warn!("Web view operation {what} failed: {err}");
        }
    }

    /// 显示一份 HTML。
    pub(crate) fn show_html(&self, html: String) -> std::result::Result<(), String> {
        self.web(|web| {
            let first = std::mem::replace(&mut *web.rules.html.borrow_mut(), html).is_empty();
            unsafe {
                match first {
                    true => {
                        ask_for(&web.core, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
                        web.core.Navigate(&HSTRING::from(STATIC_URL))
                    }
                    // 换了内容的停在原来看到的地方
                    false => web.core.Reload(),
                }
            }
        })
        .unwrap_or_else(|| Err(E_ABORT.into()))
        .map_err(reason)
    }

    /// 打开 `url`，只能在 `access` 的范围里走。
    pub(crate) fn show_url(&self, url: &str, access: Access) -> std::result::Result<(), String> {
        self.web(|web| {
            *web.rules.access.borrow_mut() = access.clone();
            ask_for(&web.core, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT)?;
            unsafe {
                web.core.Settings()?.SetIsScriptEnabled(access.scripts())?;
                web.core.Navigate(&HSTRING::from(url))
            }
        })
        .unwrap_or_else(|| Err(E_ABORT.into()))
        .map_err(reason)
    }

    pub(crate) fn reload(&self) {
        self.tell("reload", |web| unsafe { web.core.Reload() });
    }

    /// 往回、往前走一页。没有就返回假。
    pub(crate) fn go(&self, back: bool) -> bool {
        self.web(|web| unsafe {
            let can = flag(|can| match back {
                true => web.core.CanGoBack(can),
                false => web.core.CanGoForward(can),
            });
            if !can.unwrap_or(false) {
                return false;
            }
            match back {
                true => web.core.GoBack(),
                false => web.core.GoForward(),
            }
            .is_ok()
        })
        .unwrap_or(false)
    }

    /// 打开网页自己的查找条。
    pub(crate) fn find(&self) -> bool {
        let start = |web: &Web| -> Result<()> {
            let core = web.core.cast::<ICoreWebView2_28>()?;
            let env = web.env.cast::<ICoreWebView2Environment15>()?;
            let done = FindStartCompletedHandler::create(Box::new(|_| Ok(())));
            unsafe {
                let options = env.CreateFindOptions()?;
                options.SetFindTerm(w!(""))?;
                core.Find()?.Start(&options, &done)
            }
        };
        match self.web(start) {
            Some(Ok(())) => true,
            Some(Err(err)) => {
                log::info!("Could not open the find bar in the web view: {err}");
                false
            }
            None => false,
        }
    }

    /// 从外面跑一小段 Kuai 自己的脚本（网页自己的脚本照旧不跑），结果是 JSON。
    fn run(&self, what: &str, script: &str, done: impl FnOnce(String) + 'static) {
        self.tell(what, |web| {
            let done = ExecuteScriptCompletedHandler::create(Box::new(move |code, json| {
                if code.is_ok() {
                    done(json);
                }
                Ok(())
            }));
            unsafe { web.core.ExecuteScript(&HSTRING::from(script), &done) }
        });
    }

    /// 滚到元素 `id`：它到顶上。
    pub(crate) fn scroll_to(&self, id: &str) {
        self.run("scroll", &script::scroll_to(id), |_| {});
    }

    /// 替人按一下 Ctrl+`key`：网页自己的快捷键听得到。
    pub(crate) fn press_ctrl(&self, key: &str) {
        self.run("key press", &script::press_ctrl(key), |_| {});
    }

    /// 问滚到 `ids`（照先后）里的哪一个了，报 [`Event::Reached`]。
    pub(crate) fn ask_reached(&self, ids: &[SharedString]) {
        let report = self.0.report.clone();
        self.run("reached", &script::reached(ids), move |json| {
            if let Some((at, top)) = script::read_reached(&json) {
                report(Event::Reached { at, top });
            }
        });
    }

    // ---------- 位置、显示 ----------

    /// 主窗口是不是还是它（界面挪到别的窗口去了就不是）。
    pub(crate) fn belongs_to(&self, parent: Hwnd) -> bool {
        self.0.parent.0 as isize == parent.raw()
    }

    /// 摆好位置、形状。
    pub(crate) fn place(&self, frame: &Frame, scale: f32) {
        let before = self.0.frame.replace(frame.clone());
        let rescaled = self.0.scale.replace(scale) != scale;
        let window = self.0.window;
        unsafe {
            if rescaled {
                self.tell("zoom", |web| {
                    let controller = web.controller.cast::<ICoreWebView2Controller3>()?;
                    controller.SetRasterizationScale(f64::from(scale))
                });
            }
            if before.area != frame.area {
                let _ = SetWindowPos(
                    window,
                    None,
                    frame.area.left,
                    frame.area.top,
                    frame.area.width(),
                    frame.area.height(),
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                );
            }
            if before.page != frame.page {
                let page = frame.page;
                self.tell("resize", |web| {
                    web.controller.SetBounds(RECT {
                        left: page.left,
                        top: page.top,
                        right: page.right,
                        bottom: page.bottom,
                    })
                });
            }
            // 形状不跟着大小变，大小变了要重设
            let sized = (before.area.width(), before.area.height())
                != (frame.area.width(), frame.area.height());
            if sized || before.holes != frame.holes || before.corners != frame.corners {
                SetWindowRgn(window, shape(frame), true);
            }
        }
    }

    pub(crate) fn show(&self) {
        if !self.0.shown.replace(true) {
            let _ = unsafe { ShowWindow(self.0.window, SW_SHOWNA) };
        }
    }

    /// 只藏子窗口，网页照样活着。
    pub(crate) fn hide(&self) {
        if self.0.shown.replace(false) {
            let _ = unsafe { ShowWindow(self.0.window, SW_HIDE) };
        }
    }

    pub(crate) fn is_shown(&self) -> bool {
        self.0.shown.get()
    }

    /// 没人看了：不画，停下脚本、定时器。
    pub(crate) fn sleep(&self) {
        if !self.0.awake.replace(false) {
            return;
        }
        self.tell("suspend", |web| unsafe {
            web.controller.SetIsVisible(false)?;
            let done = TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())));
            web.core.cast::<ICoreWebView2_3>()?.TrySuspend(&done)
        });
    }

    pub(crate) fn wake(&self) {
        if self.0.awake.replace(true) {
            return;
        }
        self.tell("resume", |web| unsafe {
            let _ = web.core.cast::<ICoreWebView2_3>()?.Resume();
            web.controller.SetIsVisible(true)
        });
    }

    /// 主窗口挪了地方：网页里的下拉框、输入法的候选框跟着。
    pub(crate) fn moved(&self) {
        self.tell("move with window", |web| unsafe {
            web.controller.NotifyParentWindowPositionChanged()
        });
    }

    /// 现在的样子，在后台线程上拍。拍整个主窗口再裁：洞、圆角外面那些也要。
    pub(crate) fn picture(&self) -> impl FnOnce() -> Option<RenderImage> + Send + 'static {
        let (parent, window) = (self.0.parent.0 as isize, self.0.window.0 as isize);
        move || capture(HWND(parent as *mut c_void), HWND(window as *mut c_void))
    }

    /// 鼠标在网页露着的地方时，它在主窗口里的位置。
    ///
    /// 自己算，不问系统（`WindowFromPoint`）：它会给主窗口发消息，更新界面时接不了。
    pub(crate) fn pointer(&self) -> Option<Point<Pixels>> {
        let mut at = POINT::default();
        unsafe {
            GetCursorPos(&mut at).ok()?;
            ScreenToClient(self.0.parent, &mut at).ok().ok()?;
        }
        let on = self.0.shown.get() && self.0.frame.borrow().shows(at.x, at.y);
        on.then(|| self.0.logical(at.x, at.y))
    }

    // ---------- 样子 ----------

    pub(crate) fn set_dark(&self, dark: bool) {
        let (scheme, name) = match dark {
            true => (COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK, "dark"),
            false => (COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT, "light"),
        };
        self.tell("set theme", |web| unsafe {
            // 只管到它自己的查找条、对话框：不留痕迹的配置里，网页不认这个设置（159 实测），下面另给
            let profile = web.core.cast::<ICoreWebView2_13>()?.Profile()?;
            profile.SetPreferredColorScheme(scheme)?;
            let media =
                format!(r#"{{"features":[{{"name":"prefers-color-scheme","value":"{name}"}}]}}"#);
            let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|code, _| {
                if let Err(err) = code {
                    log::warn!("Could not switch the web view theme: {err}");
                }
                Ok(())
            }));
            let method = w!("Emulation.setEmulatedMedia");
            (web.core).CallDevToolsProtocolMethod(method, &HSTRING::from(media), &done)
        });
    }

    /// 网页没写底色时的底色。
    pub(crate) fn set_ground(&self, ground: Rgba) {
        self.tell("set background color", |web| unsafe {
            let controller = web.controller.cast::<ICoreWebView2Controller2>()?;
            controller.SetDefaultBackgroundColor(color(ground))
        });
    }

    pub(crate) fn set_zoom(&self, zoom: f32) {
        self.tell("set font size", |web| unsafe {
            web.controller.SetZoomFactor(f64::from(zoom))
        });
    }

    // ---------- 焦点 ----------

    pub(crate) fn has_focus(&self) -> bool {
        holds_focus(self.0.window)
    }

    pub(crate) fn focus(&self, how: Enter) {
        let reason = match how {
            Enter::Program => COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC,
            Enter::Forward => COREWEBVIEW2_MOVE_FOCUS_REASON_NEXT,
            Enter::Backward => COREWEBVIEW2_MOVE_FOCUS_REASON_PREVIOUS,
        };
        self.tell("focus", |web| unsafe { web.controller.MoveFocus(reason) });
    }

    /// 焦点在网页里的，还给主窗口。
    pub(crate) fn leave(&self) {
        if self.has_focus() {
            let _ = unsafe { SetFocus(Some(self.0.parent)) };
        }
    }
}

fn holds_focus(window: HWND) -> bool {
    unsafe {
        let focus = GetFocus();
        !focus.is_invalid() && (focus == window || IsChild(window, focus).as_bool())
    }
}

/// 正按着 Tab（带 Shift 的是往回）：焦点是用 Tab 走进来的。
pub(crate) fn tabbing() -> Option<Enter> {
    if !held(VK_TAB) {
        return None;
    }
    Some(match held(VK_SHIFT) {
        true => Enter::Backward,
        false => Enter::Forward,
    })
}

fn held(key: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(i32::from(key.0)) < 0 }
}

// ---------- 设定 ----------

async fn controller(
    env: &ICoreWebView2Environment,
    window: HWND,
    setup: &Setup,
) -> Result<ICoreWebView2Controller> {
    let (done, wait) = oneshot::channel();
    let done = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
        move |code, controller: Option<ICoreWebView2Controller>| {
            let made = code.and_then(|()| controller.ok_or_else(|| E_POINTER.into()));
            // 等的那边已经走了
            if let Err(Ok(controller)) = done.send(made) {
                unsafe { controller.Close() }?;
            }
            Ok(())
        },
    ));
    unsafe {
        let env = env.cast::<ICoreWebView2Environment10>()?;
        let options = env.CreateCoreWebView2ControllerOptions()?;
        // Cookie、存储只在内存里，各用处分开
        options.SetProfileName(&HSTRING::from(setup.space.as_str()))?;
        options.SetIsInPrivateModeEnabled(true)?;
        if let Ok(options) = options.cast::<ICoreWebView2ControllerOptions3>() {
            options.SetDefaultBackgroundColor(color(setup.ground))?;
        }
        env.CreateCoreWebView2ControllerWithOptions(window, &options, &done)?;
    }
    wait.await.unwrap_or_else(|_| Err(E_ABORT.into()))
}

/// 关掉浏览器自己的那些：Kuai 里用不上，或者不该给网页。
fn restrict(core: &ICoreWebView2) -> Result<()> {
    let dev = fr_core::profile::is_dev();
    unsafe {
        let settings = core.Settings()?;
        settings.SetIsScriptEnabled(false)?;
        settings.SetIsWebMessageEnabled(false)?;
        settings.SetAreHostObjectsAllowed(false)?;
        settings.SetIsBuiltInErrorPageEnabled(false)?;
        settings.SetIsStatusBarEnabled(false)?;
        settings.SetAreDefaultContextMenusEnabled(dev)?;
        settings.SetAreDevToolsEnabled(dev)?;
        if let Ok(settings) = settings.cast::<ICoreWebView2Settings3>() {
            settings.SetAreBrowserAcceleratorKeysEnabled(false)?;
        }
        if let Ok(settings) = settings.cast::<ICoreWebView2Settings4>() {
            settings.SetIsPasswordAutosaveEnabled(false)?;
            settings.SetIsGeneralAutofillEnabled(false)?;
        }
        if let Ok(settings) = settings.cast::<ICoreWebView2Settings5>() {
            settings.SetIsPinchZoomEnabled(false)?;
        }
        if let Ok(settings) = settings.cast::<ICoreWebView2Settings6>() {
            settings.SetIsSwipeNavigationEnabled(false)?;
        }
        // 只开本机的内容，不拿地址去问微软
        if let Ok(settings) = settings.cast::<ICoreWebView2Settings8>() {
            settings.SetIsReputationCheckingRequired(false)?;
        }
    }
    Ok(())
}

/// 下载、登录框、外部程序的协议、录屏：都不给。
fn refuse_others(core: &ICoreWebView2) -> Result<()> {
    let token = &mut 0;
    unsafe {
        if let Ok(core) = core.cast::<ICoreWebView2_4>() {
            let download = DownloadStartingEventHandler::create(Box::new(|_, args| {
                let Some(args) = args else { return Ok(()) };
                args.SetCancel(true)?;
                args.SetHandled(true)
            }));
            core.add_DownloadStarting(&download, token)?;
        }
        if let Ok(core) = core.cast::<ICoreWebView2_10>() {
            let login = BasicAuthenticationRequestedEventHandler::create(Box::new(|_, args| {
                args.map_or(Ok(()), |args| args.SetCancel(true))
            }));
            core.add_BasicAuthenticationRequested(&login, token)?;
        }
        if let Ok(core) = core.cast::<ICoreWebView2_18>() {
            let launch = LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, args| {
                args.map_or(Ok(()), |args| args.SetCancel(true))
            }));
            core.add_LaunchingExternalUriScheme(&launch, token)?;
        }
        if let Ok(core) = core.cast::<ICoreWebView2_27>() {
            let record = ScreenCaptureStartingEventHandler::create(Box::new(|_, args| {
                args.map_or(Ok(()), |args| args.SetCancel(true))
            }));
            core.add_ScreenCaptureStarting(&record, token)?;
        }
    }
    Ok(())
}

/// 这一类请求发出去之前先来问（见 [`answer`]）。
fn ask_for(core: &ICoreWebView2, kind: COREWEBVIEW2_WEB_RESOURCE_CONTEXT) -> Result<()> {
    unsafe { core.AddWebResourceRequestedFilter(w!("*"), kind) }
}

/// 替网络回话：静态网页的内容由 Kuai 直接给，它再要什么都不给；活的网页只挡拦下的那次整页跳转。
///
/// 光取消跳转不够：请求照样发出去，对方连不上时，错误页会把原来的网页换掉（159 实测）。回「没有内容」
/// 的，网页停在原处。
fn answer(env: &ICoreWebView2Environment, core: &ICoreWebView2, rules: Rc<Rules>) -> Result<()> {
    let env = env.clone();
    let answer = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let request = unsafe { args.Request() }?;
        let url = text(|url| unsafe { request.Uri(url) })?;
        let own = *rules.access.borrow() == Access::Static;
        if own && url == STATIC_URL {
            let headers = format!(
                "Content-Type: text/html; charset=utf-8\r\n\
                 Content-Security-Policy: {STATIC_CSP}\r\n\
                 Referrer-Policy: no-referrer\r\n\
                 Cache-Control: no-store"
            );
            let headers = HSTRING::from(headers);
            let body = unsafe { SHCreateMemStream(Some(rules.html.borrow().as_bytes())) };
            let page =
                unsafe { env.CreateWebResourceResponse(body.as_ref(), 200, w!("OK"), &headers) }?;
            return unsafe { args.SetResponse(&page) };
        }
        let refused = |it: &Refused| same_page(&it.url, &url);
        if own || rules.refused.borrow().as_ref().is_some_and(refused) {
            let nothing = unsafe {
                env.CreateWebResourceResponse(None, 204, w!("No Content"), PCWSTR::null())
            }?;
            return unsafe { args.SetResponse(&nothing) };
        }
        Ok(())
    }));
    unsafe { core.add_WebResourceRequested(&answer, &mut 0) }
}

// ---------- 小工具 ----------

fn text(get: impl FnOnce(*mut PWSTR) -> Result<()>) -> Result<String> {
    let mut text = PWSTR::null();
    get(&mut text)?;
    Ok(take_pwstr(text))
}

fn flag(get: impl FnOnce(*mut BOOL) -> Result<()>) -> Result<bool> {
    let mut value = BOOL::default();
    get(&mut value)?;
    Ok(value.as_bool())
}

fn number(get: impl FnOnce(*mut u64) -> Result<()>) -> Result<u64> {
    let mut value = 0;
    get(&mut value)?;
    Ok(value)
}

fn color(color: Rgba) -> COREWEBVIEW2_COLOR {
    let byte = |value: f32| (value.clamp(0., 1.) * 255.).round() as u8;
    COREWEBVIEW2_COLOR {
        A: 255,
        R: byte(color.r),
        G: byte(color.g),
        B: byte(color.b),
    }
}

fn reason(err: Error) -> String {
    log::warn!("WebView2: {err}");
    match err.code() {
        E_NOINTERFACE => tr("WebView2 版本过低").into(),
        code => format!("{}（{:#010x}）", err.message().trim(), code.0),
    }
}

fn status_text(status: COREWEBVIEW2_WEB_ERROR_STATUS) -> String {
    match status {
        COREWEBVIEW2_WEB_ERROR_STATUS_TIMEOUT => tr("连接超时").into(),
        COREWEBVIEW2_WEB_ERROR_STATUS_SERVER_UNREACHABLE
        | COREWEBVIEW2_WEB_ERROR_STATUS_CANNOT_CONNECT
        | COREWEBVIEW2_WEB_ERROR_STATUS_HOST_NAME_NOT_RESOLVED => tr("无法连接").into(),
        COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED
        | COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_RESET
        | COREWEBVIEW2_WEB_ERROR_STATUS_DISCONNECTED => tr("连接已断开").into(),
        other => tf!("错误码 {code}", code = other.0),
    }
}

/// 子窗口的形状。整块方的是 None。
fn shape(frame: &Frame) -> Option<HRGN> {
    if frame.holes.is_empty() && frame.corners == [0; 4] {
        return None;
    }
    let (width, height) = (frame.area.width(), frame.area.height());
    unsafe {
        let whole = CreateRectRgn(0, 0, width, height);
        let cut = |piece: HRGN| {
            CombineRgn(Some(whole), Some(whole), Some(piece), RGN_DIFF);
            let _ = DeleteObject(piece.into());
        };
        let [top_left, top_right, bottom_right, bottom_left] = frame.corners;
        // 每个角：方块里去掉圆的那部分，剩下的切掉。圆的外框比坐标多算一格才对称
        for (radius, left, top) in [
            (top_left, 0, 0),
            (top_right, width - top_right, 0),
            (bottom_right, width - bottom_right, height - bottom_right),
            (bottom_left, 0, height - bottom_left),
        ] {
            if radius <= 0 {
                continue;
            }
            let square = CreateRectRgn(left, top, left + radius, top + radius);
            let x = if left == 0 { 0 } else { width - 2 * radius };
            let y = if top == 0 { 0 } else { height - 2 * radius };
            let disc = CreateEllipticRgn(x, y, x + 2 * radius + 1, y + 2 * radius + 1);
            CombineRgn(Some(square), Some(square), Some(disc), RGN_DIFF);
            let _ = DeleteObject(disc.into());
            cut(square);
        }
        for hole in &frame.holes {
            let Rect {
                left,
                top,
                right,
                bottom,
            } = hole.rect;
            cut(match hole.radius {
                0 => CreateRectRgn(left, top, right, bottom),
                radius => {
                    CreateRoundRectRgn(left, top, right + 1, bottom + 1, 2 * radius, 2 * radius)
                }
            });
        }
        Some(whole)
    }
}

/// 拍下主窗口，裁出 `window` 那一块。
fn capture(parent: HWND, window: HWND) -> Option<RenderImage> {
    unsafe {
        let (mut whole, mut part) = (RECT::default(), RECT::default());
        GetWindowRect(parent, &mut whole).ok()?;
        GetWindowRect(window, &mut part).ok()?;
        let (width, height) = (whole.right - whole.left, whole.bottom - whole.top);
        if width <= 0 || height <= 0 {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // 负的：从上往下排
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let canvas = CreateCompatibleDC(None);
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bitmap = CreateDIBSection(Some(canvas), &info, DIB_RGB_COLORS, &mut bits, None, 0);
        let picture = bitmap.ok().and_then(|bitmap| {
            let before = SelectObject(canvas, bitmap.into());
            // 2 = PW_RENDERFULLCONTENT：连系统合成的那些画面一起
            let printed = PrintWindow(parent, canvas, PRINT_WINDOW_FLAGS(2)).as_bool();
            let _ = GdiFlush();
            let picture = printed
                .then(|| {
                    let len = width as usize * height as usize * 4;
                    let pixels = std::slice::from_raw_parts(bits as *const u8, len);
                    crop(pixels, width, &whole, &part)
                })
                .flatten();
            SelectObject(canvas, before);
            let _ = DeleteObject(bitmap.into());
            picture
        });
        let _ = DeleteDC(canvas);
        picture
    }
}

/// `pixels` 是整个窗口的画面（BGRX，每行 `width` 个点）。
fn crop(pixels: &[u8], width: i32, whole: &RECT, part: &RECT) -> Option<RenderImage> {
    let left = part.left.max(whole.left) - whole.left;
    let top = part.top.max(whole.top) - whole.top;
    let right = part.right.min(whole.right) - whole.left;
    let bottom = part.bottom.min(whole.bottom) - whole.top;
    if right <= left || bottom <= top {
        return None;
    }
    let mut out = Vec::with_capacity(((right - left) * (bottom - top) * 4) as usize);
    for y in top..bottom {
        let at = |x: i32| ((y * width + x) * 4) as usize;
        out.extend_from_slice(pixels.get(at(left)..at(right))?);
    }
    // 系统不填透明度
    for pixel in out.as_chunks_mut::<4>().0 {
        pixel[3] = 255;
    }
    // GPUI 要的也是 BGRA，不用换
    let image = image::RgbaImage::from_raw((right - left) as u32, (bottom - top) as u32, out)?;
    Some(RenderImage::new([image::Frame::new(image)]))
}

/// 正按着的修饰键加上 `key`，写成快捷键的统一写法（见 [`fr_ui::keymap::web_keeps`]）。
fn pressed_name(key: u16) -> Option<String> {
    let name = key_name(key)?;
    let mut out = String::new();
    for (modifier, keys) in [
        ("ctrl-", &[VK_CONTROL][..]),
        ("alt-", &[VK_MENU]),
        ("win-", &[VK_LWIN, VK_RWIN]),
        ("shift-", &[VK_SHIFT]),
    ] {
        if keys.iter().any(|key| held(*key)) {
            out.push_str(modifier);
        }
    }
    Some(out + &name)
}

/// 键的名字，和 GPUI 一样。
fn key_name(key: u16) -> Option<String> {
    let name = match VIRTUAL_KEY(key) {
        VK_SPACE => "space",
        VK_BACK => "backspace",
        VK_RETURN => "enter",
        VK_TAB => "tab",
        VK_UP => "up",
        VK_DOWN => "down",
        VK_LEFT => "left",
        VK_RIGHT => "right",
        VK_HOME => "home",
        VK_END => "end",
        VK_PRIOR => "pageup",
        VK_NEXT => "pagedown",
        VK_BROWSER_BACK => "back",
        VK_BROWSER_FORWARD => "forward",
        VK_ESCAPE => "escape",
        VK_INSERT => "insert",
        VK_DELETE => "delete",
        VK_APPS => "menu",
        VIRTUAL_KEY(code) if (VK_F1.0..=VK_F24.0).contains(&code) => {
            return Some(format!("f{}", code - VK_F1.0 + 1));
        }
        VIRTUAL_KEY(code) => {
            let char = unsafe { MapVirtualKeyW(u32::from(code), MAPVK_VK_TO_CHAR) } & 0xffff;
            let char = char::from_u32(char).filter(|char| !char.is_control())?;
            return Some(char.to_lowercase().to_string());
        }
    };
    Some(name.to_string())
}
