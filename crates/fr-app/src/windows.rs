//! 开着的窗口。一个窗口只属于一台主机，一台主机可以开几个窗口（设计见 `docs/design/multi-window/`）。
//!
//! 第一个窗口是主窗口：托盘、系统通知、升级后重启、退出时的清理、再次启动时交过来的请求、连接
//! 时问密码都由它管（这些原来就写在 `Workspace` 里）。再开的窗口是同一个 `Workspace`，只是不管
//! 这些。用户看不出哪个是主窗口：关主窗口时还有别的窗口，它只是藏起来（[`Workspace::park`]），
//! 最后一个窗口也关了才走「收进托盘或退出」；之后要开新窗口，先把藏着的主窗口拿出来用。
//!
//! 全局快捷键发给激活的那个窗口；别处要弹通知、开对话框时用最前面的那个（[`front`]）。

use gpui_kit::*;

use crate::app_state::AppState;
use crate::settings::{RepoEntry, WindowState};
use crate::term_board::TermBoard;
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

/// 主窗口以外还有几个窗口。
pub(crate) fn extras(cx: &App) -> usize {
    all(cx).len().saturating_sub(1)
}

/// 最前面的窗口：激活着的那个；Kuai 不在前台时是主窗口（它藏着就是别的窗口里的第一个）。
/// `hidden` 说一个窗口是不是藏着（读 `Workspace` 要避开正在更新的那个，由调用的地方给）。
pub(crate) fn front(cx: &App) -> Option<Open> {
    let all = all(cx);
    let active = cx.active_window();
    if let Some(open) = all.iter().find(|open| Some(open.handle) == active) {
        return Some(open.clone());
    }
    // 主窗口藏着（还有别的窗口）时用别的窗口里的第一个
    let parked = PARKED.with(|parked| parked.get());
    match (parked, all.len()) {
        (true, n) if n > 1 => all.get(1).cloned(),
        _ => all.first().cloned(),
    }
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
pub(crate) fn note_place(handle: AnyWindowHandle, host: &str, state: WindowState, cx: &mut App) {
    let windows = cx.default_global::<Windows>();
    let fresh = (handle, host.to_string(), state);
    match windows.places.iter_mut().find(|(at, ..)| *at == handle) {
        Some(place) if *place == fresh => return,
        Some(place) => *place = fresh,
        None => windows.places.push(fresh),
    }
    save_places(cx);
}

/// 把再开的窗口存进设置。
fn save_places(cx: &mut App) {
    let Some(shared) = cx.try_global::<Shared>().cloned() else {
        return;
    };
    let places: Vec<crate::settings::SavedWindow> = cx
        .default_global::<Windows>()
        .places
        .iter()
        .map(|(_, host, state)| crate::settings::SavedWindow {
            host: host.clone(),
            window: Some(*state),
        })
        .collect();
    shared
        .app
        .update(cx, |app, cx| app.set_extra_windows(places, cx));
}

/// 再开一个窗口，看主机 `host`；`repo` 有值时一开始就显示这个仓库（`files` 为真是文件页，不然是
/// Git 页）。主窗口藏着就先把它拿出来用。`near` 是从哪个窗口开的：新窗口比它偏一点，不叠在正上面。
pub(crate) fn open(
    host: String,
    repo: Option<(RepoEntry, bool)>,
    place: Option<WindowState>,
    cx: &mut App,
) {
    if parked()
        && let Some(primary) = primary(cx)
    {
        on(&primary, cx, |ws, window, cx| {
            ws.unpark(Some(host), window, cx);
            if let Some((entry, files)) = repo {
                ws.show_repo(entry, files, window, cx);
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
                let mut state = crate::appearance::window_state(window);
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
        if let Some((entry, files)) = repo {
            let opener = workspace.downgrade();
            window.defer(cx, move |window, cx| {
                opener
                    .update(cx, |ws, cx| ws.show_repo(entry, files, window, cx))
                    .ok();
            });
        }
        workspace
    });
    if let Err(err) = opened {
        log::error!("打开窗口失败：{err:#}");
    }
}

/// 启动时还原上次再开的那些窗口。`minimized`：开机自启、收进托盘的那种启动，这些窗口最小化着开，
/// 不一登录就弹到眼前。
pub(crate) fn restore(saved: Vec<crate::settings::SavedWindow>, minimized: bool, cx: &mut App) {
    for window in saved {
        open(window.host, None, window.window, cx);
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
