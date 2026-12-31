//! 主窗口：标题栏和下面的内容。一个窗口只属于一台主机（设计见 `docs/design/multi-window/`，第四版）。
//!
//! 标题栏是自己画的（`workspace/bar.rs`）：主机按钮（换主机、管理主机）、左边一栏的总开关、后退
//! 前进、「会话、Git、文件」三个并排。左边一栏只有一个，跟着三页换内容：会话页是「新建」「定时
//! 任务」加会话列表，Git 是当前仓库的那一栏，文件是目录树；收起、展开是总开关。Git、文件在标题栏
//! 下面多一行仓库标签（`workspace/repo_tabs.rs`）：工作区按钮、这一组的仓库、「+」。定时任务算在
//! 会话页里（右边换成任务卡片）。设置、管理主机（原主机页）、管理工作区（原工作区页）开着时标题栏
//! 上多一个能关的标签。
//!
//! 看过的仓库页留着几个（`tabs`，再看时不用重读），不画成标签；太多了放掉最久没看的。窗口看的
//! 是哪台主机、各台主机看的工作区和仓库只记在这台电脑上（`settings.host`、`host_views`）。
//!
//! 快捷键：F5 刷新、Ctrl+W 关设置和管理页（文件页上关文件）、Ctrl+Tab 换仓库、Ctrl+F 查找、
//! Ctrl+P 命令面板、Ctrl+1 本地修改、Ctrl+2 所有提交、Ctrl+, 设置、Ctrl+` 到当前仓库的会话、
//! Ctrl+Shift+B 收起、展开左边一栏。
//!
//! 有新版本时标题栏上齿轮左边多一个小牌（`update_view.rs`），点「重启完成升级」后这里先问一下
//! 本机终端，再换上新版本、拉起新的 Kuai、自己退出。
//!
//! 本机终端活在 Kuai 进程里，退出 Kuai 才结束：关最后一个窗口（就是退出）、重启以完成更新，都先数
//! 一下还有几个本机终端在运行，有就问一下。还有别的窗口开着时，关主窗口只是把它藏起来（`park`）。

mod bar;
mod links;
mod open_path;
mod plugin_tabs;
mod repo_tabs;
pub(crate) mod scope;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use fr_core::i18n::{self, tr, trc};
use fr_core::tf;
use fr_git::repo::{RepoEvent, RepoView};
use fr_git::repo_scan::RepoScan;
use fr_ssh::link::{LinkLook, LinkTo};
use fr_ssh::ssh::SshEvent;
use fr_tasks::tasks::page::{TaskPage, TaskPageEvent};
use fr_term::term_board::{Row as TermRow, Shown, TermBoard, TermId, Waiting};
use fr_ui::app_state::AppState;
use fr_ui::history::History;
use fr_ui::hooks::PluginPlace;
use fr_ui::machines::{LOCAL, WorkspaceKey};
use fr_ui::settings::{Front, RepoEntry};
use fr_ui::toast::Toasts;
use fr_ui::ui::ask_name;
use fr_ui::ui::{self, Faces as _};
use fr_ui::win::{self, Hwnd};
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::{Notification, NotificationType};
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, TitleBar, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use self::links::LinkTab;
pub(crate) use self::plugin_tabs::{
    has_items, plugin_insert, plugin_items, plugin_open, plugin_place,
};
use crate::host_clock::{ChangeZone, HostClock};
use crate::host_load::{HostLoad, ShowOverview};
use crate::manager::{ManagerEvent, ManagerView};
use crate::prompt::{self, Prompts};
use crate::settings_page::{Page as SettingsAt, SettingsPage};
use crate::term_overview::{Go, TermOverview};
use crate::update::{UpdateEvent, Updater};

/// 「待查看」提示里会话的名字最多写这么多字
const NOTE_NAME_MAX: usize = 24;
/// 标题栏的高度。标签页 28 高，上下各留 5。
const TITLE_HEIGHT: f32 = 44.;
/// 标题栏两行左边留多少
const BAR_LEFT: f32 = 10.;
/// 标题栏左段（收侧栏、主机名、后退前进）至少多宽：两三个字的主机名放得下
const LEFT_LEAST: f32 = 184.;
/// 窗口比这窄时，标题栏上的主机按钮和三个页面只留图标
const NARROW_WIDTH: f32 = 980.;
/// 看过的仓库页最多留这么多个，再多就放掉最久没看的
const KEEP_REPOS: usize = 8;

struct RepoTab {
    entry: RepoEntry,
    view: Entity<RepoView>,
    /// 上次显示它是第几次换页（放掉最久没看的时候用）
    seen: u64,
    _observe: Subscription,
}

impl RepoTab {
    /// 这个标签页上显示着的仓库页：进到了子仓库、别的工作树里就是最里面的那一个，快捷键对它生效。
    fn shown(&self, cx: &App) -> Entity<RepoView> {
        let mut shown = self.view.clone();
        while let Some(inner) = shown.read(cx).active_sub() {
            shown = inner;
        }
        shown
    }
}

/// 显示着的是哪一页。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Servers,
    Terms,
    /// 定时任务（见 `tasks`）：算在会话页里，右边换成任务卡片
    Tasks,
    /// SSH（见 `ssh`）
    Ssh,
    /// 插件的页面（见 `plugin_page.rs`）；是哪一个在 [`Workspace::plugin_key`]
    Plugin,
    /// 一台主机的连接（见 `workspace/links.rs`）；是哪一台在 [`Workspace::link_at`]
    Link,
    /// `tabs` 里的第几个
    Repo(usize),
    /// Git、文件，但是没有仓库可看
    Empty,
}

/// 后退、前进记下的一步：在哪一页。仓库按它本身记（标签页的位置会变），工作区页记着列的是哪台
/// 电脑、选中的是哪个工作区（那台上还没有工作区时是 None）。设计见 `docs/design/back-and-workspace/`
/// （方向 B）。
#[derive(Clone, PartialEq, Eq, Debug)]
enum Nav {
    Servers,
    Terms,
    Tasks,
    Ssh,
    /// 插件的页面：哪台主机的哪一个、左栏停在哪一项
    Plugin {
        host: String,
        key: String,
        item: String,
    },
    /// 哪台主机的连接
    Link(LinkTo),
    Repo(RepoEntry),
    Empty,
}

/// 窗口换到别的主机时记下的：原来那台上在哪一页；仓库页是 Git 还是文件。
#[derive(Clone, Debug)]
struct Place {
    nav: Nav,
    files: bool,
}

/// 还回得去：工作区删了、主机移除了就回不去，后退、前进时跳过（提示里也不写）。
fn reachable(tabs: &[RepoTab], links: &[LinkTab], app: &AppState, nav: &Nav) -> bool {
    match nav {
        // 断开了、弹成窗口了的不回去
        Nav::Link(to) => (links.iter()).any(|tab| tab.to == *to && tab.here().is_some()),
        Nav::Repo(entry) => {
            let known = entry.server.as_deref().is_none_or(|id| {
                let direct = fr_ui::machines::split_relay(id).map_or(id, |(via, _)| via);
                app.server(direct).is_some()
            });
            known || tabs.iter().any(|tab| tab.entry.same_repo(entry))
        }
        // 停用了、卸掉了的不回去
        Nav::Plugin { host, key, .. } => {
            (crate::plugin_page::host_tabs(app, host, "page").iter()).any(|tab| tab.key == *key)
        }
        _ => true,
    }
}

/// 窗口是主窗口还是再开的（见 `windows.rs`）。
pub(crate) enum Role {
    /// 主窗口：管系统通知、升级后重启、退出时的清理；`Prompts` 是连接时要问的密码
    Primary(Prompts),
    /// 再开的窗口，看主机 `host`
    Extra { host: String },
}

/// 各个窗口发系统通知都交给主窗口的那个任务（见 `Workspace::toasts`）。
struct ToastSender(mpsc::UnboundedSender<ToastJob>);

impl Global for ToastSender {}

/// 正在退出（各个窗口共用）：关窗口时不再问。
struct Quitting(Rc<Cell<bool>>);

impl Global for Quitting {}

/// 到工作区页，选中工作区 `key`，`entry` 那一行标出来（会话页、仓库页、标签页右键的「打开工作区」，
/// 见 `ws_links`）。推迟到这一轮事件处理完再做：点的那个页面这时正被占用，换页要告诉它不显示了。
pub(crate) fn go_to_workspace(
    key: WorkspaceKey,
    entry: Option<RepoEntry>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(open) = crate::windows::of(window.window_handle(), cx) else {
        return;
    };
    let this = open.workspace;
    window.defer(cx, move |window, cx| {
        this.update(cx, |this, cx| this.open_workspace(key, entry, window, cx))
            .ok();
    });
}

/// 退出、重启以前要问的：会结束几个本机终端里的程序，丢掉几个没保存的文件，映射的目录里别的
/// 程序开着的几个文件之后读写不了。
struct Losses {
    terminals: usize,
    unsaved: usize,
    /// 正在做 Git 操作的仓库
    busy: usize,
    mapped: usize,
}

impl Losses {
    fn none(&self) -> bool {
        self.terminals == 0 && self.unsaved == 0 && self.busy == 0 && self.mapped == 0
    }

    /// 对话框里的说明。`restart`：是重启（升级），不是退出。
    fn describe(&self, restart: bool) -> String {
        let (n, m, k, b) = (self.unsaved, self.terminals, self.mapped, self.busy);
        let mapped = match restart {
            false => tf!(
                "其他程序在映射目录中打开的 {n} 个文件，退出后将无法读写。",
                n = k
            ),
            true => tf!(
                "其他程序在映射目录中打开的 {n} 个文件，重启后将无法读写。",
                n = k
            ),
        };
        let main = match (m, n, restart) {
            (0, 0, _) => String::new(),
            (_, 0, false) => tf!(
                "退出将终止 {n} 个本机终端中的程序，远程主机上的终端不受影响。",
                n = m
            ),
            (_, 0, true) => tf!(
                "重启将终止 {n} 个本机终端中的程序，远程主机上的终端不受影响。",
                n = m
            ),
            (0, _, false) => tf!("{n} 个文件未保存，退出后修改将丢失。", n),
            (0, _, true) => tf!("{n} 个文件未保存，重启后修改将丢失。", n),
            (_, _, false) => tf!(
                "退出后，{n} 个文件的未保存修改将丢失，{m} 个本机终端中运行的程序将终止。",
                n,
                m
            ),
            (_, _, true) => tf!(
                "重启后，{n} 个文件的未保存修改将丢失，{m} 个本机终端中运行的程序将终止。",
                n,
                m
            ),
        };
        let busy = match restart {
            false => tf!("{n} 个仓库正在执行 Git 操作，退出将中断。", n = b),
            true => tf!("{n} 个仓库正在执行 Git 操作，重启将中断。", n = b),
        };
        [(main.is_empty(), main), (k == 0, mapped), (b == 0, busy)]
            .into_iter()
            .filter(|(skip, _)| !skip)
            .map(|(_, line)| line)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// 关掉的标签页、窗口里没提交的说明，再打开同一个仓库时放回去（只在这次运行期间记着，各窗口共用）。
#[derive(Default)]
struct Drafts(Vec<(RepoEntry, String)>);

impl Global for Drafts {}

/// 记下标签页说明框里没提交的内容。
fn save_draft(tab: &RepoTab, cx: &mut App) {
    let draft = tab.view.read(cx).draft(cx);
    let drafts = &mut cx.default_global::<Drafts>().0;
    drafts.retain(|(entry, _)| *entry != tab.entry);
    if !draft.trim().is_empty() {
        drafts.push((tab.entry.clone(), draft));
    }
}

fn take_draft(entry: &RepoEntry, cx: &mut App) -> Option<String> {
    let drafts = &mut cx.default_global::<Drafts>().0;
    let at = drafts.iter().position(|(e, _)| e == entry)?;
    Some(drafts.remove(at).1)
}

/// 上一次应用到窗口上的外观设置；变了才重新应用。
#[derive(PartialEq, Clone)]
struct Applied {
    palette: &'static str,
    lang: i18n::Lang,
    /// 代码字号、Tab 宽度
    code: (u8, u8),
    /// 界面、对话视图的字体和字号
    fonts: (String, u8, String, Option<u8>),
}

pub struct Workspace {
    app: Entity<AppState>,
    updater: Entity<Updater>,
    /// 主窗口（第一个窗口）：系统通知、升级后重启、退出时的清理归它管
    primary: bool,
    /// 主窗口藏着：点了关闭、还有别的窗口开着（见 [`Self::park`]）
    parked: Cell<bool>,
    /// 主窗口藏起来的时刻（Wayland 上藏起来是最小化，见 [`Self::unpark_if_restored`]）
    parked_at: Cell<Option<std::time::Instant>>,
    /// 说过的请求连接其他主机的几台（机器标识）、说过本机被移除了，见 [`Self::roll_changed`]
    roll_told: std::collections::BTreeSet<String>,
    gone_told: bool,
    keys_told: bool,
    /// 这个窗口，和它的 `Workspace` 是哪个实体（在别的窗口里找自己时用）
    handle: AnyWindowHandle,
    me: EntityId,
    /// 这个窗口看的是哪台主机（主机的键，本机是空串）
    host: String,
    /// 窗口标题上写着的主机名（见 [`Self::sync_title`]）
    titled: Option<SharedString>,
    /// 仓库那一行选的是哪一组（各个窗口各选各的；新窗口从这台主机上次选的开始）
    group: fr_ui::settings::WsPick,
    /// 标题栏上选的是「文件」还是「Git」：换仓库时照它显示，没有仓库可看时照它亮
    want_files: bool,
    /// 各个仓库的子仓库、改动数（左栏仓库列表用）
    scan: Entity<RepoScan>,
    /// 仓库标签这一帧画了哪些、上一帧量到的宽（放不下的收进下拉）
    tab_fit: Rc<RefCell<repo_tabs::TabFit>>,
    /// 拖着仓库标签排先后时正对着的标签
    tab_aim: Option<repo_tabs::TabAim>,
    /// 「管理此主机」页（主机按钮菜单里的「管理 <主机>…」）
    manager: Entity<ManagerView>,
    /// 定时任务（会话页左边的「定时任务」）
    tasks_page: Entity<TaskPage>,
    /// 远程页（标题栏第四格）
    ssh_page: Entity<fr_ssh::ssh::SshPage>,
    /// 插件的页面：显示着才开着
    plugin_page: Option<(Entity<crate::plugin_page::PluginPage>, Subscription)>,
    /// 看的是哪个（`插件/编号`）
    plugin_key: String,
    /// 标题栏上插件的页面：哪台主机的、有哪些
    plugin_tabs: (String, Vec<fr_front::view::ViewTab>),
    /// 主机的连接（标题栏上的标签），看着的是哪台的
    links: Vec<LinkTab>,
    link_at: Option<LinkTo>,
    /// 标题栏上量到的（插件的页面放不放得下）
    bar_fit: plugin_tabs::BarFit,
    settings_page: Entity<SettingsPage>,
    /// 看过的仓库（和子仓库）页，留着再看时不用重读；不画成标签
    tabs: Vec<RepoTab>,
    /// 换到仓库页的次数（见 [`RepoTab::seen`]）
    clock: u64,
    /// 显示着的那一页
    page: Page,
    /// 按 Ctrl+Shift+A 打开会话页之前在哪一页：再按一次回去
    before_terms: Page,
    /// 这个窗口看过的各台主机离开时在哪一页（见 `bar.rs` 的 `leave_host`、`return_to_place`）：换回那台时
    /// 回到原处，不是一律回会话页
    places: std::collections::HashMap<String, Place>,
    /// 那一页是仓库标签页时是哪个仓库：回去时按它找。下标靠不住，在会话页上关了、固定了别的标签页
    /// 位置就变了，原来会回到别的仓库，或者一个没有标签页的空页
    before_terms_repo: Option<RepoEntry>,
    /// 后退、前进（标题栏最左边的两个按钮、Alt+←、Alt+→、鼠标侧键）：去过的页面
    history: History<Nav>,
    /// 正在后退、前进：这次换页不记
    traveling: bool,
    /// 从任务的编辑框里去了「管理此主机」（管理预设、安装插件）：离开的是哪一页，退回来接着填
    editing_at: Option<Nav>,
    /// 上次离开会话页时焦点在终端里：退回去时放回去，接着打字
    terms_typing: bool,
    /// 主机移除了、因为有没保存的文件或正在做操作而暂时没关的标签页（已经说过一次，不再说）
    kept_on_removal: Vec<RepoEntry>,
    /// 设置页开着；它盖在当前标签页上面，关掉回到原来那一页
    showing_settings: bool,
    /// 所有工作区里的终端现在怎么样（见 `term_board`）
    board: Entity<TermBoard>,
    /// 会话页（标题栏上的「会话」，Ctrl+Shift+A）
    overview: Entity<TermOverview>,
    /// 各台主机的占用（标题栏、主机菜单）
    load: Entity<HostLoad>,
    host_clock: Entity<HostClock>,
    /// 上一次告诉 `board` 的「正显示着哪个终端」
    told_shown: Option<Shown>,
    /// Kuai 不在前台时发的系统通知（终端停下了）
    /// 系统通知。发、收回都要跨进程调用系统，等的时候系统会接着给窗口派消息，窗口要画，所以不能在
    /// 处理界面更新的半路上做（做了日志里就是几条 `RefCell already borrowed`，少画一帧；1.15 起
    /// 就有，2026-11-18 查到）：都经 `toast_jobs` 交给主线程上的一个任务，一件一件做。这里留着的
    /// 这一份只在退出时用
    toasts: Option<Rc<RefCell<Toasts>>>,
    toast_jobs: mpsc::UnboundedSender<ToastJob>,
    hwnd: Option<Hwnd>,
    applied: Option<Applied>,
    /// 已经决定退出（问过了、升级重启、收到信号）：这次关闭不再问
    quitting: Rc<Cell<bool>>,
    /// 定时任务的提醒：各次运行上次看到的状态
    task_alerts: fr_tasks::tasks::alerts::TaskAlerts,
    /// 任务页「继续对话」开的对话会话：会话列表里有了就到会话页看它
    pending_chat: Option<TermId>,
    _subscriptions: Vec<Subscription>,
    _prompts: Task<()>,
}

impl Workspace {
    pub fn new(
        app: Entity<AppState>,
        updater: Entity<Updater>,
        board: Entity<TermBoard>,
        role: Role,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (primary, prompts, role_host) = match role {
            Role::Primary(prompts) => (true, Some(prompts), None),
            Role::Extra { host } => (false, None, Some(host)),
        };
        let scan = cx.new(|cx| RepoScan::new(app.clone(), cx));
        // 左栏仓库列表上的子仓库、改动数跟着读到的变
        let scan_watch = cx.observe(&scan, |_, _, cx| cx.notify());
        let manager = cx.new(|cx| ManagerView::new(app.clone(), scan.clone(), board.clone(), cx));
        let settings_page = cx.new(|cx| SettingsPage::new(app.clone(), updater.clone(), cx));
        // 主窗口：上次看的那台主机；再开的窗口：要它看的那台。已经移除了就是本机
        let host = {
            let app = app.read(cx);
            let host = role_host.unwrap_or_else(|| app.settings.host.clone());
            match app.server_gone(&host) {
                true => LOCAL.to_string(),
                false => host,
            }
        };
        manager.update(cx, |page, cx| page.set_host(host.clone(), cx));
        fr_ui::plugin_work::now_on(window, &host, cx);
        let overview =
            cx.new(|cx| TermOverview::new(app.clone(), board.clone(), host.clone(), window, cx));
        let load = cx.new(|cx| HostLoad::new(app.clone(), host.clone(), cx));
        let host_clock = cx.new(|cx| HostClock::new(app.clone(), host.clone(), cx));
        let tasks_page =
            cx.new(|cx| TaskPage::new(app.clone(), board.clone(), host.clone(), window, cx));
        let ssh_page = cx.new(|cx| {
            fr_ssh::ssh::SshPage::new(app.clone(), board.clone(), host.clone(), window, cx)
        });
        let quitting = match primary {
            true => {
                let quitting = Rc::new(Cell::new(false));
                cx.set_global(Quitting(quitting.clone()));
                quitting
            }
            false => cx
                .try_global::<Quitting>()
                .map(|shared| shared.0.clone())
                .unwrap_or_default(),
        };
        let group = app.read(cx).host_view(&host).group;
        let roll_sync = fr_ui::sync::HostSync::of(&app, fr_ui::machines::LOCAL, cx);
        let subscriptions = vec![
            // 「远程」页的主机的桌面：和主机菜单里打开的一样，是标题栏上的一个标签
            cx.subscribe_in(&ssh_page, window, |this, page, event, window, cx| match event {
                SshEvent::Desk(id) => {
                    let to = LinkTo::Ssh {
                        home: page.read(cx).home().to_string(),
                        id: id.clone(),
                    };
                    this.link_to(&to, Some(LinkLook::Desk), window, cx);
                }
            }),
            cx.subscribe_in(&load, window, |this, _, _: &ShowOverview, window, cx| {
                this.open_host_section(crate::manager::Section::Overview, window, cx)
            }),
            cx.subscribe_in(&host_clock, window, |this, _, _: &ChangeZone, window, cx| {
                this.open_settings_at(SettingsAt::General, window, cx)
            }),
            cx.subscribe_in(&manager, window, |this, _, event, window, cx| match event {
                ManagerEvent::Open(entry) => this.open(entry.clone(), window, cx),
                ManagerEvent::Rename(entry) => this.rename_repo(entry.clone(), window, cx),
                ManagerEvent::HostAdded(id) => {
                    if *id != this.host {
                        this.adopt_host(id.clone(), window, cx);
                    }
                }
                ManagerEvent::HostKept(id) => this.set_host(id.clone(), window, cx),
                ManagerEvent::AddClosed => this.close_admin(window, cx),
                ManagerEvent::AddHost => this.add_host(window, cx),
                ManagerEvent::Terminals(entry) => this.show_terminals_of(entry, window, cx),
                ManagerEvent::RunInTerminal(entry, start) => {
                    this.new_terminal_for(entry.clone(), start.clone(), window, cx)
                }
                ManagerEvent::Plugins(host) => {
                    this.show_plugin_place(host.clone(), PluginPlace::Installed, window, cx)
                }
                ManagerEvent::RunCommand(start) => {
                    this.show_terms(window, cx);
                    let start = start.clone();
                    this.overview.update(cx, |overview, cx| {
                        overview.new_bare_with(start, window, cx)
                    });
                }
            }),
            cx.subscribe_in(
                &tasks_page,
                window,
                |this, _, event: &TaskPageEvent, window, cx| match event {
                    TaskPageEvent::OpenTerminal(id) => {
                        let row = this.board.read(cx).row(id);
                        if let Some(row) = row {
                            this.go_to_terminal(&row, window, cx);
                        }
                    }
                    // 任务页上点了主机的常驻进程：到「管理此主机」的常驻进程
                    TaskPageEvent::ShowHost(machine) => {
                        if *machine != this.host {
                            this.adopt_host(machine.clone(), window, cx);
                        }
                        this.manager.update(cx, |manager, cx| {
                            manager.show_section(crate::manager::Section::Daemon, None, cx)
                        });
                        this.show_page(Page::Servers, window, cx);
                    }
                    TaskPageEvent::OpenNumber { from, number } => {
                        this.go_to_number(from, number, window, cx)
                    }
                    TaskPageEvent::SwapProvider { program } => {
                        this.swap_provider(program, window, cx)
                    }
                    TaskPageEvent::OpenRepo(entry) => this.open_repo_git(entry, window, cx),
                    TaskPageEvent::Resume { chat, query } => {
                        (this.overview).update(cx, |overview, cx| {
                            overview.open_past(chat, query, window, cx)
                        })
                    }
                    TaskPageEvent::Export { talk, title } => {
                        this.overview.update(cx, |overview, cx| {
                            overview.export_chat(&talk.machine, &talk.term, title, window, cx)
                        })
                    }
                    TaskPageEvent::OpenChat(id) => {
                        this.pending_chat = Some(id.clone());
                        this.open_pending_chat(window, cx);
                    }
                    TaskPageEvent::OpenFile {
                        entry,
                        path,
                        at,
                        dir,
                    } => this.open_session_path(entry, path.clone(), *at, *dir, window, cx),
                },
            ),
            // 设置变了：服务器改名要刷新标签上的名字；服务器被移除了，它上面的仓库的标签页跟着关掉；
            // 经别的电脑连的那台认出来是哪一台了，它上面的标签页换过去；
            // 主题、语言的选项变了就应用到窗口上
            cx.observe_in(&app, window, |this, _, window, cx| {
                this.watch_tasks(window, cx);
                this.leave_removed_host(window, cx);
                this.prune_links(window, cx);
                this.sync_title(window, cx);
                this.drop_tabs_of_removed_servers(window, cx);
                this.remap_duplicate_tabs(window, cx);
                this.apply_settings(window, cx);
                cx.notify();
            }),
            // 记住窗口的位置和大小
            cx.observe_window_bounds(window, |this, window, cx| {
                let state = fr_ui::appearance::window_state(window);
                match this.primary {
                    true => this
                        .app
                        .update(cx, |app, cx| app.set_window_state(state, cx)),
                    false => crate::windows::note_place(this.handle, &this.host, state, cx),
                }
            }),
            // 主题设成「跟随系统」时，Windows 切换深浅色就跟着换
            cx.observe_window_appearance(window, |this, window, cx| {
                this.apply_settings(window, cx);
            }),
            // 窗口不在前台时，显示着的终端不算「正看着」：当场告诉 `board`，不等重画（见 `sync_shown`）
            cx.observe_window_activation(window, |this, window, cx| {
                this.unpark_if_restored(window);
                if window.is_window_active() {
                    // 回到 Kuai 了：系统通知都收回，哪些停下了看标题栏上的个数
                    this.toast_job(ToastJob::Clear);
                    // 断网、睡眠后在等着重连的主机马上试一次，不用等到下一次（最多 30 秒）
                    this.app.update(cx, |app, cx| app.retry_now(cx));
                }
                this.sync_shown(window, cx);
                cx.notify();
            }),
            // 窗口藏起来、最小化了（没失去焦点也算，比如桌面上只剩它一个窗口）：同上
            cx.observe_window_visibility(window, |this, _, window, cx| {
                this.unpark_if_restored(window);
                this.sync_shown(window, cx);
                cx.notify();
            }),
            // 标题栏上「会话」那一项的个数跟着变；会话页里换了选中的、任务页里打开了一次运行的终端，
            // 也要重新告诉 `board`
            cx.observe_in(&board, window, |this, _, window, cx| {
                this.open_pending_chat(window, cx);
                this.watch_tasks(window, cx);
                cx.notify()
            }),
            cx.observe(&overview, |_, _, cx| cx.notify()),
            // Git、文件页空着时的引导是它画的（`render_first_repo`）
            cx.observe(&manager, |_, _, cx| cx.notify()),
            cx.observe(&tasks_page, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &overview,
                window,
                |this, _, event: &Go, window, cx| match event {
                    Go::Repo(entry) => this.open_repo_git(entry, window, cx),
                    Go::Change(entry, path) => {
                        this.open_repo_git(entry, window, cx);
                        if let Some(view) = this.active_repo().map(|tab| tab.view.clone()) {
                            view.update(cx, |view, cx| view.show_change_of(path, window, cx));
                        }
                    }
                    Go::File {
                        entry,
                        path,
                        at,
                        dir,
                    } => this.open_session_path(entry, path.clone(), *at, *dir, window, cx),
                    Go::Task { machine, id } => {
                        let (machine, id) = (machine.clone(), id.clone());
                        this.show_page(Page::Tasks, window, cx);
                        this.tasks_page
                            .update(cx, |page, cx| page.select(&machine, &id, cx));
                    }
                    Go::Quota => {
                        this.open_host_section(crate::manager::Section::Programs, window, cx)
                    }
                    Go::Tasks => {
                        this.tasks_page
                            .update(cx, |page, cx| page.show_list(window, cx));
                        this.show_page(Page::Tasks, window, cx);
                    }
                    Go::Sessions => this.show_terms(window, cx),
                    Go::Run {
                        task,
                        run,
                        term,
                        find,
                    } => {
                        this.show_page(Page::Tasks, window, cx);
                        this.tasks_page.update(cx, |page, cx| {
                            let run = (&*term.machine, &**task, &**run);
                            page.open_found(run, term.clone(), find.clone(), window, cx)
                        });
                    }
                    Go::Session(id) => {
                        let Some(row) = this.board.read(cx).row(id) else {
                            let note = fr_ui::failure::from_text(tr("会话已结束"));
                            return window.push_notification(note, cx);
                        };
                        this.go_to_terminal_anywhere(&row, None, window, cx);
                    }
                    Go::Number { from, number } => this.go_to_number(from, number, window, cx),
                    Go::Compose(host) => {
                        if this.host != *host {
                            this.adopt_host(host.clone(), window, cx);
                        }
                        this.show_terms(window, cx);
                        this.overview
                            .update(cx, |overview, cx| overview.compose(None, window, cx));
                    }
                    Go::Provider { program } => this.swap_provider(program, window, cx),
                },
            ),
            cx.subscribe_in(&board, window, |this, _, event: &Waiting, window, cx| {
                this.terminal_waiting(&event.0, window, cx)
            }),
            // 有主机请求连接其他主机、本机在别处被移除了
            cx.observe_in(&roll_sync, window, |this, _, _, cx| {
                this.roll_changed(cx);
                cx.notify();
            }),
            // 升级：小牌跟着检查、下载的进度变；点了「重启完成升级」先问一下再重启
            cx.observe(&updater, |_, _, cx| cx.notify()),
            cx.subscribe_in(&updater, window, |this, _, event, window, cx| {
                // 重启在点了的那个窗口里问（主窗口可能藏着）
                let here = crate::windows::front(cx)
                    .is_none_or(|front| front.workspace.entity_id() == this.me);
                if !here {
                    return;
                }
                match event {
                    UpdateEvent::Restart => this.restart_for_update(window, cx),
                    // .deb 的新版本在后台装好了：问过再重启。原来装好就直接退出，等认证的那几分钟里
                    // 改了没保存的、新开的终端都没了
                    UpdateEvent::Installed => this.restart_for_update(window, cx),
                }
            }),
            cx.on_app_quit(|this, cx| {
                // 程序级的清理只由主窗口做一遍
                if this.primary {
                    // 退出以后系统通知点不动了，都收回。排队的任务这时不会再跑了，当场做；它正做到
                    // 一半就借不到，那一条留着也无妨
                    if let Some(toasts) = &this.toasts
                        && let Ok(mut toasts) = toasts.try_borrow_mut()
                    {
                        toasts.clear();
                    }
                    // 映射到本机的目录都断开（等在路上的写入落到服务器）
                    this.app.update(cx, |app, _| app.unmount_all());
                    // 端口转发的 ssh 都结束，不留在后台
                    fr_ui::port_forward::stop_all(cx);
                    // 终端看过的时刻、各台主机最后一次连着的时刻存盘：下次启动认得出离开期间的新输出
                    this.board.update(cx, |board, _| board.save_memory());
                    fr_chat::chat::kept::flush(cx);
                    // 主窗口藏着：下次启动时别把它也开出来，让再开的窗口里的第一个当主窗口
                    if this.parked.get()
                        && let Some((host, place)) = crate::windows::take_first_place(cx)
                    {
                        this.app.update(cx, |app, cx| {
                            app.set_window_host(&host, cx);
                            app.set_window_state(place, cx);
                            // 主窗口原来开的仓库页属于原来的主机：不跟着新的主窗口还原
                            app.set_tabs(Vec::new(), Front::Terms);
                        });
                    }
                    // 等着稍后存的设置（窗口位置、开着哪些窗口）这就存：退出以后那个任务不会再跑
                    this.app.read(cx).save();
                }
                async {}
            }),
            // 连上时用的是在弹窗里输入的密码、口令：问要不要存下来，以后连接不再问
            cx.subscribe_in(
                &app,
                window,
                |this, app, typed: &fr_ui::app_state::SecretTyped, _, cx| {
                    if !this.primary {
                        return;
                    }
                    let name = app.read(cx).machine_name(&typed.id).to_string();
                    let text = match typed.passphrase {
                        true => tf!("保存 {name} 的私钥口令？", name),
                        false => tf!("保存 {name} 的登录密码？", name),
                    };
                    let (app, id) = (app.clone(), typed.id.clone());
                    let note = ui::action_note(NotificationType::Info, text, move |_, _, cx| {
                        let (app, id, note) = (app.clone(), id.clone(), cx.entity().downgrade());
                        Button::new("save-typed-secret")
                            .small()
                            .primary()
                            .label(tr("保存"))
                            .on_click(move |_, window, cx| {
                                note.update(cx, |note, cx| note.dismiss(window, cx)).ok();
                                let saving = app.update(cx, |app, cx| app.save_typed_secret(&id, cx));
                                window
                                    .spawn(cx, async move |cx| {
                                        let Err(err) = saving.await else {
                                            return;
                                        };
                                        cx.update(|window, cx| {
                                            let note =
                                                Notification::error(tf!("保存失败：{err}", err))
                                                    .autohide(false);
                                            window.push_notification(note, cx);
                                        })
                                        .ok();
                                    })
                                    .detach();
                            })
                    });
                    // 主窗口可能藏着：弹在最前面的窗口上
                    crate::windows::with_front_window(cx, move |window, cx| {
                        window.push_notification(note, cx)
                    });
                },
            ),
            // 映射那边要说的话（映射上了、没成、写入落不到服务器）
            cx.subscribe_in(
                &app,
                window,
                |this, app, notice: &fr_ui::mapping::Notice, _, cx| {
                    if !this.primary {
                        return;
                    }
                    let note = match notice {
                        fr_ui::mapping::Notice::Info(text) => Notification::info(text.clone()),
                        fr_ui::mapping::Notice::Warning(text) => {
                            Notification::warning(text.clone())
                        }
                        fr_ui::mapping::Notice::Error(text) => {
                            Notification::error(text.clone()).autohide(false)
                        }
                        fr_ui::mapping::Notice::NeedWinFsp if !cfg!(windows) => {
                            Notification::warning(tr(
                                "映射需 fuse3。请安装：sudo apt install fuse3（Fedora：sudo dnf install fuse3）。",
                            ))
                        }
                        fr_ui::mapping::Notice::NeedWinFsp => {
                            let app = app.clone();
                            let text = tr("映射需安装 WinFsp。");
                            ui::action_note(NotificationType::Warning, text, move |_, _, cx| {
                                let (app, note) = (app.clone(), cx.entity().downgrade());
                                Button::new("install-winfsp")
                                    .small()
                                    .primary()
                                    .label(tr("安装 WinFsp"))
                                    .on_click(move |_, window, cx| {
                                        app.update(cx, |app, cx| app.install_winfsp(cx));
                                        // 装的进度和结果另有提示，这一条收起来
                                        note.update(cx, |note, cx| note.dismiss(window, cx)).ok();
                                    })
                            })
                        }
                        fr_ui::mapping::Notice::InstallFailed
                        | fr_ui::mapping::Notice::NoWinget => {
                            let text = match notice {
                                fr_ui::mapping::Notice::NoWinget => tr(
                                    "未找到 winget。请手动安装 WinFsp 后重新映射。",
                                ),
                                _ => tr("WinFsp 安装未完成。"),
                            };
                            ui::action_note(NotificationType::Error, text, move |_, _, cx| {
                                let note = cx.entity().downgrade();
                                Button::new("winfsp-download")
                                    .secondary()
                                    .small()
                                    .label(tr("打开下载页面"))
                                    .on_click(move |_, window, cx| {
                                        let result = fr_ui::mapping::open_winfsp_download();
                                        fr_ui::shell::report(result, window, cx);
                                        note.update(cx, |note, cx| note.dismiss(window, cx)).ok();
                                    })
                            })
                        }
                    };
                    crate::windows::with_front_window(cx, move |window, cx| {
                        window.push_notification(note, cx)
                    });
                },
            ),
        ];
        // 点了关闭（系统的标题栏、Alt+F4；Linux 上自己画的关闭按钮另走 `close_requested`）
        {
            let this = cx.entity().downgrade();
            window.on_window_should_close(cx, move |window, cx| {
                this.update(cx, |this, cx| this.close_requested(window, cx))
                    .unwrap_or(true)
            });
        }
        // Linux：注销桌面、kill、在终端里按 Ctrl+C 时照常退出（映射断开），见 signals.rs
        #[cfg(target_os = "linux")]
        if primary && let Some(mut signals) = fr_ui::signals::listen() {
            use futures::StreamExt as _;
            cx.spawn(async move |this, cx| {
                if let Some(signal) = signals.next().await {
                    log::info!("Received signal {signal}, exiting");
                    this.update(cx, |this, cx| {
                        this.quitting.set(true);
                        cx.quit();
                    })
                    .ok();
                }
            })
            .detach();
        }
        // 系统通知只由主窗口发、收：别的窗口把要发的交给它的那个任务
        let (toasts, toast_jobs) = match primary {
            true => {
                // 点了系统通知：回到 Kuai，前往那个终端
                let (toasts, mut clicks) = Toasts::new();
                let toasts = Rc::new(RefCell::new(toasts));
                let (toast_jobs, mut jobs) = mpsc::unbounded();
                cx.set_global(ToastSender(toast_jobs.clone()));
                cx.spawn({
                    let toasts = toasts.clone();
                    async move |_, _| {
                        while let Some(job) = jobs.next().await {
                            let Ok(mut toasts) = toasts.try_borrow_mut() else {
                                continue;
                            };
                            match job {
                                ToastJob::Show { key, title, body } => {
                                    toasts.show(&key, &title, &body)
                                }
                                ToastJob::Remove(key) => toasts.remove(&key),
                                ToastJob::Clear => toasts.clear(),
                            }
                        }
                    }
                })
                .detach();
                cx.spawn_in(window, async move |this, cx| {
                    while let Some(click) = clicks.next().await {
                        let alive = this.update_in(cx, |this, window, cx| {
                            this.toast_clicked(&click, window, cx);
                        });
                        if alive.is_err() {
                            break;
                        }
                    }
                })
                .detach();
                (Some(toasts), toast_jobs)
            }
            false => {
                let jobs = cx
                    .try_global::<ToastSender>()
                    .map(|sender| sender.0.clone())
                    .unwrap_or_else(|| mpsc::unbounded().0);
                (None, jobs)
            }
        };
        let mut this = Self {
            app: app.clone(),
            updater,
            primary,
            parked: Cell::new(false),
            parked_at: Cell::new(None),
            roll_told: Default::default(),
            gone_told: false,
            keys_told: false,
            handle: window.window_handle(),
            me: cx.entity_id(),
            host,
            titled: None,
            group,
            want_files: false,
            scan,
            tab_fit: Rc::default(),
            tab_aim: None,
            manager,
            tasks_page,
            ssh_page,
            plugin_page: None,
            plugin_key: String::new(),
            plugin_tabs: Default::default(),
            links: Vec::new(),
            link_at: None,
            bar_fit: Default::default(),
            settings_page,
            tabs: Vec::new(),
            clock: 0,
            page: Page::Terms,
            before_terms: Page::Terms,
            places: Default::default(),
            before_terms_repo: None,
            history: History::default(),
            traveling: false,
            editing_at: None,
            terms_typing: false,
            kept_on_removal: Vec::new(),
            showing_settings: false,
            board,
            overview,
            load,
            host_clock,
            told_shown: None,
            toasts,
            toast_jobs,
            hwnd: win::hwnd(window),
            applied: None,
            quitting,
            task_alerts: Default::default(),
            pending_chat: None,
            _subscriptions: subscriptions,
            _prompts: match prompts {
                Some(prompts) => prompt::show_in_front(prompts, cx),
                None => Task::ready(()),
            },
        };
        this._subscriptions.push(scan_watch);
        cx.defer_in(window, |this, window, cx| this.sync_title(window, cx));
        // 再开的窗口：记下位置（下次启动还原），从会话页开始
        if !primary {
            cx.defer_in(window, |this, window, cx| {
                let state = fr_ui::appearance::window_state(window);
                crate::windows::note_place(this.handle, &this.host, state, cx);
            });
        }
        // 主窗口恢复上次显示着的那一页：仓库的 Git 页、文件页回到那个仓库的那一页，远程页、任务页照旧，
        // 别的回到会话页（管理页不恢复）
        let front = match primary {
            true => app.read(cx).tabs().front.clone(),
            false => Front::Terms,
        };
        let files = matches!(front, Front::Files(_));
        this.page = match front {
            Front::Tasks => Page::Tasks,
            Front::Ssh => Page::Ssh,
            Front::Plugin(key) => {
                this.plugin_key = key;
                Page::Plugin
            }
            Front::Repo(entry) | Front::Files(entry) => {
                let tab = this.build_tab(entry, window, cx);
                if files {
                    tab.shown(cx)
                        .update(cx, |view, cx| view.show_files(window, cx));
                }
                this.want_files = files;
                this.tabs.push(tab);
                Page::Repo(0)
            }
            Front::Servers | Front::Workspaces | Front::Terms => Page::Terms,
        };
        this.update_visibility(cx);
        this.apply_settings(window, cx);
        // 一开始显示的那一页也要知道自己显示了（工作区页、服务器页要读子仓库、分支、改动数）
        cx.defer_in(window, |this, window, cx| {
            this.page_changed(None, window, cx)
        });
        this
    }

    /// 把设置里的主题、语言应用到窗口上；和上次一样就不动。
    fn apply_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.app.read(cx).settings.clone();
        let palette = fr_ui::appearance::current_palette(&settings, window);
        let lang = settings.language.resolve();
        let wanted = Applied {
            palette: palette.id,
            lang,
            code: (settings.code_font_size, settings.tab_width),
            fonts: (
                settings.ui_font.clone(),
                settings.ui_font_size,
                settings.chat_font.clone(),
                settings.chat_font_size,
            ),
        };
        let before = self.applied.clone();
        if before.as_ref() == Some(&wanted) {
            return;
        }
        if before.as_ref().map(|a| a.lang) != Some(lang) {
            i18n::set_lang(lang);
            gpui_kit::component::set_locale(lang.code());
            // 启动时不用：标签页都是按当前语言建的。中途换了语言，开着的标签页要跟着换，各台 kuaid
            // 之后写的话（提示、出错原因）也换
            if before.is_some() {
                fr_channel::relang(lang.code());
                fr_ui::instance::introduce();
                let views: Vec<_> = self.tabs.iter().map(|tab| tab.view.clone()).collect();
                for view in views {
                    view.update(cx, |view, cx| view.language_changed(window, cx));
                }
                self.ssh_page
                    .update(cx, |page, cx| page.language_changed(window, cx));
            }
        }
        let palette_changed = before.as_ref().map(|a| a.palette) != Some(palette.id);
        if palette_changed {
            fr_ui::appearance::apply_theme(&settings, window, cx);
        }
        // 代码字号写进主题（组件库的改动视图、编辑器都按它）；换主题时主题会重置，再写一次
        let code_changed = before.as_ref().map(|a| a.code) != Some(wanted.code);
        if code_changed || palette_changed {
            fr_ui::zoom::apply(&settings, cx);
            // Tab 宽度变了：开着的改动按新的宽度重新排
            let tab_changed = before.as_ref().map(|a| a.code.1) != Some(wanted.code.1);
            if before.is_some() && tab_changed {
                let views: Vec<_> = self.tabs.iter().map(|tab| tab.view.clone()).collect();
                for view in views {
                    view.update(cx, |view, cx| view.tab_width_changed(cx));
                }
            }
        }
        // 界面、对话视图的字体和字号也写在主题里，同上
        let fonts_changed = before.as_ref().map(|a| &a.fonts) != Some(&wanted.fonts);
        if fonts_changed || palette_changed {
            fr_ui::fonts::apply(&settings, cx);
        }
        self.applied = Some(wanted);
        window.refresh();
    }

    /// 「重启完成升级」，.deb 的新版本在后台装好了（[`UpdateEvent::Installed`]）也到这里：会丢掉
    /// 东西（没保存的文件、本机终端里在跑的程序、映射的目录里别的程序开着的文件）就先问一下，原来
    /// 只问终端。.deb 的还没装就先去装：装的时候不丢东西，装好了再来问。
    fn restart_for_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.updater.read(cx).installs_first() {
            self.updater.update(cx, |u, cx| u.install_and_relaunch(cx));
            return;
        }
        let losses = self.losses(cx);
        let (updater, quitting) = (self.updater.clone(), self.quitting.clone());
        let restart = Rc::new(move |cx: &mut App| {
            if updater.update(cx, |u, cx| u.install_and_relaunch(cx)) {
                quitting.set(true);
                cx.quit();
            }
        });
        if losses.none() {
            restart(cx);
            return;
        }
        let description = losses.describe(true);
        let (ok, variant) = match losses.unsaved {
            0 => (tr("重启"), ButtonVariant::Primary),
            _ => (tr("放弃修改并重启"), ButtonVariant::Danger),
        };
        window.open_alert_dialog(cx, move |alert, _, _| {
            let restart = restart.clone();
            alert
                .title(tr("重启 Kuai 以完成更新"))
                .description(description.clone())
                .on_ok(|_, _, _| false)
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel")
                                .secondary()
                                .label(tr("取消"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(Button::new("ok").label(ok).with_variant(variant).on_click(
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                restart(cx);
                            },
                        )),
                )
        });
    }

    /// 退出、重启会丢掉的（见 [`Losses`]）。
    fn losses(&self, cx: &App) -> Losses {
        // 别的窗口里没保存的文件也算（读不了正在更新的自己，按实体跳过）
        let others: Vec<Entity<Workspace>> = crate::windows::all(cx)
            .into_iter()
            .filter(|open| open.workspace.entity_id() != self.me)
            .filter_map(|open| open.workspace.upgrade())
            .collect();
        let sum = |count: fn(&Workspace, &App) -> usize| -> usize {
            others.iter().map(|ws| count(ws.read(cx), cx)).sum()
        };
        Losses {
            terminals: self.open_terminals(cx) + sum(Workspace::open_terminals),
            unsaved: self.unsaved_files(cx) + sum(Workspace::unsaved_files),
            busy: self.busy_repos(cx) + sum(Workspace::busy_repos),
            mapped: self.app.read(cx).mapped_open_files(),
        }
    }

    /// 主窗口藏不藏着（同时记到窗口登记表里：找最前面的窗口时要知道）。
    fn set_parked(&self, parked: bool) {
        if self.primary {
            self.parked.set(parked);
            crate::windows::set_parked(parked);
        }
    }

    /// 把最前面的那个窗口叫到前面（主窗口藏着时又启动了一次 Kuai）。
    fn activate_front(cx: &mut Context<Self>) {
        cx.defer(|cx| {
            if let Some(open) = crate::windows::front(cx) {
                open.handle
                    .update(cx, |_, window, _| window.activate_window())
                    .ok();
            }
        });
    }

    /// 关主窗口时还有别的窗口开着：只把它藏起来，程序接着运行（别的窗口照常用）。里面有没保存的
    /// 文件、正在做的 Git 操作先问。
    fn park(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (unsaved, busy) = (self.unsaved_files(cx), self.busy_repos(cx));
        if unsaved + busy == 0 {
            self.park_now(window, cx);
            return;
        }
        let this = cx.entity().downgrade();
        self.confirm_discard(
            tr("关闭此窗口？"),
            unsaved,
            busy,
            window,
            cx,
            move |window, cx| {
                this.update(cx, |this, cx| {
                    // 问的时候别的窗口可能已经关了：这个成了看得见的最后一个，就是退出
                    match crate::windows::others_shown(this.handle, cx) > 0 {
                        true => this.park_now(window, cx),
                        false => this.quit_or_ask(window, cx),
                    }
                })
                .ok();
            },
        );
    }

    /// 要退出了：会丢东西或者设置里要确认的先问，不用问的当场退出。
    fn quit_or_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.confirm_quit(window, cx) {
            self.quitting.set(true);
            cx.quit();
        }
    }

    fn park_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        log::info!("Hid main window because other windows are still open");
        self.set_parked(true);
        // 留着的仓库页都放掉，回到会话页（再拿出来用时从那里开始）
        let was = (!self.showing_settings).then_some(self.page);
        self.showing_settings = false;
        // 没提交的说明记下，再打开这个仓库时放回去
        for tab in &self.tabs {
            save_draft(tab, cx);
        }
        self.tabs.clear();
        self.drop_links();
        self.page = Page::Terms;
        self.page_changed(was, window, cx);
        self.persist(cx);
        self.overview.update(cx, |overview, cx| overview.hidden(cx));
        // Wayland 上「藏起来」是最小化：记下时刻，刚最小化时的回调不当成用户还原
        self.parked_at.set(Some(std::time::Instant::now()));
        // Wayland 上藏不起来，最小化
        match self.hwnd {
            Some(hwnd) => cx.spawn(async move |_, _| win::hide(hwnd)).detach(),
            None => window.minimize_window(),
        }
        cx.notify();
    }

    /// Wayland 上藏不起来、只能最小化：用户从系统里把它还原了（激活着、看得见），就不再算藏着。
    /// 刚最小化那一下的回调不算。
    fn unpark_if_restored(&self, window: &Window) {
        let settled = self
            .parked_at
            .get()
            .is_none_or(|at| at.elapsed() > std::time::Duration::from_millis(800));
        if self.primary && self.hwnd.is_none() && self.parked.get() && settled && in_front(window) {
            self.set_parked(false);
        }
    }

    /// 把藏着的主窗口拿出来用（要开新窗口、打开目录）：看主机 `host`（没给就还是原来那台），到会话页。
    pub(crate) fn unpark(
        &mut self,
        host: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_parked(false);
        if let Some(host) = host
            && host != self.host
        {
            self.adopt_host(host, window, cx);
        }
        self.show_page(Page::Terms, window, cx);
        self.overview
            .update(cx, |overview, cx| overview.shown(window, cx));
        self.show_window(cx);
        if self.hwnd.is_none() {
            window.activate_window();
        }
    }

    /// 关再开的窗口：只关它自己。里面有没保存的文件、正在做的 Git 操作先问。返回要不要现在就关。
    fn close_extra(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (unsaved, busy) = (self.unsaved_files(cx), self.busy_repos(cx));
        if unsaved + busy > 0 {
            let this = cx.entity().downgrade();
            self.confirm_discard(
                tr("关闭此窗口？"),
                unsaved,
                busy,
                window,
                cx,
                move |window, cx| {
                    this.update(cx, |this, cx| {
                        // 问的时候别的窗口可能已经关了：这个成了看得见的最后一个，就是退出
                        match crate::windows::others_shown(this.handle, cx) > 0 {
                            true => {
                                this.release_window(cx);
                                window.remove_window();
                            }
                            false => this.quit_or_ask(window, cx),
                        }
                    })
                    .ok();
                },
            );
            return false;
        }
        // 拿着实体等到这一轮之后：Linux 上自己画的关闭按钮当场就把窗口去掉了，只留弱引用的话
        // 轮到这里时实体已经释放，窗口没从表里去掉，下次启动又开出来
        let this = cx.entity();
        cx.defer(move |cx| this.update(cx, |this, cx| this.release_window(cx)));
        true
    }

    /// 窗口要关了：没提交的说明记下，正显示的终端不再算在看（不然别的窗口报「没有」时被当成这个
    /// 窗口还在看），从窗口表里去掉。
    fn release_window(&mut self, cx: &mut Context<Self>) {
        for tab in &self.tabs {
            save_draft(tab, cx);
        }
        let (board, me, handle) = (self.board.clone(), self.me, self.handle);
        board.update(cx, |board, cx| board.set_shown(me, None, cx));
        crate::windows::forget(handle, cx);
    }

    /// 关窗口、关标签前问一下：`unsaved` 个文件没保存，关掉修改就丢了；`busy` 个仓库正在做 Git 操作，关掉
    /// 会中断。点了确认做 `then`。
    fn confirm_discard(
        &mut self,
        title: impl Into<SharedString>,
        unsaved: usize,
        busy: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl Fn(&mut Window, &mut App) + 'static,
    ) {
        let mut lines = Vec::new();
        if unsaved > 0 {
            lines.push(tf!("{n} 个文件未保存，关闭后修改将丢失。", n = unsaved));
        }
        if busy > 0 {
            lines.push(tf!("{n} 个仓库正在执行 Git 操作，关闭将中断。", n = busy));
        }
        let description = lines.join("\n");
        let ok_label = match unsaved {
            0 => tr("仍然关闭"),
            _ => tr("放弃修改并关闭"),
        };
        let then = Rc::new(then);
        let title = title.into();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let then = then.clone();
            alert
                .title(title.clone())
                .description(description.clone())
                // 回车不执行，要明确点按钮
                .on_ok(|_, _, _| false)
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel")
                                .secondary()
                                .label(tr("取消"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("ok")
                                .label(ok_label)
                                .with_variant(ButtonVariant::Danger)
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    then(window, cx);
                                }),
                        ),
                )
        });
    }

    /// 这个终端的提醒归不归这个窗口弹：归它所在主机的第一个窗口；那台主机没有窗口就归主窗口。
    fn alerts_here(&self, row: &TermRow, cx: &App) -> bool {
        let host = scope::host_of(&row.entry);
        let shows = |ws: &Workspace| ws.host == host && !ws.parked.get();
        let owner = crate::windows::all(cx).into_iter().find(|open| {
            match open.workspace.entity_id() == self.me {
                true => shows(self),
                false => open
                    .workspace
                    .upgrade()
                    .is_some_and(|ws| shows(ws.read(cx))),
            }
        });
        match owner {
            Some(open) => open.workspace.entity_id() == self.me,
            // 那台主机没有窗口：弹在最前面的窗口（主窗口藏着时不弹进看不见的窗口）
            None => match crate::windows::front(cx) {
                Some(open) => open.workspace.entity_id() == self.me,
                None => self.primary,
            },
        }
    }

    /// 在新窗口里打开主机 `host`；`repo` 有值时新窗口一开始显示这个仓库。
    pub(crate) fn open_window(
        &self,
        host: String,
        repo: Option<(RepoEntry, bool)>,
        cx: &mut Context<Self>,
    ) {
        let first = repo.map(|(entry, files)| crate::windows::First::Repo(entry, files));
        // 不自动连接的（插件自动列出的都是）：打开它的窗口就是要用它
        self.app.update(cx, |app, cx| {
            if host != LOCAL && app.knows_server(&host) && !app.server_disabled(&host) {
                drop(app.connect(&host, cx));
            }
        });
        cx.defer(move |cx| crate::windows::open(host, first, None, cx));
    }

    /// 新窗口一开始显示仓库 `entry`（`files` 为真是文件页，不然是 Git 页）。
    pub(crate) fn show_repo(
        &mut self,
        entry: RepoEntry,
        files: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.want_files = files;
        self.open_in_side(entry, window, cx);
    }

    /// 把藏着的、最小化或者被挡住的窗口叫到最前面。
    ///
    /// 放到这一轮更新之后再做：`ShowWindow` 会同步调用窗口过程，GPUI 在那里还要借用整个 App，
    /// 在更新里直接调会撞上正借着的 App（日志里的 `RefCell already borrowed`，这一帧可能不重画）。
    fn show_window(&self, cx: &mut Context<Self>) {
        self.set_parked(false);
        if let Some(hwnd) = self.hwnd {
            cx.spawn(async move |_, _| win::show(hwnd)).detach();
        }
        // 再次启动把窗口叫回来，也当作启动，顺便检查更新
        self.updater
            .update(cx, |updater, cx| updater.window_shown(cx));
    }

    /// 把窗口叫到前面（点了系统通知，又启动了一次 Kuai）。Windows 上 [`Self::show_window`] 会从
    /// 最小化里还原；Linux 上请窗口管理器激活它（最小化的也还原），`token` 是通知服务、启动器给的
    /// 激活令牌（见 `win::activate`）。
    fn bring_to_front(&self, token: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if cfg!(windows) {
            self.show_window(cx);
            return;
        }
        self.set_parked(false);
        self.updater
            .update(cx, |updater, cx| updater.window_shown(cx));
        win::activate(window, token.as_deref());
        // 在 GNOME 的通知面板里点的：面板还开着时窗口管理器不理激活请求，等它关了再请求一次
        cx.spawn_in(window, async move |_, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(400))
                .await;
            cx.update(|window, _| win::activate(window, token.as_deref()))
                .ok();
        })
        .detach();
    }

    /// 这个窗口看的主机（本机是空串）。
    pub(crate) fn host(&self) -> &str {
        &self.host
    }

    /// 点了关闭，返回要不要现在就关。还有别的窗口看得见：只关这一个（主窗口是藏起来）。这是看得见
    /// 的最后一个：就是退出 Kuai，先问一下（见 [`Self::confirm_quit`]），不用问的当场退出；窗口
    /// 不由这里关，等退出时一起关。
    fn close_requested(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.quitting.get() {
            return true;
        }
        if crate::windows::others_shown(self.handle, cx) > 0 {
            return match self.primary {
                true => {
                    self.park(window, cx);
                    false
                }
                false => self.close_extra(window, cx),
            };
        }
        self.quit_or_ask(window, cx);
        false
    }

    /// 退出前问一下，返回问了没有（没问的由调用的地方退出）。会丢东西时总是问（本机终端里有程序
    /// 在运行、文件没保存、映射的目录里别的程序开着文件）；不丢东西的看设置里的「退出前确认」，
    /// 这时可以勾「不再询问」，回车就退出。问的时候一并说：AI 终端接着在主机上跑，但停下了不再
    /// 提醒。
    fn confirm_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let losses = self.losses(cx);
        let optional = losses.none();
        if optional && !self.app.read(cx).settings.confirm_quit {
            return false;
        }
        // 最小化着被关的（任务栏上右键「关闭窗口」）：先拿出来，不然问的那一框看不见
        if !in_front(window) {
            self.bring_to_front(None, window, cx);
        }
        let agents = self.board.read(cx).agents();
        let app = self.app.read(cx);
        let lines: Vec<(SharedString, SharedString, Hsla)> = agents
            .iter()
            .take(4)
            .map(|row| {
                let place = tf!(
                    "{repo} · {state}",
                    repo = app.repo_name(&row.entry),
                    state = fr_term::term_look::state_text(row)
                );
                let color = fr_term::term_look::state_color(row, cx);
                (row.label.clone(), place.into(), color)
            })
            .collect();
        let more = agents.len().saturating_sub(lines.len());
        let mut notes: Vec<SharedString> = Vec::new();
        if !optional {
            notes.extend(
                losses
                    .describe(false)
                    .lines()
                    .map(|line| SharedString::from(line.to_string())),
            );
        }
        if !agents.is_empty() {
            let n = agents.len().to_string();
            notes.push(tf!("退出后，{n} 个 AI 终端仍在主机上运行，但无待查看提醒。", n).into());
        }
        let ok = match (losses.terminals, losses.unsaved) {
            (0, 0) => tr("退出"),
            (0, _) => tr("放弃修改并退出"),
            _ => tr("结束并退出"),
        };
        let variant = match optional {
            true => ButtonVariant::Primary,
            false => ButtonVariant::Danger,
        };
        let never = Rc::new(Cell::new(false));
        let quit = {
            let (never, quitting, app) = (never.clone(), self.quitting.clone(), self.app.clone());
            Rc::new(move |cx: &mut App| {
                if never.get() {
                    app.update(cx, |app, cx| {
                        app.update_settings(cx, |s| s.confirm_quit = false)
                    });
                }
                quitting.set(true);
                cx.quit();
            })
        };
        window.open_dialog(cx, move |dialog, _, cx| {
            let muted = cx.theme().muted_foreground;
            let list = (!lines.is_empty()).then(|| {
                v_flex()
                    .gap(px(4.))
                    .p(px(8.))
                    .rounded(px(ui::RADIUS))
                    .card_face(cx)
                    .children(lines.iter().map(|(name, place, color)| {
                        h_flex()
                            .gap(px(8.))
                            .text_sm()
                            .child(div().flex_none().size(px(7.)).rounded_full().bg(*color))
                            .child(
                                div()
                                    .flex_shrink(1.)
                                    .min_w_0()
                                    .truncate()
                                    .child(name.clone()),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .flex_shrink(10.)
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(place.clone()),
                            )
                    }))
                    .when(more > 0, |list| {
                        list.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(tf!("另有 {n} 个", n = more.to_string())),
                        )
                    })
            });
            let never_box = optional.then(|| {
                let never = never.clone();
                Checkbox::new("quit-never-ask")
                    .label(tr("不再询问"))
                    .checked(never.get())
                    .on_click(move |checked: &bool, window, _| {
                        never.set(*checked);
                        window.refresh();
                    })
            });
            let (by_enter, by_click) = (quit.clone(), quit.clone());
            dialog
                .title(tr("退出 Kuai？"))
                .w(px(460.))
                // 会丢东西时回车不执行，要明确点按钮
                .on_ok(move |_, _, cx| {
                    if optional {
                        by_enter(cx);
                    }
                    optional
                })
                .child(
                    v_flex()
                        .gap_3()
                        .children(notes.iter().map(|note| div().text_sm().child(note.clone())))
                        .children(list)
                        .children(never_box),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel")
                                .secondary()
                                .label(tr("取消"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(Button::new("ok").label(ok).with_variant(variant).on_click(
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                by_click(cx);
                            },
                        )),
                )
        });
        true
    }

    /// 打开本机的目录（命令行给的、再次启动时交过来的）：在仓库中就打开仓库（也加进本机的列表），
    /// 不是仓库先问是否初始化。
    pub fn open_local_dir(&mut self, dir: String, window: &mut Window, cx: &mut Context<Self>) {
        let app = self.app.clone();
        fr_ui::open_dir::open_dir(
            &app,
            None,
            dir,
            window,
            cx,
            |this: &mut Self, entry, window, cx| {
                this.app
                    .update(cx, |app, cx| app.add_repo(entry.clone(), cx));
                this.open(entry, window, cx);
            },
        );
    }

    /// 已经运行时又启动了一次 Kuai（开始菜单、命令行带目录）：显示窗口，带了目录就打开。
    pub fn on_launch_again(
        &mut self,
        request: fr_ui::instance::Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 主窗口藏着：要打开目录就把它拿出来（本机的目录在本机的窗口里看），只是显示就把最前面的
        // 那个窗口叫出来
        if self.parked.get() && request.open.is_some() {
            self.unpark(Some(LOCAL.to_string()), window, cx);
        }
        if request.show {
            match self.parked.get() {
                true => Self::activate_front(cx),
                false => self.bring_to_front(request.activation, window, cx),
            }
        }
        if let Some(dir) = request.open {
            self.open_local_dir(dir, window, cx);
        }
    }

    /// 打开的标签页中，有几个仓库正在做写操作（关窗口、退出前要问：关掉就中断了）。
    fn busy_repos(&self, cx: &App) -> usize {
        self.tabs
            .iter()
            .filter(|tab| tab.view.read(cx).busy_with_subs(cx).is_some())
            .count()
    }

    /// 打开的标签页中，一共有几个文件没保存（退出 Kuai 前要问）。
    fn unsaved_files(&self, cx: &App) -> usize {
        self.tabs
            .iter()
            .map(|tab| tab.view.read(cx).unsaved_with_subs(cx))
            .sum()
    }

    /// 这个窗口里开在 Kuai 进程里、程序还在跑的终端（退出 Kuai 时将结束；开在 kuaid 里的不算）。
    fn open_terminals(&self, cx: &App) -> usize {
        self.overview.read(cx).local_running(cx)
    }

    /// 显示着的仓库标签页（设置页盖着时也算）。
    fn front_repo(&self) -> Option<RepoEntry> {
        match self.page {
            Page::Repo(ix) => self.tabs.get(ix).map(|tab| tab.entry.clone()),
            _ => None,
        }
    }

    /// 标签页变了以后，回到原来显示的那个仓库标签页上；它不在了就是 `fallback`。
    fn refocus(&mut self, front: Option<RepoEntry>, fallback: Page) {
        let Some(entry) = front else {
            return;
        };
        self.page = self
            .tabs
            .iter()
            .position(|tab| tab.entry == entry)
            .map_or(fallback, Page::Repo);
    }

    /// 这个标签页现在关不得：有没保存的文件，或者正在做操作。不经确认就关掉它的地方（移除主机、
    /// 认出重复的主机、批量关闭）先跳过它。
    fn unsafe_to_drop(tab: &RepoTab, cx: &App) -> bool {
        let view = tab.view.read(cx);
        view.unsaved_with_subs(cx) > 0 || view.busy_with_subs(cx).is_some()
    }

    /// 开着仓库 `entry` 的标签页：几个，其中有未保存的文件、正在执行操作的几个（从列表中移除仓库前
    /// 核对）。
    pub(crate) fn tabs_of(&self, entry: &RepoEntry, cx: &App) -> (usize, usize) {
        let mine = self.tabs.iter().filter(|tab| tab.entry.same_repo(entry));
        mine.fold((0, 0), |(open, busy), tab| {
            (open + 1, busy + usize::from(Self::unsafe_to_drop(tab, cx)))
        })
    }

    /// 仓库 `entry` 从列表中移除了：它的标签页关掉（原来只是不画了，页面还开着）。
    pub(crate) fn drop_repo_tabs(
        &mut self,
        entry: &RepoEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.tabs.iter().any(|tab| tab.entry.same_repo(entry)) {
            return;
        }
        let was = (!self.showing_settings).then_some(self.page);
        let front = self.front_repo();
        self.tabs.retain(|tab| !tab.entry.same_repo(entry));
        self.refocus(front, Page::Terms);
        self.page_changed(was, window, cx);
        self.persist(cx);
        cx.notify();
    }

    /// 服务器被移除了：它上面的仓库的标签页跟着关掉，经它连的也关。有没保存的文件、正在做操作的
    /// 先留着（它手上的连接还在，还能存），说一声；存好、做完以后再关（原来直接关，修改就丢了）。
    fn drop_tabs_of_removed_servers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        // 并进了另一条的不关，见 `remap_duplicate_tabs`
        let gone = |entry: &RepoEntry| {
            let left = |id: &&str| app.moved(id).is_none();
            entry.server.as_deref().filter(left).is_some_and(|id| {
                let direct = fr_ui::machines::split_relay(id).map_or(id, |(via, _)| via);
                app.server_gone(direct)
            })
        };
        let (kept, closing): (Vec<&RepoTab>, Vec<&RepoTab>) = self
            .tabs
            .iter()
            .filter(|tab| gone(&tab.entry))
            .partition(|tab| Self::unsafe_to_drop(tab, cx));
        let kept: Vec<RepoEntry> = kept.into_iter().map(|tab| tab.entry.clone()).collect();
        let closing: Vec<RepoEntry> = closing.into_iter().map(|tab| tab.entry.clone()).collect();
        if !closing.is_empty() {
            let was = (!self.showing_settings).then_some(self.page);
            let front = self.front_repo();
            self.tabs.retain(|tab| !closing.contains(&tab.entry));
            // 原来显示的仓库还在就留在它上面，不在了回到会话页
            self.refocus(front, Page::Terms);
            self.page_changed(was, window, cx);
            self.persist(cx);
        }
        let fresh = kept
            .iter()
            .any(|entry| !self.kept_on_removal.contains(entry));
        if fresh {
            let text = tf!(
                "{n} 个仓库有未保存的文件或正在执行操作，未关闭。",
                n = kept.len()
            );
            window.push_notification(Notification::warning(text).autohide(false), cx);
        }
        self.kept_on_removal = kept;
    }

    /// 经别的电脑连的那台认出来就是本机、就是它经由的那台，或者就是本机直接配置的一台（见
    /// `machines::Identities`）：它上面开着的仓库标签页换成那一台的，不再绕路连；那一台的同一个
    /// 已经开着就只留那一个。显示着的跟着换过去，固定着的照样固定。名单里认出是同一台、并成了一条的
    /// （[`AppState::moved`]）也一样。
    fn remap_duplicate_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let repos: Vec<(usize, RepoEntry)> = {
            let app = self.app.read(cx);
            let ids = app.ids();
            self.tabs
                .iter()
                .enumerate()
                // 有没保存的文件、正在做操作的先不换（换就是丢掉这个视图）：处理完以后下一次再换
                .filter(|(_, tab)| !Self::unsafe_to_drop(tab, cx))
                .filter_map(|(ix, tab)| {
                    let now = app.moved_entry(&tab.entry);
                    let to = ids.entry(now.unwrap_or_else(|| tab.entry.clone()));
                    (to != tab.entry).then_some((ix, to))
                })
                .collect()
        };
        if repos.is_empty() {
            return;
        }
        let was = (!self.showing_settings).then_some(self.page);
        // 显示着的那一个换过以后怎么写
        let front = match self.page {
            Page::Repo(ix) => self.tabs.get(ix).map(|tab| {
                repos
                    .iter()
                    .find(|(at, _)| *at == ix)
                    .map_or_else(|| tab.entry.clone(), |(_, to)| to.clone())
            }),
            _ => None,
        };
        // 从后往前换：去掉一个不影响前面那些的位置
        for (ix, to) in repos.into_iter().rev() {
            let from = self.tabs[ix].entry.clone();
            log::info!("Normalized tabs for the same computer: {from:?} -> {to:?}");
            self.app.update(cx, |app, cx| app.repin(&from, &to, cx));
            if self.tabs.iter().any(|tab| tab.entry == to) {
                self.tabs.remove(ix);
            } else {
                let tab = self.build_tab(to, window, cx);
                self.tabs[ix] = tab;
            }
        }
        if let Some(entry) = front {
            self.page = self
                .tabs
                .iter()
                .position(|tab| tab.entry == entry)
                .map_or(Page::Terms, Page::Repo);
        }
        self.page_changed(was, window, cx);
        self.persist(cx);
        cx.notify();
    }

    /// 告诉每个标签页它是不是当前显示的：切到哪一页，哪一页就刷新。
    fn update_visibility(&self, cx: &mut Context<Self>) {
        for (ix, tab) in self.tabs.iter().enumerate() {
            let visible = self.page == Page::Repo(ix) && !self.showing_settings;
            tab.view
                .update(cx, |view, cx| view.set_visible(visible, cx));
        }
    }

    /// 打开仓库（或子仓库）：已经开着就切过去，没开着就在最后加一个标签页。只是开标签页，不放进
    /// 哪个工作区，也不进列表（新加仓库的地方自己先加进列表）。
    pub fn open(&mut self, entry: RepoEntry, window: &mut Window, cx: &mut Context<Self>) {
        if self.send_elsewhere(&entry, cx) {
            return;
        }
        // 开着的仓库的子仓库（标签行上固定的、「⌄」里点的）：在那个仓库里进去，和侧栏进去的是同一个
        // 页面。原来另开一个标签页，同一个子仓库两份页面，打开的文件、草稿各是各的
        if !self.tabs.iter().any(|tab| tab.entry.same_repo(&entry))
            && let Some(ix) = (self.tabs.iter().enumerate())
                .filter(|(_, tab)| tab.entry.contains(&entry))
                .max_by_key(|(_, tab)| tab.entry.path.len())
                .map(|(ix, _)| ix)
        {
            let view = self.tabs[ix].view.clone();
            if view.update(cx, |view, cx| view.open_sub(&entry, window, cx)) {
                self.show_page(Page::Repo(ix), window, cx);
                return;
            }
        }
        let ix = self.ensure_tab(entry, window, cx);
        self.show_page(Page::Repo(ix), window, cx);
    }

    /// 打开仓库，回到它自己这一层（进着子仓库、工作树的退出来）：「⌄」里点了仓库自己。点标签是接着
    /// 上次看的那一层。
    fn open_root_in_side(&mut self, entry: RepoEntry, window: &mut Window, cx: &mut Context<Self>) {
        self.open(entry, window, cx);
        if let Some(view) = self.active_repo().map(|tab| tab.view.clone()) {
            while view.update(cx, |view, cx| view.back_to_root(window, cx)) {}
        }
        self.apply_side(window, cx);
    }

    /// 正看着的仓库：进着子仓库、工作树时是里面那个（标签行按它选中）。
    fn shown_repo(&self, cx: &App) -> Option<RepoEntry> {
        match self.page {
            Page::Repo(ix) => (self.tabs.get(ix)).map(|tab| tab.shown(cx).read(cx).entry().clone()),
            _ => None,
        }
    }

    /// 要打开的仓库是别的主机上的（也不在这台主机的工作区里），那台主机又开着窗口：交给那个窗口
    /// 打开，这个窗口不动。那台主机没有窗口时不管（这个窗口会换到那台主机，见 [`Self::note_repo`]）。
    fn send_elsewhere(&self, entry: &RepoEntry, cx: &mut Context<Self>) -> bool {
        let home = scope::host_of(entry);
        if home == self.host {
            return false;
        }
        let listed = scope::candidates(self.app.read(cx), &self.host)
            .iter()
            .any(|repo| repo.same_repo(entry) || repo.contains(entry));
        if listed {
            return false;
        }
        let other = crate::windows::all(cx).into_iter().find(|open| {
            open.workspace.entity_id() != self.me
                && open.workspace.upgrade().is_some_and(|ws| {
                    let ws = ws.read(cx);
                    ws.host == home && !ws.parked.get()
                })
        });
        let Some(open) = other else {
            return false;
        };
        let (entry, files) = (entry.clone(), self.want_files);
        cx.defer(move |cx| {
            crate::windows::on(&open, cx, |ws, window, cx| {
                window.activate_window();
                ws.show_repo(entry, files, window, cx);
            });
        });
        true
    }

    /// 窗口的标题（任务栏、切换窗口时看的）：主机名在前，开着几个窗口时分得清。主机改了名跟着换。
    pub(crate) fn sync_title(&mut self, window: &mut Window, cx: &App) {
        let name = self.app.read(cx).machine_name(&self.host);
        if self.titled.as_ref() != Some(&name) {
            window.set_window_title(&format!("{name} - {}", fr_ui::app_title()));
            self.titled = Some(name);
        }
    }

    /// 「管理此主机」的仓库列表里选了一个仓库的「新建终端」：到会话页，在这个仓库里新开一个，输入 `start`。
    fn new_terminal_for(
        &mut self,
        entry: RepoEntry,
        start: Option<fr_ui::presets::Start>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_terms(window, cx);
        self.overview.update(cx, |overview, cx| {
            overview.new_terminal_with(entry, start, window, cx)
        });
    }

    /// 这个仓库的标签页在第几个；没开着就建一个加在最后。
    fn ensure_tab(
        &mut self,
        entry: RepoEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        // Windows 上同一个仓库的几种写法算一个（见 [`RepoEntry::same_repo`]），不然从会话页打开没登记
        // 过的子仓库会再开一个标签页
        if let Some(ix) = self.tabs.iter().position(|t| t.entry.same_repo(&entry)) {
            return ix;
        }
        self.evict_idle(cx);
        let tab = self.build_tab(entry, window, cx);
        self.tabs.push(tab);
        self.tabs.len() - 1
    }

    /// 换到一页（标题栏上的三个页面、某个标签页）。设置页开着就关掉。换了就记一步，后退能回来。
    fn show_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let from = self.here(cx);
        self.show_page_from(from, page, window, cx);
    }

    /// 留着的仓库页太多了：最久没看的、现在放得掉的（没有没保存的文件、没在做操作）先放掉。
    fn evict_idle(&mut self, cx: &mut Context<Self>) {
        while self.tabs.len() >= KEEP_REPOS {
            let front = match self.page {
                Page::Repo(ix) => Some(ix),
                _ => None,
            };
            let oldest = self
                .tabs
                .iter()
                .enumerate()
                .filter(|(ix, tab)| Some(*ix) != front && !Self::unsafe_to_drop(tab, cx))
                .min_by_key(|(_, tab)| tab.seen)
                .map(|(ix, _)| ix);
            let Some(ix) = oldest else {
                break;
            };
            self.drop_tab(ix, cx);
        }
    }

    /// 放掉第 `ix` 个留着的仓库页（不是显示着的那个）；说明框里没提交的内容记着，再打开时放回去。
    fn drop_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        let tab = self.tabs.remove(ix);
        save_draft(&tab, cx);
        if let Page::Repo(at) = self.page
            && at > ix
        {
            self.page = Page::Repo(at - 1);
        }
    }

    /// 同 [`Self::show_page`]。`from` 是换页之前在哪：换页前已经改了要去的那一页的样子（选中了别的
    /// 工作区）时，调用的地方要在改之前记下。
    fn show_page_from(
        &mut self,
        from: Nav,
        page: Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 离开会话页时焦点在不在终端里：退回来时照样放回去
        if self.page == Page::Terms && page != Page::Terms && !self.showing_settings {
            self.terms_typing = self.overview.read(cx).typing(window, cx);
        }
        // 设置页盖着时，下面那一页不算显示着
        let was = (!self.showing_settings).then_some(self.page);
        self.showing_settings = false;
        self.page = page;
        if let Page::Repo(ix) = page {
            self.clock += 1;
            if let Some(tab) = self.tabs.get_mut(ix) {
                tab.seen = self.clock;
            }
            self.note_repo(window, cx);
        }
        self.page_changed(was, window, cx);
        self.persist(cx);
        if !self.traveling && self.here(cx) != from {
            self.history.remember(from);
        }
        cx.notify();
    }

    // ---- 后退、前进 ----

    /// 现在在哪一页（设置页盖着时是下面那一页）。
    fn here(&self, cx: &App) -> Nav {
        match self.page {
            Page::Servers => Nav::Servers,
            Page::Terms => Nav::Terms,
            Page::Tasks => Nav::Tasks,
            Page::Ssh => Nav::Ssh,
            Page::Link => self.link_at.clone().map_or(Nav::Terms, Nav::Link),
            Page::Plugin => {
                let item = (self.plugin_page.as_ref())
                    .map_or(String::new(), |(page, _)| page.read(cx).item(cx));
                self.plugin_nav(item)
            }
            Page::Repo(ix) => match self.tabs.get(ix) {
                Some(tab) => Nav::Repo(tab.entry.clone()),
                None => Nav::Terms,
            },
            Page::Empty => Nav::Empty,
        }
    }

    /// 按钮的提示里写的名字。
    fn nav_label(&self, nav: &Nav, cx: &App) -> SharedString {
        let app = self.app.read(cx);
        match nav {
            Nav::Servers => app.machine_name(&self.host),
            Nav::Terms => trc("页面", "会话").into(),
            Nav::Tasks => tr("定时任务").into(),
            Nav::Ssh => trc("标签", "远程").into(),
            Nav::Plugin { host, key, .. } => {
                let tabs = crate::plugin_page::host_tabs(app, host, "page");
                let tab = tabs.into_iter().find(|tab| tab.key == *key);
                tab.map_or(SharedString::default(), |tab| tab.name.into())
            }
            Nav::Link(to) => to.name(app),
            Nav::Empty => "Git".into(),
            Nav::Repo(entry) => app.repo_name(entry),
        }
    }

    /// 后退、前进会到哪（按钮的提示用）；没有是 None。后退时设置页开着是关掉它，在子仓库、工作树
    /// 里是回到上一层。
    fn travel_target(&self, back: bool, cx: &App) -> Option<SharedString> {
        let here = self.here(cx);
        if back {
            if self.showing_settings {
                return Some(self.nav_label(&here, cx));
            }
            // 回到的那一层：进了两层时是外面那个子仓库，不是标签页的仓库
            if let Some(tab) = self.active_repo()
                && let Some(target) = tab.view.read(cx).back_target(cx)
            {
                return Some(self.app.read(cx).repo_name(&target));
            }
            // 会话页里看着归档、搜索对话：先回到归档页、搜索页，再回到会话
            if self.page == Page::Terms
                && let Some(target) = self.overview.read(cx).back_label()
            {
                return Some(target);
            }
        }
        let app = self.app.read(cx);
        self.history
            .peek(back, &here, |nav| {
                reachable(&self.tabs, &self.links, app, nav)
            })
            .map(|nav| self.nav_label(nav, cx))
    }

    /// 后退（标题栏的 ←、Alt+←、鼠标侧键）：设置页开着就关掉它；在子仓库、工作树里先回到上一层；
    /// 会话页里看着归档、搜索对话时先回到归档页、搜索页，再回到会话；不然回到上一页。
    pub fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.showing_settings {
            self.toggle_settings(window, cx);
            return;
        }
        if let Some(tab) = self.active_repo() {
            let view = tab.view.clone();
            if view.update(cx, |view, cx| view.back_to_root(window, cx)) {
                cx.notify();
                return;
            }
        }
        if self.page == Page::Terms {
            let overview = self.overview.clone();
            if overview.update(cx, |overview, cx| overview.back_step(window, cx)) {
                cx.notify();
                return;
            }
        }
        self.travel(true, window, cx);
    }

    /// 前进（标题栏的 →、Alt+→、鼠标侧键）。
    pub fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.travel(false, window, cx);
    }

    fn travel(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.here(cx);
        let (tabs, links, app) = (&self.tabs, &self.links, self.app.read(cx));
        let Some(nav) = self
            .history
            .step(back, here, |nav| reachable(tabs, links, app, nav))
        else {
            return;
        };
        self.traveling = true;
        self.visit(nav.clone(), window, cx);
        self.traveling = false;
        if self.editing_at.as_ref() == Some(&nav) {
            self.editing_at = None;
            fr_tasks::tasks::editor::resume(window, cx);
        }
    }

    /// 回到记下的那一页。
    fn visit(&mut self, nav: Nav, window: &mut Window, cx: &mut Context<Self>) {
        match nav {
            Nav::Servers => self.show_page(Page::Servers, window, cx),
            Nav::Tasks => self.show_page(Page::Tasks, window, cx),
            Nav::Ssh => self.show_page(Page::Ssh, window, cx),
            Nav::Plugin { host, key, item } => {
                if host != self.host {
                    self.adopt_host(host, window, cx);
                }
                self.show_plugin(&key, Some(item), window, cx);
            }
            Nav::Terms => {
                self.show_terms(window, cx);
                if self.terms_typing {
                    self.overview
                        .update(cx, |overview, cx| overview.type_in(window, cx));
                }
            }
            Nav::Link(to) => self.show_link(&to, window, cx),
            Nav::Repo(entry) => self.open(entry, window, cx),
            Nav::Empty => self.show_page(Page::Empty, window, cx),
        }
    }

    /// 到「管理此主机」的仓库列表，筛到工作区 `key`（「打开工作区」，见 [`go_to_workspace`]）。
    fn open_workspace(
        &mut self,
        key: WorkspaceKey,
        _entry: Option<RepoEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let from = self.here(cx);
        self.manager.update(cx, |manager, cx| {
            manager.show_section(crate::manager::Section::Repos, Some(key.id.clone()), cx)
        });
        self.show_page_from(from, Page::Servers, window, cx);
    }

    /// 刚打开的仓库标签页是从哪个工作区来的（工作区页上打开的、会话页里列在哪个工作区下面）：它的
    /// 工作区按钮先写这个。
    fn hint_home(&mut self, home: Option<WorkspaceKey>, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_repo() {
            tab.view.update(cx, |view, cx| view.set_home_hint(home, cx));
        }
    }

    /// 显示着的那一页换了（`was` 是原来显示着的，设置页盖着时是 None）：会话页、工作区页要知道
    /// 自己显示了、不显示了。
    fn page_changed(&mut self, was: Option<Page>, window: &mut Window, cx: &mut Context<Self>) {
        let now = (!self.showing_settings).then_some(self.page);
        if was == now {
            return;
        }
        if was == Some(Page::Terms) {
            self.overview.update(cx, |overview, cx| overview.hidden(cx));
        }
        if was == Some(Page::Servers) {
            self.manager.update(cx, |page, _| page.hidden());
        }
        if was == Some(Page::Tasks) {
            self.tasks_page.update(cx, |page, cx| page.hidden(cx));
        }
        // 全屏着的离开时先退出全屏
        if was == Some(Page::Link)
            && let Some(page) = self.link_page().cloned()
        {
            page.update(cx, |page, cx| page.set_full(false, window, cx));
        }
        if was == Some(Page::Ssh) {
            self.ssh_page.update(cx, |page, cx| page.hidden(cx));
        }
        if now == Some(Page::Ssh) {
            self.ssh_page.update(cx, |page, cx| page.shown(window, cx));
        }
        // 插件的页面不看就关（主机那边跟着关），回来再开
        if now != Some(Page::Plugin) {
            self.plugin_page = None;
        } else if self.plugin_page.is_none() {
            self.open_plugin(String::new(), window, cx);
        }
        // 定时任务算在会话页里：左边一栏照旧，右边换成任务卡片
        if was == Some(Page::Tasks) && now != Some(Page::Tasks) {
            self.overview
                .update(cx, |overview, cx| overview.set_aside(None, cx));
        }
        if now == Some(Page::Tasks) {
            let aside: AnyView = self.tasks_page.clone().into();
            self.overview
                .update(cx, |overview, cx| overview.set_aside(Some(aside), cx));
            self.tasks_page
                .update(cx, |page, cx| page.shown(window, cx));
        }
        if now == Some(Page::Terms) {
            self.overview
                .update(cx, |overview, cx| overview.shown(window, cx));
        }
        if now == Some(Page::Servers) {
            self.manager.update(cx, |page, cx| page.shown(window, cx));
        }
    }

    /// 给仓库改名：只改这里显示的名字，目录不动。留空恢复成目录名。
    /// 对话框里写着仓库的路径，可以复制。
    fn rename_repo(&mut self, entry: RepoEntry, window: &mut Window, cx: &mut Context<Self>) {
        let app = self.app.clone();
        let current = app.read(cx).repo_name(&entry).to_string();
        ask_name(
            tr("重命名仓库"),
            tr("留空使用目录名"),
            current,
            tr("重命名"),
            true,
            Some(entry.path.clone().into()),
            window,
            cx,
            move |name, _, cx| app.update(cx, |app, cx| app.rename_repo(&entry, &name, cx)),
        );
    }

    fn build_tab(
        &mut self,
        entry: RepoEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> RepoTab {
        let app = self.app.clone();
        let view = cx.new(|cx| RepoView::new(entry.clone(), app, window, cx));
        // 仓库页要求打开另一个仓库（子模块）
        cx.subscribe_in(&view, window, |this, view, event, window, cx| match event {
            RepoEvent::Open(entry) => this.open_in_side(entry.clone(), window, cx),
            RepoEvent::Rename(entry) => this.rename_repo(entry.clone(), window, cx),
            RepoEvent::Sessions(entry) => this.show_terminals_of(entry, window, cx),
            RepoEvent::NewSession(entry) => {
                this.show_terms(window, cx);
                let entry = entry.clone();
                this.overview
                    .update(cx, |overview, cx| overview.compose(Some(entry), window, cx));
            }
            RepoEvent::Window(entry) => {
                let files = this.side(cx) == Some(bar::Side::Files);
                let host = this.host.clone();
                this.open_window(host, Some((entry.clone(), files)), cx);
            }
            RepoEvent::Terminal(id) => {
                let row = this.board.read(cx).row(id);
                if let Some(row) = row {
                    this.go_to_terminal(&row, window, cx);
                }
            }
            RepoEvent::Fill {
                entry,
                id,
                text,
                notes,
            } => this.fill_session(entry, id, text, notes, window, cx),
            RepoEvent::NewTerminal { entry, dir, start } => {
                this.show_terms(window, cx);
                let (entry, dir, start) = (entry.clone(), dir.clone(), start.clone());
                this.overview.update(cx, |overview, cx| {
                    overview.new_terminal_in(entry, dir, start, window, cx)
                });
            }
            // 按普通目录打开的成了仓库：登记进列表
            RepoEvent::Inited(entry) => {
                (this.overview).update(cx, |overview, cx| overview.recognize_dir(entry, cx))
            }
            RepoEvent::Page => {
                // 仓库自己换了页（工作树菜单「在文件页中打开」、子仓库里）：标题栏选的跟着实际的
                // 走，切仓库标签、Ctrl+Tab 照它选页。原来只记下，切到别的仓库跳回原来选的那页
                if let Some(tab) = this.active_repo()
                    && tab.view == *view
                {
                    this.want_files = tab.shown(cx).read(cx).on_files();
                }
                this.persist(cx)
            }
        })
        .detach();
        // 上次关这个仓库的标签页时说明框里还有没提交的内容：放回去
        if let Some(draft) = take_draft(&entry, cx) {
            view.update(cx, |view, cx| view.set_draft(draft, window, cx));
        }
        // 标签上的「有改动」「正在做」跟着仓库的状态变
        let observe = cx.observe(&view, |_, _, cx| cx.notify());
        RepoTab {
            entry,
            view,
            seen: 0,
            _observe: observe,
        }
    }

    /// 工作区页上点了一个仓库的终端个数：到会话页，选中它。
    fn show_terminals_of(
        &mut self,
        entry: &RepoEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_terms(window, cx);
        self.overview
            .update(cx, |overview, cx| overview.reveal_repo(entry, window, cx));
    }

    /// 会话页右边显示着的终端接上的 kuaid 终端编号（界面测试核对用）。
    #[cfg(test)]
    pub(crate) fn shown_term_id(&self, cx: &App) -> Option<String> {
        self.overview.read(cx).shown_term_id(cx)
    }

    /// 会话页右边显示着的终端（界面测试用）。
    #[cfg(test)]
    pub(crate) fn shown_term(&self, cx: &App) -> Option<Entity<fr_term::terminal::TerminalView>> {
        self.overview.read(cx).shown_term()
    }

    /// 到会话页（同点标题栏的「会话」，界面测试用）。
    #[cfg(test)]
    pub(crate) fn open_sessions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_terms(window, cx);
    }

    /// 会话页照会话列表再对一遍，同列表推来新的一份（界面测试用）。返回右边显示着的终端在列表里的
    /// 列数。
    #[cfg(test)]
    pub(crate) fn resync_sessions(&mut self, window: &mut Window, cx: &mut Context<Self>) -> u16 {
        (self.overview).update(cx, |overview, cx| overview.resync(window, cx))
    }

    /// 会话页列表里的终端都并排查看（界面测试用）。
    #[cfg(test)]
    pub(crate) fn split_listed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overview
            .update(cx, |overview, cx| overview.split_listed(window, cx));
    }

    /// 「管理此主机 › MCP」（界面测试用）。
    #[cfg(test)]
    pub(crate) fn mcp(&self, cx: &App) -> Entity<crate::mcp_page::McpPage> {
        self.manager.read(cx).mcp().expect("没开着 MCP 页")
    }

    /// 「管理此主机 › 技能」（界面测试用）。
    #[cfg(test)]
    pub(crate) fn skills(&self, cx: &App) -> Entity<crate::skill_page::SkillsPage> {
        self.manager.read(cx).skills().expect("没开着技能页")
    }

    /// 右侧栏当成主机回的是 `about`（界面测试用）。
    #[cfg(test)]
    pub(crate) fn told(&mut self, about: &fr_core::about::About, cx: &mut Context<Self>) {
        (self.overview).update(cx, |overview, cx| overview.told(about, cx));
    }

    /// 会话页右边显示的是不是对话页（界面测试核对用）。
    #[cfg(test)]
    pub(crate) fn chat_shown(&self, cx: &App) -> bool {
        self.overview.read(cx).chat_shown()
    }

    /// 会话页的对话里，查找条写的「第几处 / 共几处」、停在哪一条（界面测试核对用）。
    #[cfg(test)]
    pub(crate) fn found(&self, cx: &App) -> Option<(String, String)> {
        self.overview.read(cx).found(cx)
    }

    /// 会话页的对话输入框里的字（界面测试核对用）。
    #[cfg(test)]
    pub(crate) fn typed(&self, cx: &App) -> String {
        self.overview.read(cx).typed(cx)
    }

    /// 会话页显示着的终端盖没盖着对话（界面测试核对用）。
    #[cfg(test)]
    pub(crate) fn shown_covers(&self, cx: &App) -> Vec<bool> {
        self.overview.read(cx).shown_covers(cx)
    }

    /// 会话页显示着的归档是哪一条、画面上盖没盖着对话（界面测试核对用）。
    #[cfg(test)]
    pub(crate) fn shown_archive_cover(&self, cx: &App) -> Option<(String, bool)> {
        self.overview.read(cx).shown_archive_cover(cx)
    }

    /// 显示着的仓库页是哪个目录的（界面测试核对用）。
    #[cfg(test)]
    pub(crate) fn front_repo_path(&self) -> Option<String> {
        self.front_repo().map(|entry| entry.path)
    }

    /// 标题栏上亮着的是哪一页（界面测试核对用）。
    #[cfg(test)]
    pub(crate) fn front_page(&self, cx: &App) -> &'static str {
        match (self.side(cx), self.page) {
            (Some(bar::Side::Sessions), Page::Tasks) => "tasks",
            (Some(bar::Side::Sessions), _) => "sessions",
            (Some(bar::Side::Git), _) => "git",
            (Some(bar::Side::Files), _) => "files",
            (Some(bar::Side::Ssh), _) => "ssh",
            (None, Page::Plugin) if !self.showing_settings => "plugin",
            (None, _) => "other",
        }
    }

    /// 这台主机的任务里有没有 `id`（界面测试核对用）。
    #[cfg(test)]
    pub(crate) fn knows_task(&self, id: &str, cx: &App) -> bool {
        (self.app.read(cx).task_book(&self.host))
            .is_some_and(|book| book.file.tasks.iter().any(|task| task.id == id))
    }

    /// 打开这台主机上任务 `id` 的详情（界面测试用，同点了任务卡片）。
    #[cfg(test)]
    pub(crate) fn select_task(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.host.clone();
        self.show_page(Page::Tasks, window, cx);
        self.tasks_page
            .update(cx, |page, cx| page.select(&host, id, cx));
    }

    /// 定时任务页打开着详情的任务（界面测试核对用）。
    #[cfg(test)]
    pub(crate) fn selected_task(&self, cx: &App) -> Option<String> {
        let page = self.tasks_page.read(cx);
        page.selected().map(|(_, id)| id.clone())
    }

    /// 主机名单里有没有这台（界面测试核对用）。
    #[cfg(test)]
    pub(crate) fn knows_host(&self, host: &str, cx: &App) -> bool {
        self.app.read(cx).server(host).is_some()
    }

    /// 窗口看的是哪台主机（界面测试核对用）。
    #[cfg(test)]
    pub(crate) fn host_id(&self) -> String {
        self.host.clone()
    }

    /// 开着管理页时停在哪一项（界面测试核对用）。
    #[cfg(test)]
    pub(crate) fn managing(&self, cx: &App) -> Option<crate::manager::Section> {
        (self.page == Page::Servers && !self.showing_settings)
            .then(|| self.manager.read(cx).section())
    }

    /// 设置页开着没有（界面测试核对用）。
    #[cfg(test)]
    pub(crate) fn showing_settings(&self) -> bool {
        self.showing_settings
    }

    /// 打开设置页（Ctrl+,）；已经开着就关掉。
    pub fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was = (!self.showing_settings).then_some(self.page);
        self.showing_settings = !self.showing_settings;
        self.page_changed(was, window, cx);
        self.update_visibility(cx);
        cx.notify();
    }

    /// 到「管理此主机」的预设那一项（新建终端菜单里的「管理预设…」、设置里「新建终端」那一行）。
    pub fn open_host_presets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_host_section(crate::manager::Section::Presets, window, cx);
    }

    /// 到「管理此主机」的某一项（预设、常驻进程里的代理……）。
    pub fn open_host_section(
        &mut self,
        section: crate::manager::Section,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if fr_tasks::tasks::editor::left(window, cx) {
            self.editing_at = Some(self.here(cx));
        }
        self.manager
            .update(cx, |manager, cx| manager.show_section(section, None, cx));
        if self.showing_settings {
            self.toggle_settings(window, cx);
        }
        self.show_page(Page::Servers, window, cx);
    }

    /// 到「管理此主机 › 记忆」，打开项目 `key`。
    pub(crate) fn open_memory(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_host_section(crate::manager::Section::Memory, window, cx);
        let host = self.host.clone();
        self.manager.update(cx, |manager, cx| {
            if let Some(page) = manager.memory_page(&host, cx) {
                page.update(cx, |page, cx| page.show(key, cx));
            }
        });
    }

    /// 界面测试：显示本机的会话 `term`；列表里还没有它回 false。
    #[cfg(test)]
    pub fn show_session(
        &mut self,
        term: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let id = TermId {
            machine: LOCAL.into(),
            term: term.into(),
        };
        let row = self.board.read(cx).row(&id);
        row.is_some_and(|row| {
            self.go_to_terminal(&row, window, cx);
            true
        })
    }

    /// 前往会话号 `number` 指的会话。它的主机没连着：换到那台，连上后由人自己选。
    fn go_to_number(
        &mut self,
        from: &str,
        number: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let refuse = |text: String, window: &mut Window, cx: &mut Context<Self>| {
            window.push_notification(fr_ui::failure::from_text(&text), cx)
        };
        let Some((machine, term)) = self.app.read(cx).locate_number(from, number) else {
            let code = number.split('-').next().unwrap_or_default();
            let text = tf!("未找到编号为 {code} 的主机", code = code);
            return refuse(text, window, cx);
        };
        let id = TermId { machine, term };
        if let Some(row) = self.board.read(cx).row(&id) {
            return self.go_to_terminal_anywhere(&row, None, window, cx);
        }
        if self.app.read(cx).live_conn(&id.machine).is_some() {
            return refuse(tr("会话已结束").to_string(), window, cx);
        }
        self.app
            .update(cx, |app, cx| drop(app.connect(&id.machine, cx)));
        self.adopt_host(id.machine, window, cx);
        self.show_terms(window, cx);
    }

    /// 对话页的「更换提供方」：到「AI 程序」页，标出程序 `program` 的「画面和操作」那一组。
    fn swap_provider(&mut self, program: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_host_section(crate::manager::Section::Programs, window, cx);
        self.manager.update(cx, |manager, cx| {
            manager.point_provider(program, "screen", cx)
        });
    }

    /// 到主机 `host` 的插件页里的一处：已经有它的窗口就用那个窗口，没有就把这个窗口换成它。
    fn show_plugin_place(
        &mut self,
        host: String,
        place: PluginPlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if host != self.host {
            if let Some(open) = self.window_of(&host, cx) {
                cx.defer(move |cx| {
                    open.handle
                        .update(cx, |_, window, cx| {
                            window.activate_window();
                            open.workspace
                                .update(cx, |ws, cx| ws.show_plugin_place(host, place, window, cx))
                                .ok();
                        })
                        .ok();
                });
                return;
            }
            self.set_host(host.clone(), window, cx);
        }
        self.open_host_section(crate::manager::Section::Plugins, window, cx);
        self.manager
            .update(cx, |manager, cx| manager.show_plugin(&host, place, cx));
    }

    /// Ctrl+Shift+A：打开会话页；已经在上面就回到原来那一页。
    pub fn toggle_terms(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Terms && !self.showing_settings {
            let back = match self.before_terms {
                Page::Repo(_) => self
                    .before_terms_repo
                    .as_ref()
                    .and_then(|entry| self.tabs.iter().position(|tab| tab.entry == *entry))
                    .map_or(Page::Terms, Page::Repo),
                page => page,
            };
            self.show_page(back, window, cx);
        } else {
            self.show_terms(window, cx);
        }
    }

    /// Ctrl+Shift+H、欢迎页的「远程」：到远程页。
    pub fn show_ssh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_page(Page::Ssh, window, cx);
    }

    /// 「添加 SSH 主机…」（设置跳板机对话框里的）：到远程页的添加表单。
    pub fn add_ssh_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_page(Page::Ssh, window, cx);
        self.ssh_page
            .update(cx, |page, cx| page.add_host(window, cx));
    }

    /// 到会话页（标题栏上的「会话」）。
    fn show_terms(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Terms {
            self.before_terms = self.page;
            self.before_terms_repo = self.front_repo();
        }
        self.show_page(Page::Terms, window, cx);
    }

    /// 提醒里的「前往」、点了系统通知：到会话页选中这个终端。定时任务开出来的到任务页打开那次运行。
    fn go_to_terminal(&mut self, row: &TermRow, window: &mut Window, cx: &mut Context<Self>) {
        log::info!(
            "Navigating to terminal in {}, index {}",
            row.entry.path,
            row.number
        );
        if let Some(mark) = &row.task {
            let (machine, task, run) = (&row.id.machine, &mark.task, &mark.run);
            self.show_page(Page::Tasks, window, cx);
            self.tasks_page
                .update(cx, |page, cx| page.open_run(machine, task, run, window, cx));
            self.seen_terminal(row, window, cx);
            return;
        }
        self.show_terms(window, cx);
        let slot = row.slot();
        self.overview
            .update(cx, |overview, cx| overview.reveal_term(&slot, window, cx));
        self.seen_terminal(row, window, cx);
    }

    /// 批注填进会话（[`fr_ui::notes`]）：对话会话填进输入框，发出去以后删批注；终端里的 AI 当粘贴送进
    /// 它的输入框，送到了就删。然后到会话页显示它，看过再发。
    fn fill_session(
        &mut self,
        entry: &RepoEntry,
        id: &TermId,
        text: &str,
        notes: &[u64],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.board.read(cx).row(id) else {
            let text = tr("会话已结束或主机连接已断开。");
            window.push_notification(Notification::warning(text), cx);
            return;
        };
        log::info!(
            "Inserted review notes into session {} ({} notes)",
            id.term,
            notes.len()
        );
        // 显示成对话的：填进对话的输入框；别的贴进终端
        if self.overview.read(cx).shows_talk(&row, cx) {
            fr_chat::chat::fill(id, text, entry.clone(), notes.to_vec(), window, cx);
            self.go_to_terminal(&row, window, cx);
            return;
        }
        let Some(conn) = self.board.read(cx).conn(&id.machine) else {
            let host = self.app.read(cx).machine_name(&id.machine);
            window.push_notification(Notification::warning(tf!("{host} 未连接。", host)), cx);
            return;
        };
        self.go_to_terminal(&row, window, cx);
        let call = conn.term_send(&fr_core::protocol::TermSend {
            term: id.term.clone(),
            text: text.to_string(),
            paste: true,
            enter: false,
        });
        let (entry, notes) = (entry.clone(), notes.to_vec());
        cx.spawn_in(window, async move |_, cx| {
            let result = call.await;
            cx.update(|window, cx| match result {
                Ok(()) => fr_ui::notes::remove(&entry, &notes, cx),
                Err(err) => {
                    let text = tf!("填入失败：{err}", err = format!("{err:#}"));
                    window.push_notification(fr_ui::failure::from_text(&text), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// 看过这个终端了：不再算「已停下、没看过」，说它停下了的那条提醒用不着了。
    fn seen_terminal(&mut self, row: &TermRow, window: &mut Window, cx: &mut Context<Self>) {
        self.board
            .update(cx, |board, cx| board.mark_seen(&row.id, cx));
        let key = stopped_note_key(&row.id);
        self.toast_job(ToastJob::Remove(key.to_string()));
        window.remove_notification1::<TerminalStopped>(key, cx);
    }

    /// 从会话页打开一个仓库（工具栏的「打开仓库」、右键菜单、Enter、双击）：打开它的标签页，显示
    /// Git 页。
    fn open_repo_git(&mut self, entry: &RepoEntry, window: &mut Window, cx: &mut Context<Self>) {
        // 不绑仓库的会话没有 Git 可看
        if !self.overview.read(cx).is_git_repo(entry, cx) {
            return;
        }
        self.want_files = false;
        let home = self.overview.read(cx).listed_under(entry, cx);
        self.open(entry.clone(), window, cx);
        self.hint_home(home, cx);
        // 这个标签页里之前进了子仓库、别的工作树：先退回这个仓库本身，不然显示的是里面那一层的
        // Git 页，和会话页里那个终端所在的仓库对不上（同 `open_at`）
        if let Some(view) = self.active_repo().map(|tab| tab.view.clone()) {
            view.update(cx, |view, cx| {
                for _ in 0..4 {
                    if !view.back_to_root(window, cx) {
                        break;
                    }
                }
                view.show_git_page(window, cx);
            });
        }
    }

    /// 点了系统通知：把窗口叫到前面，前往那个终端（它已经不在了就只叫窗口）。
    fn toast_clicked(
        &mut self,
        click: &fr_ui::toast::Click,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tag = click.tag.as_str();
        log::info!(
            "System notification clicked: {tag} (activation token present: {})",
            click.token.is_some()
        );
        let row = tag.rsplit_once('/').and_then(|(machine, term)| {
            let id = TermId {
                machine: machine.to_string(),
                term: term.to_string(),
            };
            self.board.read(cx).row(&id)
        });
        let Some(row) = row else {
            match self.parked.get() {
                true => Self::activate_front(cx),
                false => self.bring_to_front(click.token.clone(), window, cx),
            }
            return;
        };
        self.go_to_terminal_anywhere(&row, click.token.clone(), window, cx);
    }

    /// 前往终端（点了系统通知、右下角提示里的「前往」）：它所在的主机有别的窗口就到那个窗口里看，
    /// 没有就让这个窗口换成那台主机，再前往。
    fn go_to_terminal_anywhere(
        &mut self,
        row: &TermRow,
        token: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let row = row.clone();
        let host = scope::host_of(&row.entry);
        let here = self.host == host && !self.parked.get();
        let other = crate::windows::all(cx).into_iter().find(|open| {
            open.workspace.entity_id() != self.me
                && open
                    .workspace
                    .upgrade()
                    .is_some_and(|ws| ws.read(cx).host == host)
        });
        if let Some(open) = other.filter(|_| !here) {
            cx.defer(move |cx| {
                crate::windows::on(&open, cx, |ws, window, cx| {
                    window.activate_window();
                    ws.go_to_terminal(&row, window, cx);
                });
            });
            return;
        }
        if self.host != host {
            self.adopt_host(host, window, cx);
        }
        self.bring_to_front(token, window, cx);
        self.go_to_terminal(&row, window, cx);
    }

    /// 一个不在眼前的 AI 终端静默久了、对话会话在等确认或做完一轮（待查看）：右下角说一声，带「前往」；
    /// Kuai 不在前台时任务栏上的按钮闪，再发一条系统通知（设置里可以关）。
    fn terminal_waiting(&mut self, row: &TermRow, window: &mut Window, cx: &mut Context<Self>) {
        if !self.app.read(cx).settings.notify_terminal_stopped {
            return;
        }
        // 开着几个窗口时只在一个窗口里提醒
        if !self.alerts_here(row, cx) {
            return;
        }
        // 定时任务的运行另外提醒（[`Self::watch_tasks`]）
        if row.task.is_some() {
            return;
        }
        let app = self.app.read(cx);
        let repo = app.repo_name(&row.entry);
        let wait = match row.kind {
            fr_term::term_board::Kind::Agent(agent) => app.settings.term_alerts.wait(agent),
            _ => fr_term::term_board::QUIET,
        };
        // 对话会话的名字是第一句话，可能很长：提示里只写开头
        let name: SharedString = match row.label.chars().count() > NOTE_NAME_MAX {
            true => {
                let head: String = row.label.chars().take(NOTE_NAME_MAX).collect();
                format!("{}…", head.trim_end()).into()
            }
            false => row.label.clone(),
        };
        // 在等什么：等待确认、等待回答、启动失败（同会话页行尾），别的是有新回复
        let what = match row.needs() {
            true => fr_term::term_board::need_words(row).to_string(),
            false => tr("有新回复").to_string(),
        };
        let text = tf!(
            "{name} {what}（{repo}）",
            name = name.clone(),
            what = what.clone(),
            repo = repo.clone()
        );
        // 第二行：要确认的写要做什么（连着对话的知道），有新回复的写 AI 最后一段回复，认不出回复的终端写
        // 静默了多久
        let doing = (row.talk.as_ref())
            .and_then(|talk| talk.ask.as_ref())
            .and_then(|asked| {
                let items: Vec<_> = asked.item.iter().cloned().collect();
                let ctx = fr_core::agent_view::Ctx {
                    items: &items,
                    cwd: &row.cwd,
                    asked: &asked.ask.item,
                };
                ctx.ask_doing(&asked.ask)
            });
        let told = row.told.as_ref().map(|told| told.msg.clone());
        let doing = doing.or(told);
        let detail = match (row.needs(), doing, row.reply.trim()) {
            (true, doing, _) => doing.unwrap_or_default(),
            (false, _, reply) if !reply.is_empty() => reply.to_string(),
            (false, ..) if row.talk.is_none() && row.hook.is_none() => {
                tf!("静默超过 {span}", span = fr_term::term_board::span(wait))
            }
            _ => String::new(),
        };
        let body = match detail.is_empty() {
            true => repo.to_string(),
            false => format!("{repo}\n{detail}"),
        };
        // 系统通知：标题是谁、在等什么，正文是在哪和上面那一行
        let (toast_key, toast_title, toast_body) = (
            stopped_note_key(&row.id),
            tf!("{name} {what}", name, what),
            body,
        );
        let path = row.entry.path.clone();
        let (this, key, row) = (
            cx.entity().downgrade(),
            stopped_note_key(&row.id),
            row.clone(),
        );
        // 同一个终端只留一条；带按钮的通知默认不会自己收起，这里要它几秒后收起（标题栏上的个数还在）
        let note = ui::action_note(NotificationType::Info, text, move |_, _, _| {
            let (this, row) = (this.clone(), row.clone());
            Button::new("terminal-go")
                .small()
                .primary()
                .label(tr("前往"))
                .on_click(move |_, window, cx| {
                    this.update(cx, |this, cx| {
                        this.go_to_terminal_anywhere(&row, None, window, cx)
                    })
                    .ok();
                })
        })
        .id1::<TerminalStopped>(key)
        .autohide(true);
        log::info!(
            "Terminal needs attention: {}, window {}",
            path,
            if in_front(window) {
                "in foreground"
            } else {
                "in background"
            }
        );
        window.push_notification(note, cx);
        if in_front(window) {
            return;
        }
        // 闪任务栏上的按钮也会让系统当场给窗口发消息，同样放到这一轮更新之外（道理见 `toasts`）
        if let Some(hwnd) = self.hwnd {
            cx.spawn(async move |_, _| win::flash(hwnd)).detach();
        }
        let system = self.app.read(cx).settings.notify_terminal_system;
        // Linux：不发系统通知时请窗口管理器提醒（Dock、任务栏上的图标标出来）。发的话不用：GNOME 对
        // 「请求注意」的窗口另发一条「Kuai 已就绪」，和我们的通知重了
        if !cfg!(windows) && !system {
            window.request_attention();
        }
        if system {
            self.toast_job(ToastJob::Show {
                key: toast_key.to_string(),
                title: toast_title.to_string(),
                body: toast_body.to_string(),
            });
        }
    }

    /// 任务页「继续对话」开的对话会话列进来了：到会话页看它。
    fn open_pending_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = &self.pending_chat else {
            return;
        };
        let Some(row) = self.board.read(cx).row(id) else {
            return;
        };
        self.pending_chat = None;
        self.go_to_terminal(&row, window, cx);
    }

    /// 定时任务的运行要人处理了（等待确认、启动失败），或者跑完了而任务开着「完成时通知」：右下角说一声，
    /// 带「前往」；Kuai 不在前台时再发系统通知（和终端待查看一样受设置管）。
    fn watch_tasks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let alerts = {
            let (app, board) = (self.app.read(cx), self.board.read(cx));
            self.task_alerts.check(app, board)
        };
        if alerts.is_empty() || !self.app.read(cx).settings.notify_terminal_stopped {
            return;
        }
        for alert in alerts {
            if self.alerts_here_host(&alert.machine, cx) {
                self.task_alert(alert, window, cx);
            }
        }
    }

    /// 提醒一次运行（[`Self::watch_tasks`]）。
    fn task_alert(
        &mut self,
        alert: fr_tasks::tasks::alerts::Alert,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use fr_core::tasks::RunState;
        let name = alert.task.name.clone();
        let title = match alert.state {
            RunState::Asking => tf!("定时任务「{name}」等待确认", name = name.as_str()),
            RunState::Failed => tf!("定时任务「{name}」启动失败", name = name.as_str()),
            state if state.failed() => tf!(
                "定时任务「{name}」{state}",
                name = name.as_str(),
                state = state.label()
            ),
            _ => tf!("定时任务「{name}」已完成", name = name.as_str()),
        };
        let body = match alert.state {
            state if state.failed() && !alert.run.reason.is_empty() => alert.run.reason.clone(),
            _ => alert.run.last.clone(),
        };
        let key = format!("task-run:{}:{}", alert.machine, alert.run.id);
        let (this, machine, task, run) = (
            cx.entity().downgrade(),
            alert.machine.clone(),
            alert.task.id.clone(),
            alert.run.id.clone(),
        );
        let go_key = key.clone();
        let note = ui::action_note(NotificationType::Info, title.clone(), move |_, _, _| {
            let (this, machine, task, run, key) = (
                this.clone(),
                machine.clone(),
                task.clone(),
                run.clone(),
                go_key.clone(),
            );
            Button::new("task-run-go")
                .small()
                .primary()
                .label(tr("前往"))
                .on_click(move |_, window, cx| {
                    this.update(cx, |this, cx| {
                        this.show_page(Page::Tasks, window, cx);
                        this.tasks_page.update(cx, |page, cx| {
                            page.open_run(&machine, &task, &run, window, cx)
                        });
                        // 看过了：这条提醒和系统通知都收起
                        this.toast_job(ToastJob::Remove(key.clone()));
                        window.remove_notification1::<TaskRunNote>(
                            SharedString::from(key.clone()),
                            cx,
                        );
                    })
                    .ok();
                })
        })
        .id1::<TaskRunNote>(SharedString::from(key.clone()))
        .autohide(true);
        log::info!(
            "Scheduled task notification: {}, {:?}",
            alert.run.id,
            alert.state
        );
        window.push_notification(note, cx);
        if in_front(window) {
            return;
        }
        if let Some(hwnd) = self.hwnd {
            cx.spawn(async move |_, _| win::flash(hwnd)).detach();
        }
        let system = self.app.read(cx).settings.notify_terminal_system;
        if !cfg!(windows) && !system {
            window.request_attention();
        }
        if system {
            self.toast_job(ToastJob::Show {
                key,
                title: title.to_string(),
                body,
            });
        }
    }

    /// 开着几个窗口时只在一个窗口里提醒主机 `machine` 上的事：看这台主机的那个窗口；没有就是最前面的。
    fn alerts_here_host(&self, machine: &str, cx: &App) -> bool {
        let host = scope::host_of_machine(machine);
        let shows = |ws: &Workspace| ws.host == host && !ws.parked.get();
        let owner = crate::windows::all(cx).into_iter().find(|open| {
            match open.workspace.entity_id() == self.me {
                true => shows(self),
                false => open
                    .workspace
                    .upgrade()
                    .is_some_and(|ws| shows(ws.read(cx))),
            }
        });
        match owner {
            Some(open) => open.workspace.entity_id() == self.me,
            None => match crate::windows::front(cx) {
                Some(open) => open.workspace.entity_id() == self.me,
                None => self.primary,
            },
        }
    }

    /// 交给发系统通知的那个任务去做（见 `toasts`）。
    fn toast_job(&self, job: ToastJob) {
        self.toast_jobs.unbounded_send(job).ok();
    }

    /// 正显示着哪个终端变了：告诉 `board`（显示着的算看过，停下了不提醒）。
    ///
    /// 平时在 `render` 里做；窗口失去焦点、最小化时由窗口的回调当场做一次：最小化以后窗口不再
    /// 重画（GPUI 在最小化时收起重画的回调），只靠 `render` 的话会一直当作有人在看，停下了也
    /// 不提醒。
    fn sync_shown(&mut self, window: &Window, cx: &mut Context<Self>) {
        let shown = self.shown_terminal(window, cx);
        if shown != self.told_shown {
            self.told_shown = shown.clone();
            // 已经看着它了，说它在等的那条提醒收起：不在前台时弹的，回来会压着卡片右下角的按钮
            let seen: Vec<TermId> = match &shown {
                Some(Shown::Term(id) | Shown::Typing(id) | Shown::Task(id)) => vec![id.clone()],
                Some(Shown::Split(ids)) => ids.clone(),
                None => Vec::new(),
            };
            if !seen.is_empty() {
                cx.defer_in(window, move |_, window, cx| {
                    for id in &seen {
                        window.remove_notification1::<TerminalStopped>(stopped_note_key(id), cx);
                    }
                });
            }
            let (board, me) = (self.board.clone(), self.me);
            cx.defer(move |cx| board.update(cx, |board, cx| board.set_shown(me, shown, cx)));
        }
    }

    /// 现在正显示着哪个终端：窗口在前台、看得见时，会话页里选中的（正往里输入的另算），或者当前
    /// 标签页的终端页上那个。
    fn shown_terminal(&self, window: &Window, cx: &App) -> Option<Shown> {
        if !in_front(window) || self.showing_settings {
            return None;
        }
        if self.page == Page::Terms {
            return self.overview.read(cx).shown_for_board(window, cx);
        }
        if self.page == Page::Tasks {
            return self.tasks_page.read(cx).shown_for_board();
        }
        None
    }

    fn active_repo(&self) -> Option<&RepoTab> {
        match self.page {
            Page::Repo(ix) if !self.showing_settings => self.tabs.get(ix),
            _ => None,
        }
    }

    /// 获取、拉取、推送这些操作的快捷键：交给当前仓库（在子仓库里就是子仓库）。
    pub fn git_in_active(
        &mut self,
        op: fr_git::repo::GitShortcut,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.active_repo() {
            tab.shown(cx)
                .update(cx, |view, cx| view.git_shortcut(op, window, cx));
        }
    }

    /// F5：重读当前仓库的状态和提交历史。
    pub fn refresh_active(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_repo() {
            tab.shown(cx).update(cx, |view, cx| view.refresh_now(cx));
        }
    }

    /// Ctrl+W：关掉设置页、管理页；文件页上关掉打开的文件。
    pub fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.showing_settings {
            self.toggle_settings(window, cx);
        } else if self.page == Page::Servers {
            self.close_admin(window, cx);
        } else if self.page == Page::Link {
            self.close_link(window, cx);
        } else if let Some(tab) = self.active_repo() {
            tab.shown(cx).update(cx, |view, cx| {
                view.close_active_file(window, cx);
            });
        }
    }

    /// Ctrl+Shift+E：到文件页（同标题栏的「文件」）。
    pub fn files_in_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_side(true, window, cx);
    }

    /// Ctrl+S：保存当前仓库文件页上显示着的文件。
    pub fn save_in_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_repo() {
            tab.shown(cx)
                .update(cx, |view, cx| view.save_active_file(window, cx));
        }
    }

    /// Ctrl+Shift+V：当前仓库文件页上的 Markdown、网页在预览和源文件之间切换。
    pub fn preview_in_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_repo() {
            tab.shown(cx)
                .update(cx, |view, cx| view.toggle_preview(window, cx));
        }
    }

    /// Ctrl+Shift+`：当前仓库再开一个终端，切到它的终端页显示它（在会话页上时开在那里）。
    pub fn new_terminal_in_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = fr_ui::presets::default_start(&self.active_machine(cx), cx);
        self.start_terminal_in_active(start, window, cx);
    }

    /// 给预设设的快捷键（设置 → 快捷键）：新开一个终端运行它。`preset` 是预设的 id，空的是只开
    /// shell；预设已经删了就不开。
    pub fn run_preset_in_active(
        &mut self,
        preset: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start = match preset.is_empty() {
            true => None,
            false => match fr_ui::presets::all(&self.active_machine(cx), cx)
                .into_iter()
                .find(|p| p.id == preset)
            {
                Some(found) => Some(fr_ui::presets::Start::of(&found)),
                None => return,
            },
        };
        self.start_terminal_in_active(start, window, cx);
    }

    /// 新建终端的快捷键用哪台主机的预设：新终端开在哪台就用哪台的（同侧栏右键）。在仓库上是仓库
    /// 所在的那台；别处开在会话页选中的仓库里（可能是经这台转接的另一台），没选的是窗口的主机。
    /// 原来别处一律用窗口主机的预设，会话页选着转接主机上的仓库时把窗口主机的命令拿到那台去跑。
    fn active_machine(&self, cx: &App) -> String {
        match self.active_repo() {
            Some(tab) => fr_ui::machines::machine_of(&tab.entry).to_string(),
            None => match self.overview.read(cx).target_repo() {
                Some(entry) => fr_ui::machines::machine_of(&entry).to_string(),
                None => self.host.clone(),
            },
        }
    }

    /// 新开一个终端，输入 `start`（None 是只开 shell）：会话页上开在那里选中的仓库里，别处开在
    /// 当前仓库里。
    fn start_terminal_in_active(
        &mut self,
        start: Option<fr_ui::presets::Start>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 在仓库上：开在这个仓库里（仓库页把预设里的变量换好，再交回来到会话页开）
        if let Some(tab) = self.active_repo() {
            tab.shown(cx)
                .update(cx, |view, cx| view.new_terminal_running(start, window, cx));
            return;
        }
        self.show_terms(window, cx);
        self.overview.update(cx, |overview, cx| {
            overview.new_terminal_here(start, window, cx)
        });
    }

    /// Ctrl+`：到当前仓库的会话；已经在会话页上就回到刚才那一页。
    pub fn terminal_in_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entry = self
            .active_repo()
            .map(|tab| tab.shown(cx).read(cx).entry().clone());
        match entry {
            Some(entry) => self.show_terminals_of(&entry, window, cx),
            None => self.toggle_terms(window, cx),
        }
    }

    /// Ctrl+1、Ctrl+2：当前仓库切到本地修改、所有提交。
    pub fn show_in_active(&mut self, changes: bool, window: &mut Window, cx: &mut Context<Self>) {
        // 不在仓库上（会话页）、在文件页上：先到 Git
        if self.side(cx) != Some(bar::Side::Git) {
            self.show_side(false, window, cx);
        }
        if let Some(tab) = self.active_repo() {
            tab.shown(cx).update(cx, |view, cx| {
                if changes {
                    view.show_changes_view(window, cx);
                } else {
                    view.show_history_view(window, cx);
                }
            });
        }
    }

    /// Ctrl+0：在当前仓库的提交列表里回到 HEAD。
    pub fn go_to_head(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_repo() {
            tab.shown(cx)
                .update(cx, |view, cx| view.go_to_head(window, cx));
        }
    }

    /// Ctrl+F：在当前仓库页正看着的东西里找（文件、改动、提交……见 `RepoView::find`），会话页、定时任务页
    /// 上是在显示着的对话里找。
    pub fn find_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Terms && !self.showing_settings {
            (self.overview).update(cx, |overview, cx| overview.find_in_talk(window, cx));
        } else if self.page == Page::Tasks && !self.showing_settings {
            (self.tasks_page).update(cx, |page, cx| page.find_in_talk(window, cx));
        } else if let Some(tab) = self.active_repo() {
            tab.shown(cx).update(cx, |view, cx| view.find(window, cx));
        }
    }

    /// Ctrl+P：命令面板。一个框里搜仓库、命令、当前仓库的分支和标签、文件（见 `command_palette.rs`）。
    /// 原来只能搜仓库；敲仓库名、回车的用法不变。
    pub fn quick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::command_palette::{Chosen, Palette};
        let repo = self.active_repo().map(|tab| tab.shown(cx));
        let (rows, runners) = self.palette_commands(repo.as_ref(), cx);
        let recent = self.app.read(cx).settings.palette_recent.clone();
        let talks = (self.app.read(cx).live_conn(&self.host))
            .is_some_and(|conn| conn.can(fr_core::protocol::CAP_SEARCH));
        let app = self.app.clone();
        let palette = cx.new({
            let repo = repo.clone();
            |cx| Palette::new(app, repo, rows, recent, talks, window, cx)
        });
        let runners = Rc::new(runners);
        cx.subscribe_in(
            &palette,
            window,
            move |this, _, event: &Chosen, window, cx| {
                window.close_dialog(cx);
                this.palette_chosen(event.clone(), &runners, repo.clone(), window, cx);
            },
        )
        .detach();
        crate::command_palette::show(palette, window, cx);
    }

    /// 命令面板里列的命令，和各自怎么做：快捷键登记表里的、当前仓库页的、主窗口的。
    fn palette_commands(
        &self,
        repo: Option<&Entity<RepoView>>,
        cx: &App,
    ) -> (
        Vec<crate::command_palette::CommandRow>,
        std::collections::HashMap<String, PaletteRun>,
    ) {
        use crate::command_palette::CommandRow;
        let mut rows = Vec::new();
        let mut runners = std::collections::HashMap::new();
        let keymap = &self.app.read(cx).settings.keymap;
        // 各条做得成做不成，照实际处理它的地方的条件（原来只看 Git、文件两组要仓库页，别的选了
        // 没反应，还记进「最近用过」）：会话页那几个只在会话页、仓库终端页接；「切换预览」要在文件页
        // 开着 Markdown、网页；预设要是新终端开在的那台主机上有的（同快捷键，见 `active_machine`）
        let shown = repo.map(|repo| repo.read(cx));
        let on_hub = self.page == Page::Terms && !self.showing_settings;
        let previewable = shown.is_some_and(|view| view.can_toggle_preview());
        let presets: Vec<String> = (fr_ui::presets::all(&self.active_machine(cx), cx).into_iter())
            .map(|preset| preset.id)
            .collect();
        for entry in fr_ui::keymap::entries(cx) {
            // 面板自己不列；只列出来看的（终端里的键）没有可做的事
            let Some(action) = entry.make_action().filter(|_| entry.id != "quick") else {
                continue;
            };
            let keys = fr_ui::keymap::keys_of(&entry, keymap)
                .first()
                .map(|keys| fr_ui::keymap::display(keys))
                .unwrap_or_default();
            // 新建终端的各个预设只有名字（「Claude Code」），前面说清是做什么
            let name: SharedString = match entry.preset.is_some() {
                true => tf!("新建终端：{name}", name = entry.name).into(),
                false => entry.name.clone(),
            };
            // Git、文件这两组只在仓库页里有用：别的页面上灰着并写原因，和下面不带快捷键的那些一样
            let needs_repo = matches!(
                entry.group,
                fr_ui::keymap::Group::Git | fr_ui::keymap::Group::File
            );
            let missing_preset = entry
                .preset
                .as_deref()
                .is_some_and(|preset| !preset.is_empty() && !presets.iter().any(|p| p == preset));
            let why_not = if needs_repo && repo.is_none() {
                Some(tr("不在仓库页"))
            } else if entry.group == fr_ui::keymap::Group::Hub && !on_hub {
                Some(tr("不在会话页"))
            } else if entry.id == "file.preview" && !previewable {
                Some(tr("未打开可预览的文件"))
            } else if missing_preset {
                Some(tr("此主机上未找到该预设"))
            } else {
                None
            };
            rows.push(CommandRow {
                also: match entry.id.as_str() {
                    "page.ssh" => "SSH",
                    _ => "",
                },
                id: entry.id.clone(),
                name,
                group: entry.group.title().into(),
                keys: keys.into(),
                why_not: why_not.map(Into::into),
                mark: None,
            });
            runners.insert(entry.id.clone(), PaletteRun::Action(action));
        }
        let view = repo.map(|repo| repo.read(cx));
        for command in fr_git::repo::palette_commands(view, cx) {
            rows.push(CommandRow {
                id: command.id.to_string(),
                name: command.name,
                group: "Git".into(),
                also: "",
                keys: SharedString::default(),
                why_not: command.why_not,
                mark: None,
            });
            runners.insert(command.id.to_string(), PaletteRun::Repo(command.run));
        }
        let app_commands: [(&str, &'static str, &'static str, PaletteAppRun); 11] = [
            (
                "app.open_local",
                tr("添加本机仓库…"),
                tr("仓库"),
                |this, window, cx| {
                    this.show_page(Page::Servers, window, cx);
                    this.manager
                        .update(cx, |manager, cx| manager.open_local(window, cx));
                },
            ),
            (
                "app.new_project",
                tr("新建项目…"),
                tr("仓库"),
                |this, window, cx| {
                    this.show_page(Page::Servers, window, cx);
                    this.manager
                        .update(cx, |manager, cx| manager.new_local_project(window, cx));
                },
            ),
            (
                "app.hosts",
                tr("管理此主机"),
                tr("页面"),
                |this, window, cx| this.manage_hosts(window, cx),
            ),
            (
                "settings.general",
                tr("常规"),
                tr("设置"),
                |this, window, cx| this.open_settings_at(SettingsAt::General, window, cx),
            ),
            (
                "settings.appearance",
                tr("外观"),
                tr("设置"),
                |this, window, cx| this.open_settings_at(SettingsAt::Look, window, cx),
            ),
            (
                "settings.terminal",
                tr("终端"),
                tr("设置"),
                |this, window, cx| this.open_settings_at(SettingsAt::Terminal, window, cx),
            ),
            (
                "settings.alerts",
                tr("提醒"),
                tr("设置"),
                |this, window, cx| this.open_settings_at(SettingsAt::Alerts, window, cx),
            ),
            (
                "settings.sessions",
                tr("AI 会话"),
                tr("设置"),
                |this, window, cx| this.open_settings_at(SettingsAt::Sessions, window, cx),
            ),
            (
                "settings.keys",
                tr("快捷键"),
                tr("设置"),
                |this, window, cx| this.open_settings_at(SettingsAt::Keys, window, cx),
            ),
            (
                "settings.phone",
                tr("手机"),
                tr("设置"),
                |this, window, cx| this.open_settings_at(SettingsAt::Phones, window, cx),
            ),
            (
                "settings.about",
                tr("关于"),
                tr("设置"),
                |this, window, cx| this.open_settings_at(SettingsAt::About, window, cx),
            ),
        ];
        for (id, name, group, run) in app_commands {
            rows.push(CommandRow {
                id: id.to_string(),
                name: name.into(),
                group: group.into(),
                also: "",
                keys: SharedString::default(),
                why_not: None,
                mark: None,
            });
            runners.insert(id.to_string(), PaletteRun::App(run));
        }
        // 插件的：页面，放在这里的命令
        let mut plugged = |key: String, name: String, group: String, icon: String, run| {
            let id = format!("plugin.{key}");
            rows.push(CommandRow {
                id: id.clone(),
                name: name.into(),
                group: group.into(),
                also: "",
                keys: SharedString::default(),
                why_not: None,
                mark: Some(icon.into()),
            });
            runners.insert(id, run);
        };
        let app = self.app.read(cx);
        for tab in crate::plugin_page::host_tabs(app, &self.host, "page") {
            let run = PaletteRun::Plugin(tab.key.clone());
            plugged(tab.key, tab.name, tr("页面").to_string(), tab.icon, run);
        }
        let commands = (app.live_conn(&self.host))
            .map(|conn| fr_core::offers::commands(&conn.hello.machine, "app"))
            .unwrap_or_default();
        for command in commands {
            let (name, by) = (command.shown().to_string(), command.by().to_string());
            let (key, icon) = (command.key(), command.icon.clone());
            plugged(key, name, by, icon, PaletteRun::Command(command));
        }
        (rows, runners)
    }

    /// 打开设置的某一页。
    fn open_settings_at(&mut self, page: SettingsAt, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_page
            .update(cx, |settings, cx| settings.show_at(page, cx));
        if !self.showing_settings {
            self.toggle_settings(window, cx);
        }
    }

    /// 命令面板里选了一项：做它。面板已经关了。
    fn palette_chosen(
        &mut self,
        chosen: crate::command_palette::Chosen,
        runners: &std::collections::HashMap<String, PaletteRun>,
        repo: Option<Entity<RepoView>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::command_palette::Chosen;
        match chosen {
            Chosen::Repo(entry) => self.open(entry, window, cx),
            // 等对话框关掉、焦点回到原处再去，光标才留在搜索框里
            Chosen::Talks(query) => cx.defer_in(window, move |this, window, cx| {
                this.show_terms(window, cx);
                (this.overview).update(cx, |overview, cx| {
                    overview.show_search(Some(&query), window, cx)
                });
            }),
            Chosen::Command(id) => {
                // 记进「最近用过」，下次排前面
                self.app.update(cx, |app, cx| {
                    app.update_settings(cx, |s| {
                        s.palette_recent.retain(|recent| *recent != id);
                        s.palette_recent.insert(0, id.clone());
                        s.palette_recent.truncate(PALETTE_RECENT);
                    })
                });
                match runners.get(&id) {
                    Some(PaletteRun::Action(action)) => {
                        // 等对话框关掉、焦点回到原处再发：有的操作看焦点在哪
                        let action = action.boxed_clone();
                        window.defer(cx, move |window, cx| window.dispatch_action(action, cx));
                    }
                    Some(PaletteRun::Repo(run)) => {
                        if let Some(repo) = repo {
                            repo.update(cx, |view, cx| run(view, window, cx));
                        }
                    }
                    Some(PaletteRun::App(run)) => run(self, window, cx),
                    Some(PaletteRun::Plugin(key)) => self.show_plugin(key, None, window, cx),
                    Some(PaletteRun::Command(command)) => {
                        let target = fr_core::plugins::Target {
                            kind: "app".to_string(),
                            ..Default::default()
                        };
                        let (app, host) = (self.app.clone(), self.host.clone());
                        let command = command.clone();
                        fr_ui::plugin_commands::run(
                            &app,
                            &host,
                            command,
                            target,
                            window,
                            cx,
                            |_, _, _| {},
                        );
                    }
                    None => {}
                }
            }
            Chosen::Ref(target, action) => {
                if let Some(repo) = repo {
                    repo.update(cx, |view, cx| {
                        view.palette_ref_action(&target, action, window, cx)
                    });
                }
            }
            Chosen::File(path, action) => {
                if let Some(repo) = repo {
                    repo.update(cx, |view, cx| {
                        view.palette_file_action(path, action, window, cx)
                    });
                }
            }
        }
    }

    /// Ctrl+Shift+N：选一个仓库，在里面新建终端，到会话页显示它。
    pub fn pick_new_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_terms(window, cx);
        self.overview
            .update(cx, |overview, cx| overview.pick_new_terminal(window, cx));
    }

    /// 告诉各个标签页显不显示，把开着的标签页和显示着的那一页记进设置。
    fn persist(&self, cx: &mut Context<Self>) {
        self.update_visibility(cx);
        // 设置里只记主窗口在哪一页（再开的窗口记的是主机和位置，见 `windows.rs`）
        if !self.primary {
            return;
        }
        // 只记显示着的那个仓库：留着的别的仓库页下次启动不重建
        let repos: Vec<RepoEntry> = self.front_repo().into_iter().collect();
        let front = match self.page {
            Page::Servers => Front::Servers,
            Page::Ssh => Front::Ssh,
            Page::Plugin => Front::Plugin(self.plugin_key.clone()),
            // 连接不还原
            Page::Terms | Page::Empty | Page::Link => Front::Terms,
            Page::Tasks => Front::Tasks,
            Page::Repo(_) => match (repos.first().cloned(), self.side(cx)) {
                (Some(entry), Some(bar::Side::Files)) => Front::Files(entry),
                (Some(entry), _) => Front::Repo(entry),
                (None, _) => Front::Terms,
            },
        };
        self.app.update(cx, |app, _| app.set_tabs(repos, front));
    }

    // ---- 标题栏 ----

    /// 主机名单变了：新来的请求、本机被移除了，各说一声。各个窗口都记着，由最前面的那个说。
    fn roll_changed(&mut self, cx: &mut Context<Self>) {
        let Some(view) = fr_ui::roll::view(&self.app, cx) else {
            return;
        };
        let app = self.app.clone();
        let mut notes: Vec<Notification> = Vec::new();
        for ask in &view.asks {
            if self.roll_told.contains(&ask.machine) {
                continue;
            }
            let (app, machine) = (app.clone(), ask.machine.clone());
            let button =
                move |id: &'static str, label, allow: bool, cx: &mut Context<Notification>| {
                    let (app, machine, note) =
                        (app.clone(), machine.clone(), cx.entity().downgrade());
                    Button::new(id)
                        .small()
                        .label(label)
                        .map(|button| match allow {
                            true => button.primary(),
                            false => button.secondary(),
                        })
                        .on_click(move |_, window, cx| {
                            note.update(cx, |note, cx| note.dismiss(window, cx)).ok();
                            fr_ui::roll::answer(&app, &machine, allow, window, cx);
                        })
                };
            let key: SharedString = ask.machine.clone().into();
            let note = ui::actions_note(
                NotificationType::Info,
                None,
                ask.text.clone(),
                move |_, _, cx| {
                    vec![
                        button("roll-deny", tr("拒绝"), false, cx),
                        button("roll-allow", tr("允许"), true, cx),
                    ]
                },
            );
            notes.push(note.id1::<RollAsked>(key));
        }
        // 答复过的、撤回了的：下次再请求还说
        self.roll_told = view.asks.iter().map(|ask| ask.machine.clone()).collect();
        if view.gone && !self.gone_told {
            let (join, seen) = (app.clone(), app);
            let note = ui::action_note(
                NotificationType::Warning,
                tr("此主机已从主机名单中移除"),
                move |_, _, cx| {
                    let (app, note) = (join.clone(), cx.entity().downgrade());
                    Button::new("roll-again")
                        .small()
                        .primary()
                        .label(tr("重新加入…"))
                        .on_click(move |_, window, cx| {
                            note.update(cx, |note, cx| note.dismiss(window, cx)).ok();
                            crate::join_dialog::show(&app, window, cx);
                        })
                },
            );
            notes.push(
                note.on_close(move |window, cx| fr_ui::roll::dismiss_gone(&seen, window, cx)),
            );
        }
        self.gone_told = view.gone;
        let waiting = !view.waiting.is_empty();
        if waiting && !self.keys_told {
            let app = self.app.clone();
            notes.push(ui::action_note(
                NotificationType::Warning,
                view.waiting.clone(),
                move |_, _, cx| {
                    let (app, note) = (app.clone(), cx.entity().downgrade());
                    Button::new("roll-keys")
                        .small()
                        .primary()
                        .label(tr("完成设置…"))
                        .on_click(move |_, window, cx| {
                            note.update(cx, |note, cx| note.dismiss(window, cx)).ok();
                            fr_ui::roll::write_keys(&app, window, cx);
                        })
                },
            ));
        }
        self.keys_told = waiting;
        let front =
            (crate::windows::front(cx)).is_none_or(|front| front.workspace.entity_id() == self.me);
        if notes.is_empty() || !front {
            return;
        }
        crate::windows::with_front_window(cx, move |window, cx| {
            for note in notes {
                window.push_notification(note, cx);
            }
        });
    }

    /// 第一次用（`docs/design/first-run/` 方向 B）：没有远程主机、本机也没有仓库、没开
    /// 标签页，也没点过「暂时跳过」时，整个窗口是欢迎页。本机的仓库列表还没读到时不算（不然老用户
    /// 启动的那一下会闪出欢迎页）。添加了主机、打开了仓库，它就不再出现。
    fn welcome(&self, cx: &App) -> bool {
        let app = self.app.read(cx);
        !self.showing_settings
            // 点「添加主机…」会切到主机页，点「远程」、按 Ctrl+Shift+H 会切到远程页，都不能再被欢迎页盖住
            && !matches!(
                self.page,
                Page::Servers | Page::Ssh | Page::Plugin | Page::Link
            )
            && !app.settings.welcome_skipped
            && app.settings.servers().is_empty()
            && self.tabs.is_empty()
            && app
                .repos_on(fr_ui::machines::LOCAL)
                .is_some_and(|repos| repos.is_empty())
    }

    /// 欢迎页：三张卡片，底下「暂时跳过」。「加入已有主机」「连接远程主机」整张可点；「在本机开始」里列三件事
    /// （打开仓库、新建项目、克隆），各点各的（`docs/design/host-list/`）。
    fn render_welcome(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (primary, on_primary, act, active, muted, fg, secondary, hover) = (
            theme.primary,
            theme.primary_foreground,
            theme.link,
            theme.list_active,
            theme.muted_foreground,
            theme.foreground,
            theme.secondary,
            theme.list_hover,
        );
        let tones = ui::tones(cx);
        // 卡片的壳：宽度、底；推荐的那张带一圈主色和「推荐」
        let shell = |main: bool| {
            div()
                .relative()
                .flex()
                .flex_col()
                .w(px(260.))
                // 边画在里面
                .p(px(21.))
                .rounded(px(14.))
                .map(|card| match main {
                    true => card.field_face_on(cx),
                    false => card.field_face(cx),
                })
                .when(main, |card| {
                    card.child(
                        div()
                            .absolute()
                            .top(px(14.))
                            .right(px(14.))
                            .px(px(8.))
                            .rounded(px(9.))
                            .bg(active)
                            .text_size(fr_ui::ui::text_px(11.))
                            .text_color(act)
                            .child(tr("推荐")),
                    )
                })
        };
        // 卡片上面的三样：图标、标题、一句说明
        let head = |icon: IconName, title: &'static str, desc: &'static str, main: bool| {
            [
                div()
                    .size(px(42.))
                    .mb(px(14.))
                    .rounded(px(11.))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .bg(if main { primary } else { secondary })
                    .text_color(if main { on_primary } else { tones.icon })
                    .child(Icon::new(icon).size(px(22.)))
                    .into_any_element(),
                div()
                    .text_size(fr_ui::ui::text_px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .mb(px(4.))
                    .child(title)
                    .into_any_element(),
                div()
                    .text_size(fr_ui::ui::text_px(12.5))
                    .text_color(muted)
                    .whitespace_normal()
                    .child(desc)
                    .into_any_element(),
            ]
        };
        // 「在本机开始」里的一行：点了做一件事
        let local_row = |id: &'static str, icon: IconName, label: &'static str, first: bool| {
            h_flex()
                .id(id)
                .h(px(32.))
                .px(px(8.))
                .gap(px(9.))
                .rounded(px(7.))
                .text_size(fr_ui::ui::text_px(13.))
                .cursor_pointer()
                .hover(|s| s.bg(hover))
                .when(first, |row| {
                    row.text_color(act).font_weight(FontWeight::SEMIBOLD)
                })
                .child(Icon::new(icon).size(px(15.)))
                .child(div().flex_1().child(label))
                .child(
                    Icon::new(IconName::ChevronRight)
                        .size(px(14.))
                        .text_color(muted),
                )
        };
        v_flex()
            .id("welcome")
            .size_full()
            .items_center()
            .pt(px(56.))
            .px(px(16.))
            .overflow_y_scroll()
            // Kuai 的标志（和程序图标同一张图）；原来是「主机」图标，和下面第一张卡片的重复
            .child(img(kuai_logo()).size(px(68.)).mb(px(14.)))
            .child(
                div()
                    .text_size(fr_ui::ui::text_px(24.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .mb(px(6.))
                    .child(tr("欢迎使用 Kuai")),
            )
            .child(
                div()
                    .text_size(fr_ui::ui::text_px(13.5))
                    .text_color(muted)
                    .mb(px(26.))
                    .text_center()
                    .child(tr(
                        "在远程主机上用 Git、终端和文件，运行 Claude Code 等 AI 助手。",
                    )),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_center()
                    // 几张一样高：短的把最后一行压到底
                    .items_stretch()
                    .gap(px(16.))
                    .child(
                        shell(true)
                            .id("welcome-join")
                            .cursor_pointer()
                            .hover(|s| s.bg(tones.card_hover))
                            .children(head(
                                IconName::Monitor,
                                tr("加入已有主机"),
                                tr("已在其他主机上使用 Kuai：同步主机名单、插件和预设。"),
                                true,
                            ))
                            .child(div().flex_1().min_h(px(14.)))
                            .child(
                                h_flex()
                                    .gap(px(4.))
                                    .text_size(fr_ui::ui::text_px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(act)
                                    .child(tr("加入…"))
                                    .child(Icon::new(IconName::ChevronRight).size(px(14.))),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                crate::join_dialog::show(&this.app, window, cx)
                            })),
                    )
                    .child(
                        shell(false)
                            .id("welcome-host")
                            .cursor_pointer()
                            .hover(|s| s.bg(tones.card_hover))
                            .children(head(
                                IconName::Server,
                                tr("连接远程主机"),
                                tr("通过 SSH 使用主机上的仓库和终端。"),
                                false,
                            ))
                            .child(div().flex_1().min_h(px(14.)))
                            .child(
                                h_flex()
                                    .gap(px(4.))
                                    .text_size(fr_ui::ui::text_px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(act)
                                    .child(tr("添加主机…"))
                                    .child(Icon::new(IconName::ChevronRight).size(px(14.))),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show_page(Page::Servers, window, cx);
                                this.manager
                                    .update(cx, |manager, cx| manager.add_host(window, cx));
                            })),
                    )
                    .child(
                        shell(false)
                            .children(head(
                                IconName::Laptop,
                                tr("在本机开始"),
                                tr("使用本机 Git 仓库。"),
                                false,
                            ))
                            .child(
                                v_flex()
                                    .mt(px(10.))
                                    .mx(px(-8.))
                                    .mb(px(-8.))
                                    .gap(px(1.))
                                    .child(
                                        local_row(
                                            "welcome-open",
                                            IconName::FolderGit2,
                                            tr("添加本机仓库…"),
                                            true,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.show_page(Page::Servers, window, cx);
                                                this.manager.update(cx, |manager, cx| {
                                                    manager.open_local(window, cx)
                                                });
                                            }),
                                        ),
                                    )
                                    .child(
                                        local_row(
                                            "welcome-new",
                                            IconName::FolderPlus,
                                            tr("新建项目…"),
                                            false,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.show_page(Page::Servers, window, cx);
                                                this.manager.update(cx, |manager, cx| {
                                                    manager.new_local_project(window, cx)
                                                });
                                            }),
                                        ),
                                    )
                                    .child(
                                        local_row(
                                            "welcome-clone",
                                            IconName::Download,
                                            tr("克隆…"),
                                            false,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.show_page(Page::Servers, window, cx);
                                                this.manager.update(cx, |manager, cx| {
                                                    manager.clone_local(window, cx)
                                                });
                                            }),
                                        ),
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .id("welcome-skip")
                    .mt(px(22.))
                    .text_size(fr_ui::ui::text_px(12.5))
                    .text_color(muted)
                    .cursor_pointer()
                    .hover(|s| s.text_color(fg).underline())
                    .child(tr("暂时跳过"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app.update(cx, |app, cx| {
                            app.update_settings(cx, |settings| settings.welcome_skipped = true)
                        });
                        cx.notify();
                    })),
            )
            .into_any_element()
    }
}

/// 服务器连没连上：一句话和圆点的颜色。
pub(crate) fn machine_status(state: &AppState, machine: &str, cx: &App) -> (SharedString, Hsla) {
    let theme = cx.theme();
    if state.server_disabled(machine) {
        return (tr("已停用").into(), theme.muted_foreground);
    }
    if state.closed_for(machine).as_deref() == Some(machine) {
        return (trc("常驻进程", "已关闭").into(), theme.muted_foreground);
    }
    match state.machine(machine) {
        Some(loaded) if loaded.live => (tr("已连接").into(), theme.foreground),
        Some(_) => (tr("已断开").into(), theme.muted_foreground),
        None => match state.status(machine) {
            fr_ui::app_state::ConnStatus::Connecting => {
                (tr("正在连接…").into(), theme.muted_foreground)
            }
            // 和服务器页一样写「连接失败」（原因在服务器页上）
            fr_ui::app_state::ConnStatus::Failed(_) => (tr("连接失败").into(), theme.danger),
            _ => (tr("未连接").into(), theme.muted_foreground),
        },
    }
}

/// 「终端待查看」那条提醒的类别（同一个终端只留一条，前往以后去掉）。
struct TerminalStopped;

/// 有主机请求连接其他主机的那条提醒的类别（同一台只留一条）。
struct RollAsked;

/// 定时任务的运行那条提醒的类别（同一次运行只留一条）。
struct TaskRunNote;

/// 交给发系统通知的那个任务做的事（见 `Workspace::toasts`）。
enum ToastJob {
    Show {
        key: String,
        title: String,
        body: String,
    },
    /// 收回一条：已经去看过那个终端了
    Remove(String),
    Clear,
}

/// Kuai 的标志：和程序图标同一张图，只解一次。
pub(crate) fn kuai_logo() -> Arc<Image> {
    static LOGO: std::sync::OnceLock<Arc<Image>> = std::sync::OnceLock::new();
    LOGO.get_or_init(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/icon.png").to_vec(),
        ))
    })
    .clone()
}

/// 窗口在用户眼前：激活着，而且看得见。最小化的不算，哪怕还激活着（桌面上只剩它一个窗口时
/// 最小化不一定失去激活）。
fn in_front(window: &Window) -> bool {
    window.is_window_active() && window.visibility() != WindowVisibility::Hidden
}

fn stopped_note_key(id: &TermId) -> SharedString {
    format!("{}/{}", id.machine, id.term).into()
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 桌面全屏时整个窗口都是它的
        let full = self.link_full(cx);
        let title_bar = (!full).then(|| self.render_title_bar(window, cx).into_any_element());
        self.sync_shown(window, cx);
        let theme = cx.theme();
        let (bg, fg) = (theme.background, theme.foreground);
        let welcome = self.welcome(cx);
        let content = if welcome {
            self.render_welcome(cx)
        } else if self.showing_settings {
            self.settings_page.clone().into_any_element()
        } else {
            match self.page {
                Page::Servers => self.manager.clone().into_any_element(),
                // 定时任务画在会话页里（右边那一块），见 `page_changed`
                Page::Terms | Page::Tasks => self.overview.clone().into_any_element(),
                Page::Ssh => self.ssh_page.clone().into_any_element(),
                Page::Link => match self.link_page() {
                    Some(page) => page.clone().into_any_element(),
                    None => div().into_any_element(),
                },
                Page::Plugin => match &self.plugin_page {
                    Some((page, _)) if page.read(cx).has_view(cx) => {
                        page.clone().into_any_element()
                    }
                    _ => self.render_offline(cx),
                },
                Page::Repo(ix) => match self.tabs.get(ix) {
                    Some(tab) => tab.view.clone().into_any_element(),
                    None => self.render_no_repo(cx),
                },
                // 没有仓库可看：上面的标签行照样在（换工作区、加仓库）
                Page::Empty => self.render_no_repo(cx),
            }
        };
        // Git、文件：标题栏下面一行仓库标签
        let repo_tabs = (!welcome
            && !self.showing_settings
            && matches!(self.page, Page::Repo(_) | Page::Empty))
        .then(|| self.render_repo_tabs(window, cx));
        let conn = (!welcome && !full).then(|| self.render_conn(cx)).flatten();
        v_flex()
            .relative()
            .size_full()
            .bg(bg)
            .text_color(fg)
            // 鼠标侧键：后退、前进
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, window, cx| this.go_back(window, cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, window, cx| this.go_forward(window, cx)),
            )
            // 焦点在哪都收得到：鼠标底下的终端按它画链接的线
            .on_modifiers_changed(|event, _, cx| fr_term::terminal::modifiers_changed(event, cx))
            // 最后一次输入是键盘时（刚在终端里敲过字），GPUI 认为什么都没被鼠标指着，从别的窗口拖进来
            // 的文件放不下去：补一次鼠标移动，让它重新认
            .on_drag_move(|event: &DragMoveEvent<ExternalPaths>, window, cx| {
                if !window.last_input_was_keyboard() {
                    return;
                }
                let position = event.event.position;
                window.defer(cx, move |window, cx| {
                    let moved = MouseMoveEvent {
                        position,
                        pressed_button: Some(MouseButton::Left),
                        modifiers: window.modifiers(),
                    };
                    window.dispatch_event(PlatformInput::MouseMove(moved), cx);
                });
            })
            .child(ui::tooltip_guard())
            .children(title_bar)
            .children(repo_tabs)
            .children(conn)
            .child(div().flex_1().min_h_0().child(content))
            // 插件正做着的事：右下角的卡片
            .when(!full, |page| {
                page.child(fr_ui::plugin_work::cards(window, cx))
            })
    }
}

/// 命令面板里记几条最近用过的命令
const PALETTE_RECENT: usize = 8;

type PaletteAppRun = fn(&mut Workspace, &mut Window, &mut Context<Workspace>);

/// 命令面板里一条命令怎么做。
enum PaletteRun {
    /// 快捷键登记表里的：发这个动作，和按快捷键一样
    Action(Box<dyn Action>),
    /// 当前仓库页的
    Repo(fn(&mut RepoView, &mut Window, &mut Context<RepoView>)),
    /// 主窗口的
    App(PaletteAppRun),
    /// 插件的页面（`插件/编号`）
    Plugin(String),
    /// 插件放在快速打开里的命令
    Command(fr_core::offers::Offer),
}

/// 选仓库的框里选中了一个仓库；路径是空的是「不选仓库」（[`no_repo`]）。
pub(crate) struct Picked(pub RepoEntry);

/// 选仓库的框最下面点了「其他目录…」：要在一个不是仓库的目录里开会话，由调用的地方去选目录。
pub(crate) struct PickDir;

impl EventEmitter<PickDir> for QuickOpen {}

/// 新建会话的对话框里的「不选仓库」：会话开在主机上新建的临时目录里。
pub(crate) fn no_repo() -> RepoEntry {
    RepoEntry {
        server: None,
        path: String::new(),
    }
}

/// 命令面板的按键上下文：Tab、Shift+Tab 在里面另有用处（见 `main.rs`）。
pub(crate) const QUICK_OPEN_CONTEXT: &str = "QuickOpen";

/// 选仓库的框：一个输入框加仓库列表，输入的字按名字和路径筛选。
pub(crate) struct QuickOpen {
    app: Entity<AppState>,
    input: Entity<InputState>,
    /// 高亮的（回车会选的）是哪个仓库：按仓库记，不按第几行（列表会变：别的主机连上了，列表里多了
    /// 仓库）。None 是第一个；画的时候记成画出来高亮的那个，之后列表变了它也不跟着换
    selected: Option<RepoEntry>,
    /// 只列这台主机上的仓库（一个窗口只属于一台主机）
    host: String,
    /// 按工作区筛：空的是全部，`-` 是未加入工作区的，别的是工作区的 id。这台主机的窗口记着上次选的
    filter: String,
    /// 选来放进这个工作区的（仓库标签行「+」里的「此主机上的仓库…」）：不列已经在里面的，不列「不选
    /// 仓库」和「其他目录…」
    adding: Option<WorkspaceKey>,
    _subscription: Subscription,
}

impl EventEmitter<Picked> for QuickOpen {}

/// 把选仓库的框弹出来（选中以后的事由订阅 [`Picked`] 的那一方做，记得关掉对话框）。
pub(crate) fn show_picker(
    picker: Entity<QuickOpen>,
    title: SharedString,
    window: &mut Window,
    cx: &mut App,
) {
    // 点按钮（会话页标题行的 +、标题栏的 +）弹出来的：鼠标还停在按钮上，排着队的提示半秒后会盖在
    // 对话框的标题上
    ui::cancel_pending_tip(window, cx);
    let first_build = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        // 对话框打开的那一刻焦点会被它拿走，打开后再放到输入框
        if first_build.replace(false) {
            let input = picker.read(cx).input.clone();
            input.focus_handle(cx).focus(window, cx);
        }
        let on_enter = picker.clone();
        dialog
            .title(title.clone())
            .w(px(620.))
            // 回车选中高亮的那个
            .on_ok(move |_, _, cx| {
                on_enter.update(cx, |picker, cx| picker.pick_selected(cx));
                false
            })
            .child(picker.clone())
    });
}

impl QuickOpen {
    pub(crate) fn new(
        app: Entity<AppState>,
        host: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = app.read(cx).host_view(&host).pick;
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("按仓库名称或路径查找")));
        let subscription = cx.subscribe(&input, |this: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                // 筛选的字变了：回到第一个
                this.selected = None;
                cx.notify();
            }
        });
        Self {
            app,
            input,
            selected: None,
            host,
            filter,
            adding: None,
            _subscription: subscription,
        }
    }

    /// 选来放进工作区 `key` 的（见 `adding`）。上次筛的正是它的话改回全部（里面的都不列）。
    pub(crate) fn adding_to(mut self, key: WorkspaceKey) -> Self {
        if self.filter == key.id {
            self.filter.clear();
        }
        self.adding = Some(key);
        self
    }

    /// 这台主机上能选的仓库。
    fn candidates(&self, app: &AppState) -> Vec<RepoEntry> {
        scope::candidates(app, &self.host)
    }

    /// 仓库在不在筛的那个工作区里（子仓库跟着它所在的仓库算）。
    fn in_filter(&self, app: &AppState, entry: &RepoEntry, filter: &str) -> bool {
        use fr_ui::settings::WsPick;
        match filter {
            "" => true,
            "-" => scope::in_group(app, &self.host, entry, &WsPick::Unbound),
            id => scope::in_group(app, &self.host, entry, &WsPick::Workspace(id.to_string())),
        }
    }

    /// 筛的那个工作区还在不在：不在了（删了）当作没筛。
    fn filter(&self, app: &AppState) -> String {
        let known = match self.filter.as_str() {
            "" | "-" => true,
            id => app
                .workspaces_on(&self.host)
                .unwrap_or_default()
                .iter()
                .any(|(key, ..)| key.id == id),
        };
        if known {
            self.filter.clone()
        } else {
            String::new()
        }
    }

    fn set_filter(&mut self, filter: String, cx: &mut Context<Self>) {
        self.filter = filter.clone();
        self.selected = None;
        let host = self.host.clone();
        self.app.update(cx, |app, cx| {
            app.edit_host_view(&host, cx, |view| view.pick = filter)
        });
        cx.notify();
    }

    /// 匹配输入内容的仓库：名字、路径、服务器名里有这几个字（不分大小写）。各台电脑列表里的仓库，
    /// 行尾写它在哪个工作区（不在的写「未加入工作区」）。
    fn matches(&self, cx: &App) -> Vec<(RepoEntry, SharedString, Option<SharedString>)> {
        let needle = self.input.read(cx).value().trim().to_lowercase();
        let app = self.app.read(cx);
        let wanted = |(entry, title, _): &(RepoEntry, SharedString, Option<SharedString>)| {
            needle.is_empty()
                || title.to_lowercase().contains(&needle)
                || entry.path.to_lowercase().contains(&needle)
        };
        let filter = self.filter(app);
        // 最前面一行「不选仓库」（筛了工作区也在；输入的字对不上时不列）
        let bare: SharedString = tr("不选仓库").into();
        let bare = (self.adding.is_none()
            && (needle.is_empty() || bare.to_lowercase().contains(&needle)))
        .then(|| (no_repo(), bare, Some(tr("临时目录").into())));
        let taken = (self.adding.as_ref()).map_or_else(Vec::new, |key| app.members(key));
        bare.into_iter()
            .chain(
                self.candidates(app)
                    .into_iter()
                    .filter(|entry| self.in_filter(app, entry, &filter))
                    .filter(|entry| !taken.iter().any(|member| member.same_repo(entry)))
                    .map(|entry| {
                        let place = match app.workspace_of(&entry) {
                            Some(key) => app.workspace_name(&key),
                            None => tr("未加入工作区").into(),
                        };
                        // 列的都是这台主机的，名字后面不用再写主机
                        let title = app.repo_name(&entry);
                        (entry, title, Some(place))
                    })
                    .filter(wanted),
            )
            .collect()
    }

    /// 回车：选高亮的那个。它已经不在列表里了（列表变了）就不选，换成高亮现在的第一个，再按一次。
    fn pick_selected(&mut self, cx: &mut Context<Self>) {
        let matches = self.matches(cx);
        let target = match &self.selected {
            Some(entry) => Some(entry.clone()),
            None => matches.first().map(|(entry, ..)| entry.clone()),
        };
        match target.filter(|target| matches.iter().any(|(entry, ..)| entry == target)) {
            Some(entry) => cx.emit(Picked(entry)),
            None => {
                self.selected = None;
                cx.notify();
            }
        }
    }

    /// 上下键：在匹配结果里移动，到头绕回去。
    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let matches = self.matches(cx);
        let count = matches.len();
        if count == 0 {
            return;
        }
        let at = self
            .selected
            .as_ref()
            .and_then(|selected| matches.iter().position(|(entry, ..)| entry == selected))
            .unwrap_or(0);
        let next = match event.keystroke.key.as_str() {
            "down" => (at + 1) % count,
            "up" => (at + count - 1) % count,
            _ => return,
        };
        self.selected = Some(matches[next].0.clone());
        cx.stop_propagation();
        cx.notify();
    }
}

impl QuickOpen {
    /// 搜索框下面一行：按工作区筛（全部、这台主机上的各个工作区、未加入工作区的），后面写个数。
    /// 这台主机上一个工作区都没有就不画。
    fn render_filter(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let app = self.app.read(cx);
        let workspaces = app.workspaces_on(&self.host).unwrap_or_default();
        if workspaces.is_empty() {
            return None;
        }
        // 选来放进工作区的：已经在里面的不算，它自己那一项不列
        let taken = (self.adding.as_ref()).map_or_else(Vec::new, |key| app.members(key));
        let all: Vec<RepoEntry> = (self.candidates(app).into_iter())
            .filter(|entry| !taken.iter().any(|member| member.same_repo(entry)))
            .collect();
        let count = |filter: &str| {
            all.iter()
                .filter(|entry| self.in_filter(app, entry, filter))
                .count()
        };
        let mut chips: Vec<(String, SharedString, usize)> =
            vec![(String::new(), tr("全部").into(), all.len())];
        for (key, name, _) in &workspaces {
            if self.adding.as_ref() == Some(key) {
                continue;
            }
            chips.push((key.id.clone(), name.clone().into(), count(&key.id)));
        }
        let unbound = count("-");
        if unbound > 0 {
            chips.push(("-".into(), tr("未加入").into(), unbound));
        }
        let on = self.filter(app);
        let chips = chips.into_iter().enumerate().map(|(ix, (id, name, n))| {
            ui::pick_chip(("pick-workspace", ix), name, Some(n), id == on, cx)
                .on_click(cx.listener(move |this, _, _, cx| this.set_filter(id.clone(), cx)))
        });
        let chips: Vec<_> = chips.collect();
        Some(
            h_flex()
                .flex_wrap()
                .mt(px(10.))
                .mx(px(-4.))
                .gap(px(3.))
                .children(chips)
                .into_any_element(),
        )
    }
}

impl Render for QuickOpen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list_height = (window.viewport_size().height - px(240.)).clamp(px(120.), px(360.));
        let look = fr_ui::lay::Look::of(cx);
        let muted = look.muted;
        let matches = self.matches(cx);
        // 高亮的那个不在列表里了（还没选过、列表变了）：高亮第一个，记下它
        let selected = match self
            .selected
            .as_ref()
            .and_then(|selected| matches.iter().position(|(entry, ..)| entry == selected))
        {
            Some(at) => at,
            None => {
                self.selected = matches.first().map(|(entry, ..)| entry.clone());
                0
            }
        };
        let rows: Vec<AnyElement> = matches
            .into_iter()
            .enumerate()
            .map(|(ix, (entry, title, mark))| {
                let path = entry.path.clone();
                let glyph = match entry.path.is_empty() {
                    true => IconName::MessageSquare,
                    false => IconName::FolderGit2,
                };
                h_flex()
                    .id(ix)
                    .w_full()
                    .min_h(px(46.))
                    .px(px(12.))
                    .gap(px(11.))
                    .rounded(px(10.))
                    .cursor_pointer()
                    // 高亮的是回车会打开的
                    .when(ix == selected, |row| row.bg(look.selected))
                    .when(ix != selected, |row| row.hover(|s| s.bg(look.hover)))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(Picked(entry.clone()))))
                    .child(Icon::new(glyph).size(px(16.)).flex_none().text_color(muted))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                ui::clipped(("quick-title", ix), title)
                                    .text_size(ui::text_px(13.5)),
                            )
                            // 「不选仓库」那一行没有路径
                            .when(!path.is_empty(), |cell| {
                                cell.child(
                                    ui::clipped(("quick-path", ix), path)
                                        .text_size(ui::text_px(12.))
                                        .text_color(muted),
                                )
                            }),
                    )
                    .when_some(mark, |row, mark| {
                        row.child(
                            div()
                                .flex_none()
                                .text_size(ui::text_px(12.5))
                                .text_color(muted)
                                .child(mark),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        let empty = rows.is_empty();
        let filter = self.render_filter(cx);
        v_flex()
            .capture_key_down(cx.listener(Self::on_key))
            .child(ui::search_field(&self.input, cx))
            .children(filter)
            .child(
                div()
                    .id("quick-open-list")
                    .mt(px(8.))
                    .mx(px(-10.))
                    .max_h(list_height)
                    .overflow_y_scroll()
                    .child(v_flex().children(rows))
                    .when(empty, |list| {
                        list.child(
                            div()
                                .px(px(12.))
                                .py(px(10.))
                                .text_size(ui::text_px(13.))
                                .text_color(muted)
                                .child(tr("没有匹配的仓库")),
                        )
                    }),
            )
            // 不是仓库的目录也能开会话
            .when(self.adding.is_none(), |picker| {
                picker.child(
                    h_flex().pt(px(8.)).child(
                        Button::new("pick-other-dir")
                            .ghost()
                            .small()
                            .icon(ui::icon(IconName::FolderOpen))
                            .label(tr("其他目录…"))
                            .tooltip(tr("在非仓库目录中新建会话"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(PickDir))),
                    ),
                )
            })
    }
}

#[cfg(test)]
mod close_tests {
    use super::Losses;

    #[test]
    fn 只有进行中的操作也算会丢东西() {
        let losses = Losses {
            terminals: 0,
            unsaved: 0,
            busy: 2,
            mapped: 0,
        };
        assert!(!losses.none());
        let text = losses.describe(false);
        assert!(!text.is_empty());
        assert!(text.contains('2'));
        // 没有映射文件时不带映射那一句
        assert_eq!(text.lines().count(), 1);
    }

    #[test]
    fn 什么都不丢时为空() {
        let losses = Losses {
            terminals: 0,
            unsaved: 0,
            busy: 0,
            mapped: 0,
        };
        assert!(losses.none());
    }
}
