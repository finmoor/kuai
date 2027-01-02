//! 下层的模块要上层来做的事：设置改了以后终端、对话跟着变，在最前面的窗口上做事、打开主机页的某一节。
//! 工作区、终端、对话在上层，由 `main`（和测试）开窗口前登记做法（[`Hooks`]），这里只转交。

use gpui_kit::{App, Entity, EntityId, Global, Window};

use crate::app_state::AppState;
use crate::machines::WorkspaceKey;
use crate::settings::{RepoEntry, Settings};

/// 主机页里直接打开的那一节。
#[derive(Clone, Copy, Debug)]
pub enum HostPage {
    /// 预设
    Presets,
    /// 常驻进程
    Daemon,
    /// AI 程序
    Programs,
}

/// 主机的插件页里打开哪一处。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginPlace {
    /// 「已安装」
    Installed,
    Store,
    /// 一个插件的介绍；`source` 是哪个插件源里的，空的先看装着的；`had` 是装着的，「返回」到「已安装」，
    /// 不然到插件库
    Intro {
        name: String,
        source: String,
        had: bool,
    },
}

/// 要在窗口上做的一件事。
pub type WindowJob = Box<dyn FnOnce(&mut Window, &mut App)>;

/// 上层登记的做法。
pub struct Hooks {
    /// 各窗口共用的应用状态
    pub app: Entity<AppState>,
    /// 设置改了以后：终端的设置、对话的「自动继续」跟着变
    pub settings_changed: fn(&Settings, &mut App),
    /// 在最前面的窗口上做一件事，推迟到这一轮处理完
    pub front_window: fn(&mut App, WindowJob),
    /// 在最前面的窗口里打开主机页的某一节
    pub host_page: fn(HostPage, &mut App),
    /// 工作区（一个窗口）还开着没有
    pub workspace_open: fn(EntityId, &App) -> bool,
    /// 各窗口看的主机（键）
    pub shown_hosts: fn(&App) -> Vec<String>,
    /// 当前窗口换到工作区 `key`，选中仓库 `entry`
    pub go_to_workspace: fn(WorkspaceKey, Option<RepoEntry>, &mut Window, &mut App),
    /// 各窗口里开着仓库 `entry` 的标签页中，有没保存的文件、正在做操作的有几个
    pub repo_busy: fn(&RepoEntry, &App) -> usize,
    /// 当前窗口跳到主机（设备键）上插件说的那一样：会话、文件、插件的页面
    pub plugin_open: fn(&str, fr_core::plugins::Open, &mut Window, &mut App),
    /// 当前窗口打开主机（设备键）的插件页里的一处
    pub plugin_place: fn(&str, PluginPlace, &mut Window, &mut App),
    /// 往主机（设备键）上的会话里插一段字：显示着对话的接在草稿后面，别的插进终端。`bool`：不跳到那个会话
    pub plugin_insert: fn(&str, fr_core::plugins::Insert, bool, &mut Window, &mut App),
    /// 当前窗口打开主机（设备键）上的一条记忆
    pub memory_note: fn(&str, NoteAt, &mut Window, &mut App),
}

/// 对话里写的一条记忆。
pub struct NoteAt {
    /// 在哪个项目里（编号）；不知道的是空的，照 `dir` 找
    pub project: String,
    /// 会话启动时的目录
    pub dir: String,
    pub name: String,
}

impl Global for Hooks {}

/// 设置改了：通知上层（没登记时什么也不做）。
pub(crate) fn settings_changed(settings: &Settings, cx: &mut App) {
    if let Some(go) = cx.try_global::<Hooks>().map(|hooks| hooks.settings_changed) {
        go(settings, cx);
    }
}

/// 在最前面的窗口上做一件事。
pub fn front_window(cx: &mut App, f: impl FnOnce(&mut Window, &mut App) + 'static) {
    if let Some(go) = cx.try_global::<Hooks>().map(|hooks| hooks.front_window) {
        go(cx, Box::new(f));
    }
}

/// 各窗口共用的应用状态（没登记时没有）。
pub fn app(cx: &App) -> Option<Entity<AppState>> {
    cx.try_global::<Hooks>().map(|hooks| hooks.app.clone())
}

/// 在最前面的窗口上、拿着应用状态做一件事。
pub fn with_app(cx: &mut App, f: impl FnOnce(Entity<AppState>, &mut Window, &mut App) + 'static) {
    let Some(app) = cx.try_global::<Hooks>().map(|hooks| hooks.app.clone()) else {
        return;
    };
    front_window(cx, move |window, cx| f(app, window, cx));
}

/// 在最前面的窗口里打开主机页的某一节。
pub fn host_page(page: HostPage, cx: &mut App) {
    if let Some(go) = cx.try_global::<Hooks>().map(|hooks| hooks.host_page) {
        go(page, cx);
    }
}

/// 工作区 `id` 的窗口还开着没有（没登记时当作没开）。
pub fn workspace_open(id: EntityId, cx: &App) -> bool {
    cx.try_global::<Hooks>()
        .is_some_and(|hooks| (hooks.workspace_open)(id, cx))
}

/// 有窗口看着主机 `key`（没登记时当作没有）。
pub(crate) fn shows_host(key: &str, cx: &App) -> bool {
    (cx.try_global::<Hooks>())
        .is_some_and(|hooks| (hooks.shown_hosts)(cx).iter().any(|host| host == key))
}

/// 各窗口里开着仓库 `entry` 的标签页中，有没保存的文件、正在做操作的有几个（没登记时是 0）。
pub fn repo_busy(entry: &RepoEntry, cx: &App) -> usize {
    cx.try_global::<Hooks>()
        .map_or(0, |hooks| (hooks.repo_busy)(entry, cx))
}

/// 当前窗口换到工作区 `key`，选中仓库 `entry`（没登记时什么也不做）。
pub(crate) fn go_to_workspace(
    key: WorkspaceKey,
    entry: Option<RepoEntry>,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(go) = cx.try_global::<Hooks>().map(|hooks| hooks.go_to_workspace) {
        go(key, entry, window, cx);
    }
}

/// 当前窗口跳到主机 `key` 上插件说的那一样（没登记时什么也不做）。
pub(crate) fn plugin_open(
    key: &str,
    open: fr_core::plugins::Open,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(go) = cx.try_global::<Hooks>().map(|hooks| hooks.plugin_open) {
        go(key, open, window, cx);
    }
}

/// 当前窗口打开主机 `key` 的插件页里的一处（没登记时什么也不做）。
pub fn plugin_place(key: &str, place: PluginPlace, window: &mut Window, cx: &mut App) {
    if let Some(go) = cx.try_global::<Hooks>().map(|hooks| hooks.plugin_place) {
        go(key, place, window, cx);
    }
}

/// 当前窗口打开主机 `key` 的插件库里插件 `name` 的介绍。
pub fn plugin_intro(key: &str, name: &str, window: &mut Window, cx: &mut App) {
    let place = PluginPlace::Intro {
        name: name.to_string(),
        source: String::new(),
        had: false,
    };
    plugin_place(key, place, window, cx);
}

/// 往主机 `key` 上的会话里插一段字（没登记时什么也不做）；`stay` 是不跳到那个会话。
pub(crate) fn plugin_insert(
    key: &str,
    insert: fr_core::plugins::Insert,
    stay: bool,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(go) = cx.try_global::<Hooks>().map(|hooks| hooks.plugin_insert) {
        go(key, insert, stay, window, cx);
    }
}

/// 打开主机 `key` 上的一条记忆（没登记时什么也不做）。
pub fn memory_note(key: &str, note: NoteAt, window: &mut Window, cx: &mut App) {
    if let Some(go) = cx.try_global::<Hooks>().map(|hooks| hooks.memory_note) {
        go(key, note, window, cx);
    }
}
