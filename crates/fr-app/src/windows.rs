//! 开着的窗口。一个窗口只属于一台主机，一台主机可以开几个窗口（设计见 `docs/design/multi-window/`）。
//!
//! 第一个窗口是主窗口：系统通知、升级后重启、退出时的清理、再次启动时交过来的请求、连接时问密码
//! 都由它管（这些原来就写在 `Workspace` 里）。再开的窗口是同一个 `Workspace`，只是不管这些。
//! 用户看不出哪个是主窗口，关哪个就只关哪个：关主窗口时还有别的窗口，它只是藏起来
//! （[`Workspace::park`]），之后要开新窗口先把它拿出来用；关的是看得见的最后一个窗口才是退出。
//!
//! 全局快捷键发给激活的那个窗口；别处要弹通知、开对话框时用最前面的那个（[`front`]）。

use fr_term::term_board::TermBoard;
use fr_ui::app_state::AppState;
use fr_ui::settings::{RepoEntry, WindowState};
use gpui_kit::component::WindowExt as _;
use gpui_kit::*;

use crate::update::Updater;
use crate::workspace::Workspace;

/// 一个开着的窗口。
#[derive(Clone)]
pub(crate) struct Open {
    pub workspace: WeakEntity<Workspace>,
    pub handle: AnyWindowHandle,
}

/// 开着的窗口，按打开的先后；第一个是主窗口。
#[derive(Default)]
struct Windows {
    list: Vec<Open>,
    /// 再开的窗口各自的位置（按窗口记，存进设置，下次启动时还原）
    places: Vec<(AnyWindowHandle, String, WindowState)>,
}

impl Global for Windows {}

/// 新窗口要用的那几样共用的东西。
#[derive(Clone)]
pub(crate) struct Shared {
    pub app: Entity<AppState>,
    pub updater: Entity<Updater>,
    pub board: Entity<TermBoard>,
}

impl Global for Shared {}

/// 登记一个窗口（建好 `Workspace` 以后）。
pub(crate) fn register(workspace: &Entity<Workspace>, handle: AnyWindowHandle, cx: &mut App) {
    let windows = cx.default_global::<Windows>();
    windows
        .list
        .retain(|open| open.workspace.upgrade().is_some());
    windows.list.push(Open {
        workspace: workspace.downgrade(),
        handle,
    });
}

/// 去掉一个窗口（它要关了）。
pub(crate) fn forget(handle: AnyWindowHandle, cx: &mut App) {
    let windows = cx.default_global::<Windows>();
    windows.list.retain(|open| open.handle != handle);
    windows.places.retain(|(at, ..)| *at != handle);
    save_places(cx);
}

/// 开着的窗口（已经释放的不算）。
pub(crate) fn all(cx: &App) -> Vec<Open> {
    cx.try_global::<Windows>()
        .map(|windows| {
            windows
                .list
                .iter()
                .filter(|open| open.workspace.upgrade().is_some())
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// 主窗口。
pub(crate) fn primary(cx: &App) -> Option<Open> {
    all(cx).into_iter().next()
}

/// 句柄是 `handle` 的那个窗口。
pub(crate) fn of(handle: AnyWindowHandle, cx: &App) -> Option<Open> {
    all(cx).into_iter().find(|open| open.handle == handle)
}

/// 除了 `handle` 还有几个看得见的窗口（藏着的主窗口不算）：0 就是关它等于退出。
pub(crate) fn others_shown(handle: AnyWindowHandle, cx: &App) -> usize {
    let all = all(cx);
    let hidden = parked() && all.first().is_some_and(|open| open.handle != handle);
    all.len().saturating_sub(1 + usize::from(hidden))
}

/// 最前面的窗口：激活着的那个；Kuai 不在前台时是主窗口（它藏着就是别的窗口里的第一个）。
pub(crate) fn front(cx: &App) -> Option<Open> {
    let all = all(cx);
    let active = cx.active_window();
    if let Some(open) = all.iter().find(|open| Some(open.handle) == active) {
        return Some(open.clone());
    }
    match (parked(), all.len()) {
        (true, n) if n > 1 => all.get(1).cloned(),
        _ => all.first().cloned(),
    }
}

/// 再次启动时带了本机目录：交给谁打开。看得见的、看本机的窗口（激活着的优先），没有就是 None
/// （由调用的地方把藏着的主窗口拿出来）。
pub(crate) fn local_receiver(cx: &App) -> Option<Open> {
    let hidden_primary = parked();
    let local: Vec<Open> = all(cx)
        .into_iter()
        .enumerate()
        .filter(|(ix, _)| !(hidden_primary && *ix == 0))
        .map(|(_, open)| open)
        .filter(|open| {
            open.workspace
                .upgrade()
                .is_some_and(|ws| ws.read(cx).host() == fr_ui::machines::LOCAL)
        })
        .collect();
    let active = cx.active_window();
    let at = local.iter().position(|open| Some(open.handle) == active);
    local.get(at.unwrap_or(0)).cloned()
}

thread_local! {
    /// 主窗口藏着（关了它、还有别的窗口）。放在这里而不是只放在 `Workspace` 里：找最前面的窗口时
    /// 主窗口的 `Workspace` 可能正在更新，读不了
    static PARKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(crate) fn set_parked(parked: bool) {
    PARKED.with(|cell| cell.set(parked));
}

pub(crate) fn parked() -> bool {
    PARKED.with(|cell| cell.get())
}

/// 在最前面的窗口上做一件事（弹通知之类）。推迟到这一轮处理完再做。
pub(crate) fn with_front_window(cx: &mut App, f: impl FnOnce(&mut Window, &mut App) + 'static) {
    cx.defer(move |cx| {
        let Some(open) = front(cx) else {
            return;
        };
        open.handle.update(cx, |_, window, cx| f(window, cx)).ok();
    });
}

/// 在最前面的窗口的工作区上做一件事（全局快捷键、菜单里点了「管理预设…」之类）。推迟到这一轮
/// 处理完再做。
pub(crate) fn with_front(
    cx: &mut App,
    f: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
) {
    cx.defer(move |cx| {
        let Some(open) = front(cx) else {
            return;
        };
        on(&open, cx, f);
    });
}

/// 同 [`with_front`]，开着对话框时不做：框挡着，看不到后面做了什么。
pub(crate) fn with_clear(
    cx: &mut App,
    f: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
) {
    with_front(cx, move |ws, window, cx| {
        if !window.has_active_dialog(cx) {
            f(ws, window, cx);
        }
    });
}

/// 在窗口 `open` 的工作区上做一件事（当场做：调用的地方不能正在更新它）。
pub(crate) fn on(
    open: &Open,
    cx: &mut App,
    f: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>),
) {
    let workspace = open.workspace.clone();
    open.handle
        .update(cx, |_, window, cx| {
            workspace.update(cx, |ws, cx| f(ws, window, cx)).ok();
        })
        .ok();
}

/// 一个窗口记下自己的位置和主机（再开的窗口；主窗口的记在 `settings.window`、`settings.host`）。
/// 已经关掉的不记：窗口关的时候还会报一次大小（是 0），原来会把关掉的窗口又记回去，下次启动多开
/// 一个。
pub(crate) fn note_place(handle: AnyWindowHandle, host: &str, state: WindowState, cx: &mut App) {
    let windows = cx.default_global::<Windows>();
    let open = windows.list.iter().any(|open| open.handle == handle);
    if !open || state.width <= 0. || state.height <= 0. {
        return;
    }
    let fresh = (handle, host.to_string(), state);
    match windows.places.iter_mut().find(|(at, ..)| *at == handle) {
        Some(place) if *place == fresh => return,
        Some(place) => *place = fresh,
        None => windows.places.push(fresh),
    }
    save_places(cx);
}

/// 退出时主窗口还藏着：再开的窗口里的第一个下次启动时当主窗口（取出它的主机和位置，从要还原的
/// 窗口里去掉），不然下次多出一个用户已经关掉的窗口。
pub(crate) fn take_first_place(cx: &mut App) -> Option<(String, WindowState)> {
    let windows = cx.default_global::<Windows>();
    if windows.places.is_empty() {
        return None;
    }
    let (_, host, state) = windows.places.remove(0);
    save_places(cx);
    Some((host, state))
}

/// 把再开的窗口存进设置。
fn save_places(cx: &mut App) {
    let Some(shared) = cx.try_global::<Shared>().cloned() else {
        return;
    };
    let places: Vec<fr_ui::settings::SavedWindow> = cx
        .default_global::<Windows>()
        .places
        .iter()
        .map(|(_, host, state)| fr_ui::settings::SavedWindow {
            host: host.clone(),
            window: Some(*state),
        })
        .collect();
    shared
        .app
        .update(cx, |app, cx| app.set_extra_windows(places, cx));
}

/// 新窗口一开始显示什么。
pub(crate) enum First {
    /// 仓库；为真是文件页，不然是 Git 页
    Repo(RepoEntry, bool),
    /// 插件的页面（`插件/编号`）
    Plugin(String),
    /// 「管理此主机」的一节
    Section(crate::manager::Section),
}

impl First {
    fn show(self, ws: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
        match self {
            First::Repo(entry, files) => ws.show_repo(entry, files, window, cx),
            First::Plugin(key) => ws.show_plugin(&key, None, window, cx),
            First::Section(section) => ws.open_host_section(section, window, cx),
        }
    }
}

/// 打开主机 `host` 的「管理此主机」里的一节：最前面的窗口看着它就在那里，不然到看着它的窗口，都没有就开一个。
/// 推迟到这一轮处理完再做。
pub(crate) fn open_section(host: &str, section: crate::manager::Section, cx: &mut App) {
    let host = host.to_string();
    cx.defer(move |cx| {
        let shows = |open: &Open, cx: &App| {
            (open.workspace.upgrade()).is_some_and(|ws| ws.read(cx).host() == host)
        };
        let here = front(cx).filter(|open| shows(open, cx));
        let hidden = usize::from(parked());
        let there = || (all(cx).into_iter().skip(hidden)).find(|open| shows(open, cx));
        match here.or_else(there) {
            Some(open) => on(&open, cx, |ws, window, cx| {
                window.activate_window();
                ws.open_host_section(section, window, cx);
            }),
            None => self::open(host, Some(First::Section(section)), None, cx),
        }
    });
}

/// 再开一个窗口，看主机 `host`；`first` 有值时一开始就显示它，没有的是会话页。主窗口藏着就先把它拿出来用。新窗口比最前面的那个偏一点，不叠在正上面。
pub(crate) fn open(host: String, first: Option<First>, place: Option<WindowState>, cx: &mut App) {
    if parked()
        && let Some(primary) = primary(cx)
    {
        on(&primary, cx, |ws, window, cx| {
            ws.unpark(Some(host), window, cx);
            if let Some(first) = first {
                first.show(ws, window, cx);
            }
        });
        return;
    }
    let Some(shared) = cx.try_global::<Shared>().cloned() else {
        return;
    };
    // 没给位置：照最前面那个窗口的大小，往右下偏一点
    let place = place.or_else(|| {
        let front = front(cx)?;
        front
            .handle
            .update(cx, |_, window, _| {
                let mut state = fr_ui::appearance::window_state(window);
                state.x += 32.;
                state.y += 32.;
                state.maximized = false;
                state
            })
            .ok()
    });
    let options = crate::window_options(place, cx);
    let opened = gpui_kit::open_window(options, cx, move |window, cx| {
        let role = crate::workspace::Role::Extra { host };
        let workspace =
            cx.new(|cx| Workspace::new(shared.app, shared.updater, shared.board, role, window, cx));
        register(&workspace, window.window_handle(), cx);
        if let Some(first) = first {
            let opener = workspace.downgrade();
            window.defer(cx, move |window, cx| {
                opener.update(cx, |ws, cx| first.show(ws, window, cx)).ok();
            });
        }
        workspace
    });
    if let Err(err) = opened {
        log::error!("Could not open window: {err:#}");
    }
}

/// 启动时还原上次再开的那些窗口。`minimized`：开机自启的那种启动，这些窗口最小化着开，不一登录
/// 就弹到眼前。
pub(crate) fn restore(saved: Vec<fr_ui::settings::SavedWindow>, minimized: bool, cx: &mut App) {
    let mut stale = false;
    for window in saved {
        // 1.33.0 把关掉的窗口记了回去（大小是 0 或负的）：不开，从设置里去掉
        let closed = window
            .window
            .is_some_and(|state| state.width <= 0. || state.height <= 0.);
        match closed {
            true => stale = true,
            false => open(window.host, None, window.window, cx),
        }
    }
    if stale {
        save_places(cx);
    }
    if minimized {
        for extra in all(cx).into_iter().skip(1) {
            extra
                .handle
                .update(cx, |_, window, _| window.minimize_window())
                .ok();
        }
    }
}
