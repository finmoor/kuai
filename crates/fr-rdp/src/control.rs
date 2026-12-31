//! 系统的远程桌面控件（`mstscax.dll`，`mstsc.exe` 用的就是它），装在主窗口的一个子窗口里。
//!
//! - GPUI 的窗口没有重定向位图（`WS_EX_NOREDIRECTIONBITMAP`），控件画在普通子窗口上看不见，所以子窗口是
//!   分层的（`WS_EX_LAYERED`，Windows 8 起子窗口也行）：系统单独给它一块画面。
//! - 控件藏着的时候不要画面，露出来才从头要，会黑一两秒。所以连接的时候就显示着，只是全透明、点得穿
//!   （[`Host::veil`]），连上了、界面要它露面时直接就是好的。
//! - 建控件、连接、改大小都会处理别的窗口消息，不能在 GPUI 更新界面的过程里做：[`Control::open`] 由调用方放到
//!   更新之外，别的靠给子窗口投一条消息，在它的窗口过程里做。
//! - 控件的回调随时会来，只往外报 [`Event`]，不直接动界面。
//! - 键盘、画面在控件自己的线程上，按键不经 GPUI 的消息循环：焦点在它里面时，按键都归远程。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::rc::{Rc, Weak};
use std::sync::Once;

use fr_ui::win::Hwnd;
use fr_webview::child::{Child, holds_focus};
use fr_webview::layout::Frame;
use fr_webview::stage::Native;
use gpui_kit::{Pixels, Point, RenderImage};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{BLACK_BRUSH, GetStockObject, HBRUSH};
use windows::Win32::System::Com::*;
use windows::Win32::System::Ole::*;
use windows::Win32::System::Registry::{HKEY_CLASSES_ROOT, RRF_RT_ANY, RegGetValueW};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, BSTR, Error, GUID, HSTRING, IUnknown, Interface as _, Result, w};

use super::{Event, Plan};
use crate::com::{Heard, IMsTscAxEvents, Late, Raw, Sink, Site};
use crate::reason::{self, End};

/// `MsRdpClient10NotSafeForScripting`、`MsRdpClient9NotSafeForScripting`：新的先试。
const CLASSES: [GUID; 2] = [
    GUID::from_u128(0xa0c63c30_f08d_4ab4_907c_34905d770c7d),
    GUID::from_u128(0x8b918b82_7985_4c24_89df_c33ad2bbfbcd),
];
/// `IMsRdpClientNonScriptable5`，下面几个是它接口表里的位置（照 `mstscax.dll` 的类型库）
const NON_SCRIPTABLE: GUID = GUID::from_u128(0x4f6996d5_d7b1_412c_b0ff_063718566907);
const SHOW_REDIRECTION_WARNING: usize = 17;
const PROMPT_FOR_CREDENTIALS: usize = 19;
const WARN_ABOUT_SENDING_CREDENTIALS: usize = 31;
const WARN_ABOUT_CLIPBOARD: usize = 33;
const CONNECTION_BAR_TEXT: usize = 35;
const MARK_SETTINGS_SECURE: usize = 39;
const PROMPT_ON_CLIENT: usize = 47;
const USE_MULTIMON: usize = 53;
const ALLOW_PROMPTING: usize = 63;
/// `IMsRdpExtendedSettings`
const EXTENDED: GUID = GUID::from_u128(0x302d8188_0052_4807_806a_362b628f9ac5);

/// 投给子窗口的：断开、关掉、销毁自己。
const CLOSE: u32 = WM_APP + 1;
/// 大小变了；头一次有大小时连接。
const SIZED: u32 = WM_APP + 2;
/// 改分辨率前等拖完。
const SETTLED: usize = 1;
const SETTLE_MS: u32 = 250;
/// 连上了还没报登录完成的（要在远程里自己输密码），等这么久也露出来。
const SHOWN: usize = 2;
const SHOW_MS: u32 = 3000;

type Report = Rc<dyn Fn(Event)>;

thread_local! {
    // 不析构：退出时 COM 可能已经关了
    static HOSTS: ManuallyDrop<RefCell<HashMap<isize, Rc<Host>>>> = ManuallyDrop::new(RefCell::default());
}

/// 装控件的子窗口。
struct Host {
    child: Child,
    ocx: RefCell<Option<Rc<Ocx>>>,
    report: RefCell<Report>,
    plan: RefCell<Option<Plan>>,
    /// 控件多大（物理像素）
    size: Cell<(i32, i32)>,
    /// 主窗口的缩放
    scale: Cell<f32>,
    /// 远程现在的分辨率、缩放
    asked: Cell<(i32, i32, u32)>,
    /// 固定的分辨率：不跟着窗口走
    fixed: Cell<Option<(i32, i32)>>,
    /// 铺满所有显示器：全屏由控件自己做
    spread: Cell<bool>,
    /// 报过连上了，还没断
    up: Cell<bool>,
    /// 报过可以露面了
    ready: Cell<bool>,
    /// 显示着，但是透明的
    veiled: Cell<bool>,
}

struct Ocx {
    ole: IOleObject,
    late: Late,
    raw: Raw,
    extended: Raw,
    point: IConnectionPoint,
    cookie: u32,
}

/// 能不能用：系统带着这个控件。看注册表，不去建它：那要线程先初始化过 COM。
pub(crate) fn installed() -> bool {
    CLASSES.iter().any(|class| {
        let path = HSTRING::from(format!("CLSID\\{{{class:?}}}\\InprocServer32"));
        let found =
            unsafe { RegGetValueW(HKEY_CLASSES_ROOT, &path, None, RRF_RT_ANY, None, None, None) };
        found.is_ok()
    })
}

/// 控件自己的连接条，没叫它显示，进全屏时也露几秒（跟着主窗口 `owner` 的）。它几时露由它自己的定时器管，藏不住，
/// 改成全透明、点得穿。
unsafe extern "system" fn hide_bar(window: HWND, owner: LPARAM) -> BOOL {
    let mut name = [0u16; 32];
    unsafe {
        let len = GetClassNameW(window, &mut name) as usize;
        let mine = GetWindow(window, GW_OWNER).is_ok_and(|at| at.0 as isize == owner.0);
        if mine && name[..len] == *w!("BBarWindowClass").as_wide() {
            let style = GetWindowLongPtrW(window, GWL_EXSTYLE);
            let clear = (WS_EX_LAYERED | WS_EX_TRANSPARENT).0 as isize;
            SetWindowLongPtrW(window, GWL_EXSTYLE, style | clear);
            let _ = SetLayeredWindowAttributes(window, COLORREF(0), 0, LWA_ALPHA);
        }
    }
    true.into()
}

impl Host {
    fn of(window: HWND) -> Option<Rc<Host>> {
        HOSTS.with(|hosts| hosts.borrow().get(&(window.0 as isize)).cloned())
    }

    fn report(&self, event: Event) {
        let report = self.report.borrow().clone();
        report(event);
    }

    /// 叫控件做一件事，没成的写进日志。
    fn tell(&self, what: &str, f: impl FnOnce(&Ocx) -> Result<()>) {
        if let Some(ocx) = self.ocx()
            && let Err(err) = f(&ocx)
        {
            log::warn!("Remote desktop control: {what} failed: {err}");
        }
    }

    fn window(&self) -> HWND {
        self.child.window
    }

    /// 先拿出来再调：调的时候可能又绕回这里。
    fn ocx(&self) -> Option<Rc<Ocx>> {
        self.ocx.borrow().clone()
    }

    /// 控件报的事。
    fn heard(&self, id: i32, args: &[i32]) {
        let number = |at: usize| args.get(at).copied().unwrap_or_default();
        match id {
            // 连上了
            2 => {
                self.up.set(true);
                unsafe { SetTimer(Some(self.window()), SHOWN, SHOW_MS, None) };
            }
            // 登录好了；断线后自动连回来了
            3 | 33 => self.shown(),
            4 => self.ended(number(0)),
            10 => log::warn!("Remote desktop control: fatal error {}", number(0)),
            // 出、进全屏（按 Ctrl+Alt+Break）
            8 => self.report(Event::Full(true)),
            9 => self.report(Event::Full(false)),
            // 所有显示器那种全屏是控件自己开的窗口，退出时
            6 => self.report(Event::Full(false)),
            // 按 Ctrl+Alt+← →，焦点从远程出来
            23 => self.report(Event::Released),
            34 => self.report(Event::Again),
            _ => {}
        }
    }

    /// 透明地显示着；`false` 是恢复原样：界面没让它露面的藏起来。
    fn veil(&self, on: bool) {
        if self.veiled.replace(on) == on {
            return;
        }
        let window = self.window();
        unsafe {
            if !on && !self.child.is_shown() {
                let _ = ShowWindow(window, SW_HIDE);
            }
            let alpha = if on { 0 } else { 255 };
            let _ = SetLayeredWindowAttributes(window, COLORREF(0), alpha, LWA_ALPHA);
            // 禁用的子窗口不接鼠标，点到的是它下面的主窗口
            let _ = EnableWindow(window, !on);
            if on {
                let _ = ShowWindow(window, SW_SHOWNA);
            }
        }
    }

    fn shown(&self) {
        let _ = unsafe { KillTimer(Some(self.window()), SHOWN) };
        self.ready.set(true);
        self.report(Event::Up);
        // 连着的时候窗口可能又变过
        unsafe { SetTimer(Some(self.window()), SETTLED, SETTLE_MS, None) };
    }

    fn ended(&self, code: i32) {
        let _ = unsafe { KillTimer(Some(self.window()), SHOWN) };
        let was = self.up.replace(false);
        self.ready.set(false);
        self.veil(false);
        let (mut more, mut text) = (0, String::new());
        if let Some(ocx) = self.ocx() {
            more = ocx.late.number("ExtendedDisconnectReason");
            let args = [code, more].map(|number| VARIANT::from(number as u32));
            let said = ocx.late.call("GetErrorDescription", args);
            text = said.map(|said| said.to_string()).unwrap_or_default();
        }
        log::info!("Remote desktop ended: {code:#x}, {more:#x}");
        self.report(Event::Down(reason::end(code, more, was, &text)));
    }

    /// 大小变了：控件马上跟着，远程的分辨率等停下来再改；头一次有大小时连接。
    fn sized(&self) {
        let (width, height) = self.size.get();
        if width <= 0 || height <= 0 {
            return;
        }
        self.tell("resize", |ocx| unsafe {
            let inside = RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            };
            let place = ocx.ole.cast::<IOleInPlaceObject>()?;
            place.SetObjectRects(&inside, &inside)
        });
        let plan = self.plan.borrow_mut().take();
        match plan {
            Some(plan) => self.dial(&plan),
            None => unsafe {
                SetTimer(Some(self.window()), SETTLED, SETTLE_MS, None);
            },
        }
    }

    /// 远程该用的分辨率、缩放。
    fn wanted(&self) -> (i32, i32, u32) {
        let (width, height) = self.fixed.get().unwrap_or(self.size.get());
        let scale = match self.fixed.get() {
            Some(_) => 1.,
            None => self.scale.get(),
        };
        // 宽要是偶数，两边都有上下限
        let (width, height) = (width.clamp(200, 8192) & !1, height.clamp(200, 8192));
        (width, height, desktop_scale(scale))
    }

    fn settled(&self) {
        let _ = unsafe { KillTimer(Some(self.window()), SETTLED) };
        let wanted = self.wanted();
        if !self.up.get() || self.asked.replace(wanted) == wanted {
            return;
        }
        let (width, height, scale) = wanted;
        let numbers = [
            width as u32,
            height as u32,
            width as u32,
            height as u32,
            0,
            scale,
            device_scale(scale),
        ];
        // 老的主机不会改：照原来的分辨率缩放着显示
        self.tell("change resolution", |ocx| {
            let args = numbers.map(VARIANT::from);
            ocx.late
                .call("UpdateSessionDisplaySettings", args)
                .map(drop)
        });
    }

    fn dial(&self, plan: &Plan) {
        self.fixed.set(plan.look.fixed);
        self.spread.set(plan.look.all_monitors);
        let wanted = self.wanted();
        self.asked.set(wanted);
        let Some(ocx) = self.ocx() else { return };
        self.veil(!self.child.is_shown());
        if let Err(err) = ocx.dial(plan, wanted) {
            log::warn!("Remote desktop control: connect failed: {err}");
            self.report(Event::Down(End::Failed(err.message().trim().to_string())));
        }
    }

    /// 断开、放掉控件。
    fn close(&self) {
        let Some(ocx) = self.ocx.borrow_mut().take() else {
            return;
        };
        let closed = unsafe {
            // 不听了：断开的事不用再报
            let unheard = ocx.point.Unadvise(ocx.cookie);
            if ocx.late.number("Connected") != 0 {
                let _ = ocx.late.call("Disconnect", []);
            }
            unheard
                .and_then(|()| ocx.ole.Close(OLECLOSE_NOSAVE))
                .and_then(|()| ocx.ole.SetClientSite(None))
        };
        if let Err(err) = closed {
            log::warn!("Remote desktop control: close failed: {err}");
        }
    }
}

impl Ocx {
    fn new(window: HWND, heard: Heard, focused: Rc<dyn Fn()>) -> Result<Ocx> {
        let mut made = Err(Error::from(REGDB_E_CLASSNOTREG));
        for class in &CLASSES {
            made = unsafe { CoCreateInstance::<_, IUnknown>(class, None, CLSCTX_INPROC_SERVER) };
            if made.is_ok() {
                break;
            }
        }
        let unknown = made?;
        let ole: IOleObject = unknown.cast()?;
        let site: IOleClientSite = Site { window, focused }.into();
        let sink: IMsTscAxEvents = Sink { heard }.into();
        unsafe {
            ole.SetClientSite(&site)?;
            unknown.cast::<IPersistStreamInit>()?.InitNew()?;
            let points: IConnectionPointContainer = unknown.cast()?;
            let point = points.FindConnectionPoint(&IMsTscAxEvents::IID)?;
            let cookie = point.Advise(&sink.cast::<IUnknown>()?)?;
            let mut inside = RECT::default();
            GetClientRect(window, &mut inside)?;
            let verb = OLEIVERB_INPLACEACTIVATE.0;
            ole.DoVerb(verb, std::ptr::null(), &site, 0, window, &inside)?;
            Ok(Ocx {
                late: Late::of(&unknown)?,
                raw: Raw::of(&unknown, &NON_SCRIPTABLE)?,
                extended: Raw::of(&unknown, &EXTENDED)?,
                ole,
                point,
                cookie,
            })
        }
    }

    fn dial(&self, plan: &Plan, (width, height, scale): (i32, i32, u32)) -> Result<()> {
        let (late, look) = (&self.late, &plan.look);
        let (domain, user) = match plan.user.split_once('\\') {
            Some((domain, user)) => (domain, user),
            None => ("", plan.user.as_str()),
        };
        late.put("Server", BSTR::from(plan.server.as_str()))?;
        late.put("Domain", BSTR::from(domain))?;
        late.put("UserName", BSTR::from(user))?;
        late.put("DesktopWidth", width)?;
        late.put("DesktopHeight", height)?;
        late.put("ColorDepth", 32)?;
        late.put("FullScreenTitle", BSTR::from(plan.title.as_str()))?;

        let more = late.part("AdvancedSettings9")?;
        more.put("RDPPort", i32::from(plan.port))?;
        more.put("ClearTextPassword", BSTR::from(plan.password.as_str()))?;
        more.put("EnableCredSspSupport", true)?;
        // 是不是它，连之前核对过了（经转发的由 ssh，直接连的对过证书）
        more.put("AuthenticationLevel", 0u32)?;
        more.put("EnableAutoReconnect", plan.direct)?;
        // 大小对不上时缩放，不出滚动条
        more.put("SmartSizing", true)?;
        more.put("RedirectClipboard", true)?;
        more.put("RedirectDrives", look.drives)?;
        more.put("RedirectPrinters", false)?;
        more.put("RedirectSmartCards", false)?;
        // 声音在这边放
        more.put("AudioRedirectionMode", 0u32)?;
        // 线路好坏让它自己量（同 mstsc 的「自动检测」），特效都开
        more.put("BandwidthDetection", true)?;
        more.put("NetworkConnectionType", 7u32)?;
        more.put("PerformanceFlags", 0x180)?;
        more.put("GrabFocusOnConnect", false)?;
        // 一块屏幕的全屏由 Kuai 做；所有显示器的由控件自己做，带它的顶栏
        more.put("ContainerHandledFullScreen", i32::from(!look.all_monitors))?;
        more.put("DisplayConnectionBar", look.all_monitors)?;
        more.put("ConnectionBarShowMinimizeButton", true)?;
        // 全屏时 Win、Alt+Tab 这些归远程
        let keys = late.part("SecuredSettings3")?;
        keys.put("KeyboardHookMode", 2)?;

        self.extended.put_property("DesktopScaleFactor", scale)?;
        (self.extended).put_property("DeviceScaleFactor", device_scale(scale))?;
        for (at, value) in [
            // 什么都别弹框问：密码由 Kuai 问，不对就断开
            (PROMPT_FOR_CREDENTIALS, false),
            (PROMPT_ON_CLIENT, false),
            (ALLOW_PROMPTING, false),
            (SHOW_REDIRECTION_WARNING, false),
            (WARN_ABOUT_SENDING_CREDENTIALS, false),
            (WARN_ABOUT_CLIPBOARD, false),
            (MARK_SETTINGS_SECURE, true),
            (USE_MULTIMON, look.all_monitors),
        ] {
            self.raw.put_bool(at, value)?;
        }
        // 不给的话写着地址，经转发的是 127.0.0.1
        self.raw.put_text(CONNECTION_BAR_TEXT, &plan.title)?;
        late.put("FullScreen", look.all_monitors)?;
        late.call("Connect", []).map(drop)
    }
}

/// 界面的缩放换成远程认的几档。
fn desktop_scale(scale: f32) -> u32 {
    const STEPS: [u32; 9] = [100, 125, 150, 175, 200, 250, 300, 400, 500];
    let wanted = (scale * 100.).round() as i64;
    let near = STEPS.into_iter();
    near.min_by_key(|step| (i64::from(*step) - wanted).abs())
        .unwrap_or(100)
}

/// 老式应用用的那档缩放，也只认这几个。
fn device_scale(desktop: u32) -> u32 {
    match desktop {
        ..140 => 100,
        140..180 => 140,
        _ => 180,
    }
}

unsafe extern "system" fn host_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        SIZED => {
            if let Some(host) = Host::of(window) {
                host.sized();
            }
            return LRESULT(0);
        }
        WM_TIMER => {
            if let Some(host) = Host::of(window) {
                match wparam.0 {
                    SETTLED => host.settled(),
                    SHOWN => host.shown(),
                    _ => {}
                }
            }
            return LRESULT(0);
        }
        CLOSE => {
            if let Some(host) = Host::of(window) {
                let focused = holds_focus(window);
                host.close();
                if focused {
                    let _ = unsafe { SetFocus(Some(host.child.parent())) };
                }
            }
            let _ = unsafe { DestroyWindow(window) };
            return LRESULT(0);
        }
        // 主窗口先关了，子窗口跟着没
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

/// 一个开着的桌面。丢掉就断开。
pub struct Control(Rc<Host>);

impl Drop for Control {
    fn drop(&mut self) {
        unsafe {
            let _ = ShowWindow(self.0.window(), SW_HIDE);
            let _ = PostMessageW(Some(self.0.window()), CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

impl Control {
    /// 在 `parent` 里建好，等摆了位置（[`Native::place`]）再照 `plan` 连接。要在 GPUI 更新界面的过程之外叫。
    pub(crate) fn open(
        parent: Hwnd,
        plan: Plan,
        report: Report,
    ) -> std::result::Result<Control, String> {
        Self::make(HWND(parent.raw() as *mut c_void), plan, report).map_err(|err| {
            log::warn!("Remote desktop control: {err}");
            format!("{}（{:#010x}）", err.message().trim(), err.code().0)
        })
    }

    fn make(parent: HWND, plan: Plan, report: Report) -> Result<Control> {
        static CLASS: Once = Once::new();
        let class = w!("KuaiDesktop");
        CLASS.call_once(|| {
            let class = WNDCLASSW {
                lpfnWndProc: Some(host_proc),
                lpszClassName: class,
                hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
                hbrBackground: HBRUSH(unsafe { GetStockObject(BLACK_BRUSH) }.0),
                ..Default::default()
            };
            unsafe { RegisterClassW(&class) };
        });
        let child = Child::new(parent, class, WS_EX_LAYERED)?;
        let window = child.window;
        let host = Rc::new(Host {
            child,
            ocx: RefCell::default(),
            report: RefCell::new(report),
            plan: RefCell::new(Some(plan)),
            size: Cell::default(),
            scale: Cell::new(1.),
            asked: Cell::default(),
            fixed: Cell::default(),
            spread: Cell::default(),
            up: Cell::default(),
            ready: Cell::default(),
            veiled: Cell::default(),
        });
        HOSTS.with(|hosts| hosts.borrow_mut().insert(window.0 as isize, host.clone()));
        // 下面哪一步不成，丢掉它就把子窗口销毁了
        let control = Control(host.clone());
        unsafe { SetLayeredWindowAttributes(window, COLORREF(0), 255, LWA_ALPHA) }?;
        let to: Weak<Host> = Rc::downgrade(&host);
        let heard = {
            let to = to.clone();
            Rc::new(move |id: i32, args: &[i32]| {
                if let Some(host) = to.upgrade() {
                    host.heard(id, args);
                }
            })
        };
        let focused = Rc::new(move || {
            if let Some(host) = to.upgrade() {
                // 鼠标点进来的：GPUI 不知道，要替它点一下（菜单会关）
                let clicked = unsafe { GetKeyState(i32::from(VK_LBUTTON.0)) } < 0;
                let at = host.child.pointer().filter(|_| clicked);
                host.report(Event::Focused(at));
            }
        });
        let ocx = Ocx::new(window, heard, focused)?;
        *host.ocx.borrow_mut() = Some(Rc::new(ocx));
        Ok(control)
    }

    /// 换到主窗口 `parent` 里去，以后的事报给 `report`。连接不断。同样要在更新之外叫。
    pub(crate) fn adopt(&self, parent: Hwnd, report: Report) {
        *self.0.report.borrow_mut() = report;
        self.0.child.adopt(parent);
    }

    /// 告诉控件全屏了没有：它照这个定 Win、Alt+Tab 归哪边。
    pub(crate) fn set_full(&self, full: bool) {
        self.0
            .tell("full screen", |ocx| ocx.late.put("FullScreen", full));
        if full && !self.0.spread.get() {
            unsafe {
                let owner = GetAncestor(self.0.window(), GA_ROOT);
                let thread = GetCurrentThreadId();
                let _ = EnumThreadWindows(thread, Some(hide_bar), LPARAM(owner.0 as isize));
            }
        }
    }

    /// 固定分辨率，没给的是跟着窗口。
    pub(crate) fn set_fixed(&self, fixed: Option<(i32, i32)>) {
        self.0.fixed.set(fixed);
        unsafe { SetTimer(Some(self.0.window()), SETTLED, 1, None) };
    }

    pub(crate) fn has_focus(&self) -> bool {
        self.0.child.has_focus()
    }

    pub(crate) fn focus(&self) {
        self.0.tell("focus", |ocx| unsafe {
            let window = ocx.ole.cast::<IOleInPlaceActiveObject>()?.GetWindow()?;
            SetFocus(Some(window)).map(drop)
        });
    }

    /// 焦点在它里面的，还给主窗口。
    pub(crate) fn leave(&self) {
        self.0.child.leave();
    }
}

impl Native for Control {
    fn belongs_to(&self, parent: Hwnd) -> bool {
        self.0.child.belongs_to(parent)
    }

    fn place(&self, frame: &Frame, scale: f32) {
        let placed = self.0.child.place(frame, scale);
        if let Some(inner) = placed.inner {
            self.0.size.set((inner.width(), inner.height()));
        }
        self.0.scale.set(scale);
        if placed.inner.is_some() || placed.rescaled {
            let window = Some(self.0.window());
            let _ = unsafe { PostMessageW(window, SIZED, WPARAM(0), LPARAM(0)) };
        }
    }

    fn show(&self) {
        self.0.child.show();
        self.0.veil(false);
    }

    fn hide(&self) {
        self.0.child.hide();
        // 还在连的留着，等着露面
        if self.0.ready.get() {
            self.0.veil(false);
        }
    }

    fn is_shown(&self) -> bool {
        self.0.child.is_shown()
    }

    fn picture(&self) -> Box<dyn FnOnce() -> Option<RenderImage> + Send> {
        self.0.child.boxed_picture()
    }

    fn pointer(&self) -> Option<Point<Pixels>> {
        self.0.child.pointer()
    }
}

#[cfg(test)]
mod tests {
    use super::{desktop_scale, device_scale};

    #[test]
    fn 缩放换成远程认的() {
        let steps = [1., 1.1, 1.25, 1.5, 1.75, 2., 2.25, 3.5, 9.].map(desktop_scale);
        assert_eq!(steps, [100, 100, 125, 150, 175, 200, 200, 300, 500]);
        assert_eq!([100, 125, 150, 200].map(device_scale), [100, 100, 140, 180]);
    }
}
