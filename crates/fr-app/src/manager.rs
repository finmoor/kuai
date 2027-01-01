//! 「管理此主机」：左边是这台主机和它的各项（概览、仓库、预设、AI 程序、MCP、插件、通知、托管平台、连接、
//! 常驻进程、网页、目录映射），经它连的别的主机列在后面；右边是选中的那一项，页头不动，下面自己滚。
//!
//! 概览、AI 程序、MCP、插件、通知、托管平台、网页各是一个视图，页头也由它们画；别的在这里拼。
//! 仓库按工作区筛，一行一个（见 `repo_rows`）；开着某个仓库的工作树设置时盖住列表。

use std::cell::Cell;
use std::rc::Rc;

use fr_core::i18n::{tr, trc};
use fr_core::protocol::CAP_WORKTREE;
use fr_core::tf;
use fr_front::servers::{self, ServerGroup};
use fr_git::clone::{CloneEvent, CloneView};
use fr_git::repo_rows::{Block, Columns, Handlers, MenuFor, render_block};
use fr_git::repo_scan::RepoScan;
use fr_ssh::host_conn::{HostConn, HostConnEvent};
use fr_term::term_board::TermBoard;
use fr_ui::app_state::{AppState, ConnStatus};
use fr_ui::browser::{BrowserEvent, RemoteBrowser};
use fr_ui::lay::{self, Look};
use fr_ui::machines::{LOCAL, WorkspaceKey};
use fr_ui::settings::RepoEntry;
use fr_ui::ui::Faces as _;
use fr_ui::{prefs, side_row, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::new_project::{NewProjectEvent, NewProjectView};

pub enum ManagerEvent {
    /// 在标签页中打开（只开标签页，不放进哪个工作区）
    Open(RepoEntry),
    /// 给这个仓库改名（对话框由主窗口开）
    Rename(RepoEntry),
    /// 新加了一台主机：窗口换到它
    HostAdded(String),
    /// 把自动列出的另存了一台：换到它，留在同一栏
    HostKept(String),
    /// 添加主机页关了（不加了，或者加好了在别的窗口看）：回到来的那一页
    AddClosed,
    /// 打开添加主机页
    AddHost,
    /// 到会话页看这个仓库的终端（点了仓库那一行的终端个数）
    Terminals(RepoEntry),
    /// 在这个仓库里新开一个终端，运行选的这个（None 是只开 shell），到会话页显示
    RunInTerminal(RepoEntry, Option<fr_ui::presets::Start>),
    /// 去这台主机（名单里的编号，空的是窗口这台）的「连接」
    HostConn(String),
    /// 去这个会话（「概览」里点的）
    Session(fr_term::term_board::TermId),
    /// 在这台主机的临时目录里新开一个终端运行它（「AI 程序」的安装、更新、登录），到会话页显示
    RunCommand(fr_ui::presets::Start),
}

pub struct ManagerView {
    app: Entity<AppState>,
    /// 子仓库、分支、改动数（和工作区页共用一份）
    scan: Entity<RepoScan>,
    board: Entity<TermBoard>,
    /// 窗口看的那台主机：这一页管的就是它
    host: String,
    /// 左边选的是哪一项
    section: Section,
    /// 设置里开着的是共用的哪一页
    shared: Option<Section>,
    /// 仓库列表按工作区筛：空的是全部，`-` 是未加入工作区的，别的是工作区的 id
    filter: String,
    /// 左边选了经这台主机连的另一台（「经此主机连接」下面的）：右边看它
    selected: Option<String>,
    /// 这一页显示着
    visible: bool,
    /// 自己（菜单里的事要回到这里做）
    me: WeakEntity<Self>,
    /// 添加主机页开着（见 `host_add`）：盖住这一页，加完、取消了才回来
    adding: Option<Entity<fr_ssh::host_add::HostAdd>>,
    /// 「连接」里的表单：哪台主机的、表单（见 [`Self::conn_form`]）
    conn_form: Option<(Entity<HostConn>, Subscription)>,
    /// 「常驻进程」里代理那一行（见 [`Self::proxy_field`]）
    proxy_field: Option<Entity<fr_ui::proxy::ProxyField>>,
    /// 「预设」下面的「kuai 技能」（见 [`Self::skill_card`]）
    skill_card: Option<Entity<crate::skill::SkillCard>>,
    /// 主机主目录下找到的仓库（连上、列表还空着时找一次，见 [`Self::discover`]）
    discovered: std::collections::HashMap<String, Discovered>,
    /// 一个仓库的工作树页（仓库那一行的「工作树」）：开着时盖住仓库列表
    worktrees: Option<(Entity<crate::worktree_page::WorktreePage>, Subscription)>,
    /// 「概览」那一页（哪台主机的）
    overview: Option<Entity<crate::overview_page::OverviewPage>>,
    /// 「AI 程序」那一页（哪台主机的）
    programs: Option<(Entity<crate::programs_page::ProgramsPage>, Subscription)>,
    /// 「MCP」那一页（哪台主机的）：左栏的数、点也读它
    mcp: Option<Entity<crate::mcp_page::McpPage>>,
    /// 技能那一页（见 [`Self::skills_page`]）
    skills: Option<Entity<crate::skill_page::SkillsPage>>,
    /// 记忆那一页（见 [`Self::memory_page`]）
    memory: Option<Entity<crate::memory_page::MemoryPage>>,
    /// 记忆、技能、MCP 页看哪台的：几页共用
    host_pick: Entity<crate::by_host::HostPick>,
    /// 「插件」那一页（哪台主机的）：「AI 程序」的提供方、左栏的数也读它
    plugins: Option<Entity<crate::plugins_page::PluginsPage>>,
    /// 「来源」那一页（哪台主机的）
    sources: Option<(Entity<crate::source_page::SourcePage>, Subscription)>,
    /// 右边那一块滚到哪了；插件库看完介绍回来停在原处
    scroll: ScrollHandle,
    /// 「通知」页
    notify: Option<Entity<crate::notify_page::NotifyPage>>,
    /// 「托管平台」那一页（哪台主机的）
    forges: Option<Entity<crate::forges_page::ForgesPage>>,
    /// 「主机」那一页（读的是哪台主机上的）
    hosts: Option<(Entity<crate::hosts_page::HostsPage>, Subscription)>,
    /// 本机的「连接」页
    own: Option<Entity<crate::own_conn::OwnConn>>,
    /// 「连接」里的「主机编号」（哪台主机的）
    code: Option<Entity<crate::host_code::HostCode>>,
    /// 「网页」那一页（哪台主机的）
    web: Option<Entity<crate::web_page::WebPage>>,
    _subscriptions: Vec<Subscription>,
}

/// 添加仓库的三种办法（仓库标签行末尾的「+」）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AddRepo {
    /// 主机上已有的仓库
    Open,
    Clone,
    /// 新建文件夹并初始化
    New,
}

/// 左边的几项（原型 `docs/design/host-pages/design-demos/host-pages-v2.html` 的「管理此主机」）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    /// 占用（见 `overview_page.rs`）；主机没有的（没连着、版本旧）看到的是「仓库」
    Overview,
    Repos,
    /// 新建终端的预设（存在这台主机上，见 `presets.rs`）
    Presets,
    /// 主机上的 AI 程序（见 `programs_page.rs`）
    Programs,
    /// 由 Kuai 启动的会话用的 MCP 服务（见 `mcp_page.rs`）
    Mcp,
    /// 放进各程序目录的技能（见 `skill_page.rs`）
    Skills,
    /// 各项目的记忆（见 `memory_page.rs`）
    Memory,
    /// 主机上的插件（见 `plugins_page.rs`）
    Plugins,
    /// 插件、技能、MCP 服务从哪来（见 `source_page.rs`）
    Sources,
    /// 通知渠道（见 `notify_page.rs`）
    Notify,
    /// 各主机名是哪种托管平台（见 `forges_page.rs`）
    Forges,
    /// 共用这份设置的各台主机（见 `hosts_page.rs`）
    Hosts,
    /// 常驻进程内置的网页访问（见 `web_page.rs`）
    Web,
    Conn,
    Daemon,
    Maps,
}

impl Section {
    /// 各台主机共用的，在设置里，照 [`SHARED`] 的先后；别的是这台主机自己的，在「管理此主机」里。
    pub fn shared(self) -> bool {
        self == Section::Notify || SHARED.contains(&self)
    }
}

/// 设置里由这边画的几页
const SHARED: [Section; 8] = [
    Section::Presets,
    Section::Mcp,
    Section::Skills,
    Section::Memory,
    Section::Plugins,
    Section::Sources,
    Section::Forges,
    Section::Hosts,
];

/// 设置左栏里的一页：名称后面写几个，要人处理的画点或写出来。
#[derive(Clone)]
pub struct SharedRow {
    pub section: Section,
    pub icon: IconName,
    pub label: &'static str,
    pub count: Option<usize>,
    /// 悬停点看的话；没有要处理的是空的
    pub need: String,
    /// 写在后面的话（「2 个未确认」），橙的
    pub warn: String,
}

/// 这台电脑的名称（本机那一页上写的）：Windows 取 `COMPUTERNAME`，别的系统读内核记的主机名。
fn computer_name() -> Option<String> {
    let name = match cfg!(windows) {
        true => std::env::var("COMPUTERNAME").ok(),
        false => std::fs::read_to_string("/proc/sys/kernel/hostname")
            .ok()
            .or_else(|| std::env::var("HOSTNAME").ok()),
    };
    name.map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
}

/// 未加入工作区的仓库在筛选里记成这个。
const UNBOUND: &str = "-";

/// 一个仓库的终端：几个还在的，和最要紧的那个的状态（要人处理、有新回复的比运行中要紧，运行中比静默、
/// 空闲要紧）。
pub(crate) fn terminal_summary(
    board: &TermBoard,
    entry: &RepoEntry,
) -> Option<(usize, fr_term::term_board::TermState, bool)> {
    use fr_term::term_board::TermState;
    let rows = board.terms_of(entry)?;
    let alive: Vec<_> = rows.iter().filter(|row| row.alive).collect();
    let rank = |state: TermState| match state {
        TermState::Waiting => 0,
        TermState::Running => 1,
        TermState::Quiet => 2,
        TermState::Idle => 3,
        TermState::Unknown => 4,
    };
    let state = |row: &&fr_term::term_board::Row| match row.wants_look() {
        true => TermState::Waiting,
        false => row.state,
    };
    let worst = alive.iter().map(state).min_by_key(|s| rank(*s))?;
    let needs = alive.iter().any(|row| row.needs());
    Some((alive.len(), worst, needs))
}

/// 工作区 `key` 里有没有这个仓库。
fn holds(app: &AppState, key: &fr_ui::machines::WorkspaceKey, entry: &RepoEntry) -> bool {
    app.members(key).iter().any(|member| member == entry)
}

/// 一台主机主目录下找到的仓库。
struct Discovered {
    /// 完整路径，按名字排；还在找是 None
    repos: Option<Vec<String>>,
    /// 太多了，没找全
    truncated: bool,
    /// 找的时候出错了（只记日志，界面上不提）
    failed: bool,
}

impl EventEmitter<ManagerEvent> for ManagerView {}

impl ManagerView {
    pub fn new(
        app: Entity<AppState>,
        scan: Entity<RepoScan>,
        board: Entity<TermBoard>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            // 服务器连上了、仓库列表变了：重画，显示着的话把要看的仓库再交给 `scan`
            cx.observe(&app, |this, _, cx| {
                if this.visible {
                    this.want_scan(cx);
                }
                cx.notify();
            }),
            cx.observe(&scan, |_, _, cx| cx.notify()),
            cx.observe(&board, |_, _, cx| cx.notify()),
        ];
        Self {
            app,
            scan,
            board,
            host: LOCAL.to_string(),
            section: Section::Overview,
            shared: None,
            filter: String::new(),
            selected: None,
            visible: false,
            me: cx.weak_entity(),
            adding: None,
            conn_form: None,
            proxy_field: None,
            skill_card: None,
            discovered: std::collections::HashMap::new(),
            worktrees: None,
            overview: None,
            programs: None,
            mcp: None,
            skills: None,
            memory: None,
            host_pick: cx.new(|_| Default::default()),
            plugins: None,
            sources: None,
            scroll: ScrollHandle::new(),
            notify: None,
            forges: None,
            hosts: None,
            own: None,
            code: None,
            web: None,
            _subscriptions: subscriptions,
        }
    }

    /// 在主机主目录下找仓库（列表还空着时找一次，结果留着）。找法同子仓库总览（`repo.subrepos`）：
    /// 以 `.` 开头的目录和 node_modules 不进去，层数、目录数有上限。
    fn discover(&mut self, key: &str, cx: &mut Context<Self>) {
        if key == LOCAL || self.discovered.contains_key(key) {
            return;
        }
        let ConnStatus::Ready(conn) = self.app.read(cx).status(key) else {
            return;
        };
        let home = conn.hello.home.clone();
        self.discovered.insert(
            key.to_string(),
            Discovered {
                repos: None,
                truncated: false,
                failed: false,
            },
        );
        let key = key.to_string();
        let channel = fr_channel::Channel::Remote(conn);
        cx.spawn(async move |this, cx| {
            let found = channel.fs_repos(&home).await;
            this.update(cx, |this, cx| {
                let entry = match found {
                    Ok(found) => Discovered {
                        repos: Some(
                            found
                                .repos
                                .iter()
                                .map(|rel| fr_git::clone::join(&home, rel, false))
                                .collect(),
                        ),
                        truncated: found.truncated,
                        failed: false,
                    },
                    Err(err) => {
                        log::warn!(
                            "Repository search in the home directory on {key} failed: {err:#}"
                        );
                        Discovered {
                            repos: Some(Vec::new()),
                            truncated: false,
                            failed: true,
                        }
                    }
                };
                this.discovered.insert(key, entry);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 新建项目：在本机（`server` 为空）或某台主机上新建文件夹、初始化成仓库，建好了打开。
    fn new_project_dialog(
        &mut self,
        server: Option<String>,
        into: Option<WorkspaceKey>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = match server.as_deref() {
            Some(id) => tf!(
                "在 {name} 上新建项目",
                name = self.app.read(cx).machine_name(id)
            ),
            None => tr("在本机新建项目").into(),
        };
        let app = self.app.clone();
        let view = cx.new(|cx| NewProjectView::new(app, server, window, cx));
        cx.subscribe_in(
            &view,
            window,
            move |this, _, event, window, cx| match event {
                NewProjectEvent::Done(entry) => {
                    window.close_dialog(cx);
                    this.add_and_open(vec![entry.clone()], into.as_ref(), cx);
                }
            },
        )
        .detach();
        let first_build = Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first_build.replace(false) {
                view.update(cx, |view, cx| view.focus(window, cx));
            }
            let on_enter = view.clone();
            dialog
                .title(title.clone())
                .w(px(560.))
                .on_ok(move |_, window, cx| {
                    on_enter.update(cx, |view, cx| view.create(window, cx));
                    false
                })
                .child(view.clone())
        });
    }

    fn open(&mut self, entry: RepoEntry, cx: &mut Context<Self>) {
        cx.emit(ManagerEvent::Open(entry));
    }

    /// 新加的仓库：进它所在那台电脑的列表（`into` 是仓库标签行上看着的工作区，也放进去），各开一个
    /// 标签页，按给的先后，最后一个是选中的。
    fn add_and_open(
        &mut self,
        entries: Vec<RepoEntry>,
        into: Option<&WorkspaceKey>,
        cx: &mut Context<Self>,
    ) {
        for entry in entries {
            self.app.update(cx, |app, cx| {
                app.add_repo(entry.clone(), cx);
                if let Some(key) = into {
                    app.add_to_workspace(key, &entry, cx);
                }
            });
            self.open(entry, cx);
        }
    }

    /// 「添加主机…」、欢迎页的「连接远程主机」：这一页换成添加主机页（见 `host_add`）。
    pub fn add_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use fr_ssh::host_add::{HostAdd, HostAddEvent};
        if let Some(page) = self.adding.clone() {
            page.update(cx, |page, cx| page.focus_address(window, cx));
            return;
        }
        let app = self.app.clone();
        let page = cx.new(|cx| HostAdd::new(app, window, cx));
        cx.subscribe(&page, |this, _, event: &HostAddEvent, cx| {
            this.adding = None;
            match event {
                // 在这个窗口看：窗口换到它，这一页就是它的「仓库」（主目录下找到的仓库在这里）
                HostAddEvent::Open { id, fresh: false } => {
                    cx.emit(ManagerEvent::HostAdded(id.clone()))
                }
                HostAddEvent::Open { id, fresh: true } => {
                    crate::windows::open(id.clone(), None, None, cx);
                    cx.emit(ManagerEvent::AddClosed);
                }
                HostAddEvent::Close => cx.emit(ManagerEvent::AddClosed),
            }
            cx.notify();
        })
        .detach();
        page.update(cx, |page, cx| page.focus_address(window, cx));
        self.adding = Some(page);
        cx.notify();
    }

    /// 添加主机页开着。
    pub fn adding(&self) -> bool {
        self.adding.is_some()
    }

    /// 关掉添加主机页（标签上的 ×、Ctrl+W）：没连上的那台不留，关完发 [`ManagerEvent::AddClosed`]。
    pub fn close_adding(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = self.adding.clone() {
            page.update(cx, |page, cx| page.close(cx));
        }
    }

    /// 不看添加主机页了（要看这台主机自己的那几项）。填了一半的、没连上的不留（见 `HostForm` 的释放）；连上的留着。
    pub fn stop_adding(&mut self, cx: &mut Context<Self>) {
        if self.adding.take().is_some() {
            cx.notify();
        }
    }

    /// 欢迎页「在本机开始」的「打开仓库…」：选本机的目录（同「添加本机仓库…」）。
    pub fn open_local(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add_local(None, window, cx);
    }

    /// 欢迎页「在本机开始」的「新建项目…」：在本机新建文件夹、初始化成仓库（同本机那一页的「新建项目…」）。
    pub fn new_local_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_project_dialog(None, None, window, cx);
    }

    /// 欢迎页「在本机开始」的「克隆…」：克隆到本机（同本机那一页的「克隆…」）。
    pub fn clone_local(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clone_dialog(None, None, window, cx);
    }

    /// 选本机的目录，可以一次选几个；在仓库中就找到仓库根目录加进列表。
    /// 只选了一个、又不是仓库时问是否初始化；选了几个时不是仓库的不逐个问（见 `open_dir::open_dirs`）。
    fn add_local(
        &mut self,
        into: Option<WorkspaceKey>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            // 系统选文件夹对话框的确定按钮：和入口的「打开仓库…」「打开本机仓库」说法一致
            prompt: Some(tr("打开").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let dirs: Vec<String> = paths
                .into_iter()
                .map(|dir| dir.to_string_lossy().into_owned())
                .collect();
            if dirs.is_empty() {
                return;
            }
            this.update_in(cx, move |this, window, cx| {
                let app = this.app.clone();
                fr_ui::open_dir::open_dirs(
                    &app,
                    None,
                    dirs,
                    window,
                    cx,
                    move |this: &mut Self, entries, _, cx| {
                        this.add_and_open(entries, into.as_ref(), cx)
                    },
                );
            })
            .ok();
        })
        .detach();
    }

    /// 克隆仓库到本机（`server` 为空）或者某台服务器上，克隆完打开。
    fn clone_dialog(
        &mut self,
        server: Option<String>,
        into: Option<WorkspaceKey>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = match server.as_deref() {
            Some(id) => tf!("克隆到 {name}", name = self.app.read(cx).machine_name(id)),
            None => tr("克隆到本机").into(),
        };
        let app = self.app.clone();
        let view = cx.new(|cx| CloneView::new(app, server, window, cx));
        cx.subscribe_in(
            &view,
            window,
            move |this, _, event, window, cx| match event {
                CloneEvent::Done(entry) => {
                    window.close_dialog(cx);
                    this.add_and_open(vec![entry.clone()], into.as_ref(), cx);
                }
            },
        )
        .detach();
        let first_build = Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first_build.replace(false) {
                view.update(cx, |view, cx| view.focus(window, cx));
            }
            let on_enter = view.clone();
            // 克隆期间不能用 Esc、点外面、点右上角关掉：那样等于不问就中止，还留下半截目录
            let busy = view.read(cx).busy();
            dialog
                .title(title.clone())
                .w(px(620.))
                .keyboard(!busy)
                .overlay_closable(!busy)
                .close_button(!busy)
                // 回车开始克隆，不关对话框
                .on_ok(move |_, window, cx| {
                    on_enter.update(cx, |view, cx| view.start(window, cx));
                    false
                })
                .child(view.clone())
        });
    }

    /// 在服务器上挑一个仓库打开。
    fn open_remote_dialog(
        &mut self,
        server: String,
        into: Option<WorkspaceKey>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = tf!(
            "打开 {name} 上的仓库",
            name = self.app.read(cx).machine_name(&server)
        );
        let app = self.app.clone();
        let browser = cx.new(|cx| RemoteBrowser::new(app, server, window, cx));
        cx.subscribe_in(
            &browser,
            window,
            move |this, _, event, window, cx| match event {
                BrowserEvent::Open(entries) => {
                    window.close_dialog(cx);
                    this.add_and_open(entries.clone(), into.as_ref(), cx);
                }
                BrowserEvent::Dir(_) => {}
            },
        )
        .detach();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .w(px(680.))
                // 回车是「前往」输入的路径，不是关掉对话框
                .on_ok(|_, _, _| false)
                .child(browser.clone())
        });
    }
}

/// 主机页标题下面的提示框：连不上的原因（红色，带「诊断…」），或者连上了但打不开仓库的原因
/// （黄色：主机上没有 git、git 太旧，带可以复制的安装命令）。
#[derive(Clone)]
struct Notice {
    text: SharedString,
    warning: bool,
    /// 「复制命令」复制的命令
    command: Option<&'static str>,
    /// 给「诊断…」：逐步检查哪一步连不上
    diagnose: bool,
}

/// 连上的主机上的 git 能不能用：没有、太旧时返回给提示框的说明和这台主机的系统用的安装命令（见
/// `diagnose::git_command`）。
fn git_notice(raw: &str, windows: bool) -> Option<Notice> {
    let (major, minor, _) = fr_core::git::MIN_VERSION;
    let minimum = format!("{major}.{minor}");
    match fr_core::git::parse_version(raw) {
        Some(version) => fr_core::git::too_old(Some(version)).map(|old| {
            let (how, command) = fr_ui::diagnose::git_command(windows, true);
            Notice {
                text: tf!(
                    "主机 Git {old}（最低 {minimum}），无法打开仓库。请升级 Git 后重新连接。{how}",
                    old,
                    minimum,
                    how
                )
                .into(),
                warning: true,
                command: Some(command),
                diagnose: false,
            }
        }),
        None => {
            let (how, command) = fr_ui::diagnose::git_command(windows, false);
            Some(Notice {
                text: tf!(
                    "主机上未找到 Git，无法打开仓库。请安装 Git 后重新连接。{how}",
                    how
                )
                .into(),
                warning: true,
                command: Some(command),
                diagnose: false,
            })
        }
    }
}

/// 连接用了多久：不到 1 秒写毫秒，否则写到 0.1 秒。原来只写「16123 ms」，看着像网络延迟。
fn connect_time(elapsed: std::time::Duration) -> String {
    let ms = elapsed.as_millis();
    match ms {
        0..=999 => tf!("连接用时 {ms} 毫秒", ms),
        _ => tf!(
            "连接用时 {s} 秒",
            s = format!("{:.1}", elapsed.as_secs_f64())
        ),
    }
}

impl ManagerView {
    /// 这一页管的主机：窗口看的那台（已经移除了就是本机）。
    pub fn host_key(&self, cx: &App) -> String {
        match self.app.read(cx).server_gone(&self.host) {
            true => LOCAL.to_string(),
            false => self.host.clone(),
        }
    }

    /// 经这台主机连的别的主机（它上面配置的服务器）：左边列在「经此主机连接」下面。认出来是本机、
    /// 是它自己或者本机直接配置了的那台的不重复列（见 `machines::Identities`）。
    fn relay_keys(&self, cx: &App) -> Vec<String> {
        let host = self.host_key(cx);
        self.app
            .read(cx)
            .machine_keys()
            .into_iter()
            .filter(|key| fr_ui::machines::split_relay(key).is_some_and(|(via, _)| via == host))
            .collect()
    }

    /// [`Self::relay_keys`] 分成段：自己加的在前，插件自动列出的一个来源一段（各台的编号换成设备键）。
    fn relay_groups(&self, cx: &App) -> Vec<ServerGroup> {
        let (host, keys) = (self.host_key(cx), self.relay_keys(cx));
        if keys.is_empty() {
            return Vec::new();
        }
        let app = self.app.read(cx);
        let machine = app.ssh_machine(&host).unwrap_or_default();
        let mut groups = servers::menu(app.ssh_store(&host), &machine);
        for group in &mut groups {
            for server in &mut group.servers {
                server.id = format!("{host}>{}", server.id);
            }
            group.servers.retain(|server| keys.contains(&server.id));
        }
        groups.retain(|group| !group.servers.is_empty());
        groups
    }

    /// 右边看的是哪台：这台主机，或者左边选的经它连的那台（那台不在了就回到这台）。
    fn selected(&self, cx: &App) -> String {
        match &self.selected {
            Some(id) if self.relay_keys(cx).contains(id) => id.clone(),
            _ => self.host_key(cx),
        }
    }

    /// 往这台主机加一个仓库（Git、文件上面那一行末尾的「+」）：对话框和这一页上的按钮是同一个。
    /// 仓库标签行的「+」：加的仓库也放进 `into`（标签行上看着的工作区）。
    pub fn add_repo(
        &mut self,
        what: AddRepo,
        into: Option<WorkspaceKey>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = self.host_key(cx);
        self.add_repo_on(&key, what, into, window, cx)
    }

    /// 同上，指明是哪台主机。
    fn add_repo_on(
        &mut self,
        key: &str,
        what: AddRepo,
        into: Option<WorkspaceKey>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let server = (key != LOCAL).then(|| key.to_string());
        match (what, server) {
            (AddRepo::Open, None) => self.add_local(into, window, cx),
            (AddRepo::Open, Some(server)) => self.open_remote_dialog(server, into, window, cx),
            (AddRepo::Clone, server) => self.clone_dialog(server, into, window, cx),
            (AddRepo::New, server) => self.new_project_dialog(server, into, window, cx),
        }
    }

    /// 现在看的是哪一栏。
    pub fn section(&self) -> Section {
        self.section
    }

    /// 开着这一页时窗口换了主机：停在原来那一栏。那台没有这一栏的（本机没有「连接」，经别的主机
    /// 连的没有「目录映射」）留在「概览」。
    pub fn keep_section(&mut self, section: Section, cx: &mut Context<Self>) {
        let has = match section {
            Section::Conn => self.host != LOCAL,
            Section::Maps => self.app.read(cx).server(&self.host).is_some(),
            _ => true,
        };
        if has && self.section != section {
            self.section = section;
            self.worktrees = None;
            cx.notify();
        }
    }

    /// 有没有「概览」：主机认得 `system` 才有；看过的断开以后还在，上面写着没连接。
    fn has_overview(&self, host: &str, cx: &App) -> bool {
        match self.app.read(cx).live_conn(host) {
            Some(conn) => conn.can(fr_core::protocol::CAP_SYSTEM),
            None => (self.overview.as_ref()).is_some_and(|page| page.read(cx).key() == host),
        }
    }

    /// 右边显示的是哪一项。
    fn shown_section(&self, host: &str, cx: &App) -> Section {
        match self.section {
            Section::Overview if !self.has_overview(host, cx) => Section::Repos,
            section => section,
        }
    }

    /// 「概览」那一页：换了主机重新建。
    fn overview_page(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<crate::overview_page::OverviewPage> {
        use crate::overview_page::{OverviewEvent, OverviewPage};
        if let Some(page) = self.overview.as_ref().filter(|p| p.read(cx).key() == key) {
            return page.clone();
        }
        let (app, board) = (self.app.clone(), self.board.clone());
        let page = cx.new(|cx| OverviewPage::new(app, board, key, window, cx));
        cx.subscribe(&page, |_, _, event, cx| match event {
            OverviewEvent::Session(id) => cx.emit(ManagerEvent::Session(id.clone())),
        })
        .detach();
        self.overview = Some(page.clone());
        page
    }

    /// 「MCP」那一页：主机认得 `mcp` 才有，换了主机重新建。
    fn mcp_page(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
    ) -> Option<Entity<crate::mcp_page::McpPage>> {
        use crate::mcp_page::McpPage;
        let can = (self.app.read(cx).live_conn(key))
            .is_some_and(|conn| conn.can(fr_core::protocol::CAP_MCP));
        let kept = self.mcp.as_ref().filter(|page| page.read(cx).key() == key);
        // 断开以后页面留着（上面写着没连接），左栏那一项不显示
        if !can || kept.is_some() {
            return kept.cloned();
        }
        let app = self.app.clone();
        let pick = self.host_pick.clone();
        let page = cx.new(|cx| McpPage::new(app, key, pick, cx));
        // 左栏的数、点跟着它变
        cx.observe(&page, |_, _, cx| cx.notify()).detach();
        self.mcp = Some(page.clone());
        Some(page)
    }

    /// 「技能」那一页：主机认得 `skill_lib` 才有，换了主机重新建。
    fn skills_page(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
    ) -> Option<Entity<crate::skill_page::SkillsPage>> {
        use crate::skill_page::SkillsPage;
        let can = (self.app.read(cx).live_conn(key))
            .is_some_and(|conn| conn.can(fr_core::protocol::CAP_SKILL_LIB));
        let kept = (self.skills.as_ref()).filter(|page| page.read(cx).key() == key);
        // 断开以后页面留着（上面写着没连接），左栏那一项不显示
        if !can || kept.is_some() {
            return kept.cloned();
        }
        let app = self.app.clone();
        let pick = self.host_pick.clone();
        let page = cx.new(|cx| SkillsPage::new(app, key, pick, cx));
        // 左栏的数、点跟着它变
        cx.observe(&page, |_, _, cx| cx.notify()).detach();
        self.skills = Some(page.clone());
        Some(page)
    }

    /// 「记忆」那一页：主机认得 `memory` 才有，换了主机重新建。
    fn memory_page(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
    ) -> Option<Entity<crate::memory_page::MemoryPage>> {
        use crate::memory_page::MemoryPage;
        let can = (self.app.read(cx).live_conn(key))
            .is_some_and(|conn| conn.can(fr_core::protocol::CAP_MEMORY));
        let kept = (self.memory.as_ref()).filter(|page| page.read(cx).key() == key);
        // 断开以后页面留着（上面写着没连接），左栏那一项不显示
        if !can || kept.is_some() {
            return kept.cloned();
        }
        let app = self.app.clone();
        let pick = self.host_pick.clone();
        let page = cx.new(|cx| MemoryPage::new(app, key, pick, cx));
        // 左栏的数、点跟着它变
        cx.observe(&page, |_, _, cx| cx.notify()).detach();
        self.memory = Some(page.clone());
        Some(page)
    }

    /// 打开主机 `host` 上的项目 `key`。
    pub(crate) fn show_memory(&mut self, host: &str, key: &str, cx: &mut Context<Self>) {
        let own = self.host_key(cx);
        if let Some(page) = self.memory_page(&own, cx) {
            page.update(cx, |page, cx| page.show_on(host, key, cx));
        }
    }

    /// 「插件」那一页：主机认得 `plugins` 才有，换了主机重新建。
    fn plugins_page(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
    ) -> Option<Entity<crate::plugins_page::PluginsPage>> {
        use crate::plugins_page::PluginsPage;
        let can = (self.app.read(cx).live_conn(key))
            .is_some_and(|conn| conn.can(fr_core::protocol::CAP_PLUGINS));
        let kept = (self.plugins.as_ref()).filter(|page| page.read(cx).key() == key);
        let kept = kept.cloned();
        // 断开以后页面留着（上面写着没连接），左栏那一项不显示
        if !can || kept.is_some() {
            return kept;
        }
        let app = self.app.clone();
        let scroll = self.scroll.clone();
        let page = cx.new(|cx| PluginsPage::new(app, key, scroll, cx));
        // 左栏的数跟着它变
        cx.observe(&page, |_, _, cx| cx.notify()).detach();
        self.plugins = Some(page.clone());
        Some(page)
    }

    /// 打开「插件」那一页里的一处（先到那一页）。
    pub fn show_plugin(
        &mut self,
        key: &str,
        place: fr_ui::hooks::PluginPlace,
        cx: &mut Context<Self>,
    ) {
        if let Some(page) = self.plugins_page(key, cx) {
            page.update(cx, |page, cx| page.show_place(place, cx));
        }
    }

    /// 「来源」那一页：主机认得 `sources` 才有，换了主机重新建。
    fn sources_page(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
    ) -> Option<Entity<crate::source_page::SourcePage>> {
        use crate::source_page::{Moved, SourcePage};
        let conn = self.app.read(cx).live_conn(key);
        let kept = (self.sources.as_ref())
            .filter(|(page, _)| page.read(cx).key() == key)
            .map(|(page, _)| page.clone());
        if !crate::source_page::has(conn.as_deref()) || kept.is_some() {
            return kept;
        }
        let app = self.app.clone();
        let page = cx.new(|cx| SourcePage::new(app, key, cx));
        let watch = cx.subscribe(&page, |this, _, _: &Moved, cx| {
            if let Some(plugins) = &this.plugins {
                plugins.update(cx, |page, cx| page.sources_moved(cx));
            }
        });
        self.sources = Some((page.clone(), watch));
        Some(page)
    }

    /// 「托管平台」那一页：主机认得才有，换了主机重新建。
    fn forges_page(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
    ) -> Option<Entity<crate::forges_page::ForgesPage>> {
        use crate::forges_page::ForgesPage;
        let can = (self.app.read(cx).live_conn(key))
            .is_some_and(|conn| conn.can(fr_core::protocol::CAP_FORGES));
        let kept = self.forges.as_ref().filter(|p| p.read(cx).key() == key);
        // 断开以后页面留着（上面写着没连接），左栏那一项不显示
        if !can || kept.is_some() {
            return kept.cloned();
        }
        let app = self.app.clone();
        let page = cx.new(|cx| ForgesPage::new(app, key, cx));
        // 左栏的数跟着它变
        cx.observe(&page, |_, _, cx| cx.notify()).detach();
        self.forges = Some(page.clone());
        Some(page)
    }

    /// 「主机」那一页：换了主机重新建。
    fn hosts_page(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
    ) -> Entity<crate::hosts_page::HostsPage> {
        use crate::hosts_page::{HostsEvent, HostsPage};
        let kept = self.hosts.as_ref().map(|(page, _)| page);
        if let Some(page) = kept.filter(|page| page.read(cx).key() == key) {
            return page.clone();
        }
        let app = self.app.clone();
        let page = cx.new(|cx| HostsPage::new(app, key, cx));
        let heard = cx.subscribe(&page, |_, _, event: &HostsEvent, cx| match event {
            HostsEvent::Add => cx.emit(ManagerEvent::AddHost),
            HostsEvent::Open(server) => cx.emit(ManagerEvent::HostConn(server.clone())),
        });
        self.hosts = Some((page.clone(), heard));
        page
    }

    /// 「连接」里的「主机编号」：换了主机重新建。
    fn host_code(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
    ) -> Entity<crate::host_code::HostCode> {
        use crate::host_code::HostCode;
        if let Some(code) = (self.code.as_ref()).filter(|code| code.read(cx).key() == key) {
            return code.clone();
        }
        let app = self.app.clone();
        let code = cx.new(|cx| HostCode::new(app, key, cx));
        self.code = Some(code.clone());
        code
    }

    /// 通知渠道：设置的「通知」页下面那一块；主机不认得的没有。
    pub fn notify(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<Entity<crate::notify_page::NotifyPage>> {
        let host = self.host_key(cx);
        let conn = self.app.read(cx).live_conn(&host);
        let can = conn.is_none_or(|conn| conn.can(fr_core::protocol::CAP_NOTIFY));
        can.then(|| self.notify_page(&host, cx))
    }

    /// 「通知」那一页：换了主机重新建。
    fn notify_page(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
    ) -> Entity<crate::notify_page::NotifyPage> {
        use crate::notify_page::NotifyPage;
        if let Some(page) = self.notify.as_ref().filter(|p| p.read(cx).key() == key) {
            return page.clone();
        }
        let app = self.app.clone();
        let page = cx.new(|cx| NotifyPage::new(app, key, cx));
        self.notify = Some(page.clone());
        page
    }

    /// 「AI 程序」那一页：换了主机重新建。
    fn programs_page(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
    ) -> Entity<crate::programs_page::ProgramsPage> {
        use crate::programs_page::{ProgramsEvent, ProgramsPage};
        let plugins = self.plugins_page(key, cx);
        if let Some((page, _)) = self
            .programs
            .as_ref()
            .filter(|(p, _)| p.read(cx).key() == key)
        {
            let page = page.clone();
            page.update(cx, |page, cx| page.follow(plugins, cx));
            return page;
        }
        let app = self.app.clone();
        let page = cx.new(|cx| ProgramsPage::new(app, key, plugins, cx));
        let events = cx.subscribe(&page, |_, _, event: &ProgramsEvent, cx| match event {
            ProgramsEvent::Run(start) => cx.emit(ManagerEvent::RunCommand(start.clone())),
        });
        self.programs = Some((page.clone(), events));
        page
    }

    /// 「AI 程序」页上点开程序 `program`，标出它的 `group` 那一组（对话页的「更换提供方」）。
    pub fn point_provider(&mut self, program: &str, group: &str, cx: &mut Context<Self>) {
        let key = self.host_key(cx);
        self.programs_page(&key, cx)
            .update(cx, |page, cx| page.point(program, group, cx));
    }

    /// 「网页」那一页：换了主机重新建。
    fn web_page(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<crate::web_page::WebPage> {
        if let Some(page) = self.web.as_ref().filter(|p| p.read(cx).key() == key) {
            return page.clone();
        }
        let app = self.app.clone();
        let page = cx.new(|cx| crate::web_page::WebPage::new(app, key, window, cx));
        self.web = Some(page.clone());
        page
    }

    /// 打开仓库 `entry` 的工作树页。
    fn open_worktrees(&mut self, entry: RepoEntry, window: &mut Window, cx: &mut Context<Self>) {
        use crate::worktree_page::{WorktreePage, WorktreePageEvent};
        let (app, board) = (self.app.clone(), self.board.clone());
        let page = cx.new(|cx| WorktreePage::new(app, board, entry, window, cx));
        let events = cx.subscribe(&page, |this, _, event: &WorktreePageEvent, cx| {
            match event {
                WorktreePageEvent::Back => this.worktrees = None,
                WorktreePageEvent::Open(entry) => cx.emit(ManagerEvent::Open(entry.clone())),
            }
            cx.notify();
        });
        self.worktrees = Some((page, events));
        cx.notify();
    }

    /// 窗口换了主机：这一页跟着管那台，回到「概览」。
    pub fn set_host(&mut self, host: String, cx: &mut Context<Self>) {
        if self.host != host {
            self.host = host;
            self.adding = None;
            self.conn_form = None;
            self.selected = None;
            self.worktrees = None;
            self.section = Section::Overview;
            self.filter.clear();
            if self.visible {
                self.want_scan(cx);
            }
            cx.notify();
        }
    }

    /// 常驻进程页上代理那一行：那台连着、常驻进程认得代理（握手时报了 `proxy`）才有。换了主机重新建
    /// （输入框里没存的字不带过去）。
    fn proxy_field(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<fr_ui::proxy::ProxyField>> {
        let can = (self.app.read(cx).live_conn(key))
            .is_some_and(|conn| conn.can(fr_core::protocol::CAP_PROXY));
        if !can {
            return None;
        }
        if let Some(field) = self
            .proxy_field
            .as_ref()
            .filter(|f| f.read(cx).key() == key)
        {
            return Some(field.clone());
        }
        let app = self.app.clone();
        let field = cx.new(|cx| fr_ui::proxy::ProxyField::new(app, key, window, cx));
        self.proxy_field = Some(field.clone());
        Some(field)
    }

    /// 预设页下面的「kuai 技能」：旧版的主机才有（握手时报了 `skill`、没报 `skill_lib`），新的在「技能」页。
    /// 连接断开后照旧显示读到过的（只读）；换了主机重新建。
    fn skill_card(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
    ) -> Option<Entity<crate::skill::SkillCard>> {
        use fr_core::protocol::{CAP_SKILL, CAP_SKILL_LIB};
        let conn = self.app.read(cx).live_conn(key);
        // 主机更新以后换到「技能」页
        if (conn.as_ref()).is_some_and(|conn| conn.can(CAP_SKILL_LIB)) {
            self.skill_card = None;
            return None;
        }
        if let Some(card) = self.skill_card.as_ref().filter(|c| c.read(cx).key() == key) {
            return Some(card.clone());
        }
        if !conn.is_some_and(|conn| conn.can(CAP_SKILL)) {
            return None;
        }
        let app = self.app.clone();
        let card = cx.new(|cx| crate::skill::SkillCard::new(app, key, cx));
        self.skill_card = Some(card.clone());
        Some(card)
    }

    /// 到左边的某一项；`filter` 是仓库列表先筛哪个工作区（工作区的 id，None 不动）。
    pub fn show_section(
        &mut self,
        section: Section,
        filter: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.adding = None;
        self.selected = None;
        self.worktrees = None;
        self.section = section;
        if let Some(filter) = filter {
            self.filter = filter;
        }
        self.reread(section, cx);
        cx.notify();
    }

    /// 在设置里打开（`Some`）、离开共用的一页。
    pub fn show_shared(&mut self, section: Option<Section>, cx: &mut Context<Self>) {
        if self.shared == Some(Section::Skills) && section != self.shared {
            self.left_skills(cx);
        }
        self.shared = section;
        if let Some(section) = section {
            self.reread(section, cx);
        }
        cx.notify();
    }

    /// 回到 `section` 那一页：再读一遍，别处可能改过。
    fn reread(&mut self, section: Section, cx: &mut Context<Self>) {
        // 回到「AI 程序」：再问一遍（可能刚在终端里装完、登录完）
        if section == Section::Programs
            && let Some((page, _)) = &self.programs
        {
            page.update(cx, |page, cx| {
                page.unpoint();
                page.load(true, cx)
            });
        }
        // 回到「MCP」的清单：再读一遍（各程序自己的配置可能改过）
        if section == Section::Mcp
            && let Some(page) = &self.mcp
        {
            page.update(cx, |page, cx| {
                page.home(cx);
                page.load(cx)
            });
        }
        // 回到「技能」的清单：再读一遍（各程序目录里的可能改过）
        if section == Section::Skills
            && let Some(page) = &self.skills
        {
            page.update(cx, |page, cx| {
                page.home(cx);
                page.load(cx)
            });
        }
        // 回到「记忆」的清单：再读一遍（Claude Code 自己的目录可能有新的）
        if section == Section::Memory
            && let Some(page) = &self.memory
        {
            page.update(cx, |page, cx| {
                page.home(cx);
                page.load(cx)
            });
        }
        // 回到「来源」：再读一遍（插件库刷新过，命令行可能加过）
        if section == Section::Sources
            && let Some((page, _)) = &self.sources
        {
            page.update(cx, |page, cx| page.reload(cx));
        }
        // 「插件」和「AI 程序」的提供方：再读一遍（命令行可能装过、改过，文件可能变了）
        if matches!(section, Section::Programs | Section::Plugins)
            && let Some(page) = &self.plugins
        {
            page.update(cx, |page, cx| {
                page.home(cx);
                page.load(cx)
            });
        }
        // 回到「通知」：再读一遍（可能刚有一条没发出去，别处可能改过）
        if section == Section::Notify
            && let Some(page) = &self.notify
        {
            page.update(cx, |page, cx| page.load(cx));
        }
        // 回到「托管平台」：再读一遍，逐个试登录
        if section == Section::Forges
            && let Some(page) = &self.forges
        {
            page.update(cx, |page, cx| page.enter(cx));
        }
        // 回到「网页」：再读一遍（浏览器可能在别处登录、移除过）
        if section == Section::Web
            && let Some(page) = &self.web
        {
            page.update(cx, |page, cx| page.load(cx));
        }
        // 回到预设页时「kuai 技能」再读一次：命令行可能装过、卸过
        if section == Section::Presets
            && let Some(card) = self.skill_card.clone()
        {
            card.update(cx, |card, cx| card.reload(cx));
        }
    }

    /// 筛选现在算哪个：选的工作区已经删了就是全部。
    fn filter_now(&self, key: &str, cx: &App) -> String {
        let known = self.filter.is_empty()
            || self.filter == UNBOUND
            || self
                .app
                .read(cx)
                .workspaces_on(key)
                .unwrap_or_default()
                .iter()
                .any(|(ws, ..)| ws.id == self.filter);
        match known {
            true => self.filter.clone(),
            false => String::new(),
        }
    }

    /// 新建工作区（筛选那一排的「+」、行上工作区菜单里的「新建工作区…」）：存在这台主机上，建好了
    /// 筛到它；`entry` 有值时顺手把这个仓库放进去。
    fn new_workspace(
        &mut self,
        machine: String,
        entry: Option<RepoEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.check_writable(&machine, window, cx) {
            return;
        }
        let place = (machine.clone(), self.app.read(cx).machine_name(&machine));
        let this = cx.entity().downgrade();
        fr_ui::ui::new_workspace_dialog(place, window, cx, move |name, machine, _, cx| {
            this.update(cx, |this, cx| {
                let key = this
                    .app
                    .update(cx, |app, cx| app.add_workspace(&machine, &name, cx));
                let Some(key) = key else {
                    return;
                };
                match &entry {
                    Some(entry) => {
                        this.app.update(cx, |app, cx| {
                            app.add_to_workspace(&key, entry, cx);
                        });
                    }
                    None => this.filter = key.id.clone(),
                }
                cx.notify();
            })
            .ok();
        });
    }

    fn check_writable(&self, machine: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let app = self.app.read(cx);
        if app.writable(machine) {
            return true;
        }
        let text = tf!(
            "{name} 未连接，无法修改。",
            name = app.machine_name(machine)
        );
        window.push_notification(Notification::warning(text), cx);
        false
    }

    fn rename_workspace(
        &mut self,
        key: fr_ui::machines::WorkspaceKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.check_writable(&key.machine, window, cx) {
            return;
        }
        let old = self.app.read(cx).workspace_name(&key).to_string();
        let app = self.app.clone();
        fr_ui::ui::ask_name(
            tr("重命名工作区"),
            tr("新名称"),
            old,
            tr("重命名"),
            false,
            None,
            window,
            cx,
            move |name, _, cx| app.update(cx, |app, cx| app.rename_workspace(&key, &name, cx)),
        );
    }

    /// 删掉一个工作区（先问一下）。每台电脑至少留一个。仓库还在列表里。
    fn delete_workspace(
        &mut self,
        key: fr_ui::machines::WorkspaceKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.check_writable(&key.machine, window, cx) {
            return;
        }
        let (name, machine, count) = {
            let app = self.app.read(cx);
            (
                app.workspace_name(&key),
                app.machine_name(&key.machine),
                app.workspace_count(&key.machine),
            )
        };
        if count <= 1 {
            let text = match key.is_local() {
                true => tr("无法删除最后一个工作区。").to_string(),
                false => tf!("无法删除 {machine} 上的最后一个工作区。", machine),
            };
            window.push_notification(Notification::warning(text), cx);
            return;
        }
        // 服务器上的工作区：别的电脑上也跟着没了
        let shared = match key.is_local() {
            true => String::new(),
            false => tf!("工作区保存在 {machine}，所有电脑将同步删除。", machine),
        };
        let description = fr_core::i18n::sentences([shared.as_str(), tr("仓库仍在列表中。")]);
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (this, key) = (this.clone(), key.clone());
            alert
                .title(tf!("删除工作区「{name}」？", name))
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
                        .child(
                            Button::new("ok")
                                .label(tr("删除工作区"))
                                .with_variant(ButtonVariant::Danger)
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let key = key.clone();
                                    this.update(cx, |this, cx| {
                                        this.filter.clear();
                                        this.app.update(cx, |app, cx| {
                                            app.remove_workspace(&key, cx);
                                            app.resolve_current(cx);
                                        });
                                        cx.notify();
                                    })
                                    .ok();
                                }),
                        ),
                )
        });
    }

    /// 移除这台主机（先问一下；左下角的「移除主机…」）。
    fn remove_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.host_key(cx);
        let Some(server) = self.app.read(cx).server(&key).cloned() else {
            return;
        };
        let (app, id) = (self.app.clone(), server.id.clone());
        let says = fr_ui::roll::act(&self.app, "remove", &id, cx);
        fr_ui::roll::confirm(says, window, cx, move |_, cx| {
            app.update(cx, |app, cx| app.remove_server(&id, cx))
        });
    }

    /// 这一页显示出来了：读一遍选中那台上各个仓库的子仓库、分支、改动数。
    pub fn shown(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.visible = true;
        self.want_scan(cx);
        if self.section == Section::Web
            && let Some(page) = &self.web
        {
            page.update(cx, |page, cx| page.load(cx));
        }
        // 从终端（刚装完、登录完）回到「AI 程序」：再问一遍
        if self.section == Section::Programs
            && let Some((page, _)) = &self.programs
        {
            page.update(cx, |page, cx| page.load(true, cx));
        }
        if let Some(page) = &self.mcp {
            page.update(cx, |page, cx| page.load(cx));
        }
        if let Some(page) = &self.skills {
            page.update(cx, |page, cx| page.load(cx));
        }
        if let Some(page) = &self.memory {
            page.update(cx, |page, cx| page.load(cx));
        }
        if let Some(page) = &self.plugins {
            page.update(cx, |page, cx| page.load(cx));
        }
        if self.shared == Some(Section::Notify)
            && let Some(page) = &self.notify
        {
            page.update(cx, |page, cx| page.load(cx));
        }
        if let Some(page) = &self.forges {
            let on = self.shared == Some(Section::Forges);
            page.update(
                cx,
                |page, cx| if on { page.enter(cx) } else { page.load(cx) },
            );
        }
        cx.notify();
    }

    /// 这一页不显示了。
    pub fn hidden(&mut self) {
        self.visible = false;
    }

    fn left_skills(&self, cx: &mut Context<Self>) {
        if let Some(page) = &self.skills {
            page.update(cx, |page, cx| page.left(cx));
        }
    }

    fn want_scan(&mut self, cx: &mut Context<Self>) {
        let machine = self.selected(cx);
        let repos = self.app.read(cx).repos_on(&machine).unwrap_or_default();
        self.scan.update(cx, |scan, cx| scan.want(&repos, cx));
    }

    /// 展开、收起一个仓库下面的子仓库（这一页默认收着，列的是整台的仓库，全展开太长）。
    fn toggle_subs(&mut self, entry: RepoEntry, cx: &mut Context<Self>) {
        self.app.update(cx, |app, cx| {
            app.update_settings(cx, |settings| {
                match settings.unfolded_subs.contains(&entry) {
                    true => settings.unfolded_subs.retain(|other| *other != entry),
                    false => settings.unfolded_subs.push(entry),
                }
            })
        });
    }

    /// 「连接」；常驻进程被关闭了的是「启动」。
    fn connect(&mut self, key: &str, cx: &mut Context<Self>) {
        let key = key.to_string();
        self.app.update(cx, |app, cx| match app.closed_for(&key) {
            Some(closed) => app.start_daemon(&closed, cx),
            None => drop(app.connect(&key, cx)),
        });
    }

    /// [`Self::connect`] 那个按钮上的字。
    fn connect_label(&self, key: &str, cx: &App) -> &'static str {
        match self.app.read(cx).closed_for(key) {
            Some(_) => trc("常驻进程", "启动"),
            None => tr("连接"),
        }
    }

    /// 从列表中移除仓库（先问一下）。服务器上的列表保存在那台上，别的电脑上也跟着没了；关掉的
    /// 标签页留下的本机终端以后再也打不开，一起结束。
    fn confirm_remove(&mut self, entry: RepoEntry, window: &mut Window, cx: &mut Context<Self>) {
        let app = self.app.clone();
        let (name, shared_on) = {
            let state = app.read(cx);
            let shared_on = entry
                .server
                .as_deref()
                .map(|server| state.machine_name(server));
            (state.repo_name(&entry), shared_on)
        };
        let mut description = tf!("{path}\n仓库不受影响。", path = entry.path);
        if let Some(machine) = &shared_on {
            description.push('\n');
            description.push_str(&tf!(
                "列表保存在 {machine}，所有电脑将同步移除。",
                machine = machine
            ));
        }
        // 开着它的标签页（各个窗口里）：有未保存的、正在做操作的先不移除；别的一起关掉
        let (tabs, busy) = (crate::windows::all(cx).iter())
            .filter_map(|open| open.workspace.upgrade())
            .map(|ws| ws.read(cx).tabs_of(&entry, cx))
            .fold((0, 0), |(a, b), (open, busy)| (a + open, b + busy));
        if busy > 0 {
            let text = tf!("无法移除 {name}：文件未保存或操作进行中。", name = &name);
            window.push_notification(Notification::warning(text), cx);
            return;
        }
        if tabs > 0 {
            description.push('\n');
            description.push_str(&tf!("{n} 个标签页将关闭。", n = tabs));
        }
        fr_ui::ui::confirm(
            tf!("从列表中移除 {name}？", name = &name),
            description,
            tr("移除"),
            false,
            window,
            cx,
            move |cx| {
                app.update(cx, |app, cx| app.remove_repo(&entry, cx));
                let entry = entry.clone();
                cx.defer(move |cx| {
                    for open in crate::windows::all(cx) {
                        crate::windows::on(&open, cx, |ws, window, cx| {
                            ws.drop_repo_tabs(&entry, window, cx)
                        });
                    }
                });
            },
        );
    }

    /// 主机页上的提醒（见 [`Notice`]）：说明，下面一排按钮（复制安装命令、诊断）。
    fn render_notice(&self, key: &str, notice: Notice, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let color = match notice.warning {
            true => look.warning,
            false => look.danger,
        };
        let id = key.to_string();
        let command = notice.command.map(|command| {
            h_flex()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .px(px(10.))
                        .py(px(5.))
                        .rounded(px(8.))
                        .bg(cx.theme().background)
                        .font_family(fr_ui::fonts::mono())
                        .text_size(ui::text_px(12.5))
                        .whitespace_normal()
                        .child(command),
                )
                .child(
                    prefs::button("notice-copy", tr("复制命令")).on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(command.to_string()));
                    }),
                )
        });
        let diagnose = notice.diagnose.then(|| {
            h_flex().child(
                prefs::button("notice-diagnose", tr("诊断…")).on_click(cx.listener(
                    move |this, _, window, cx| {
                        fr_ui::diagnose::Diagnose::open(this.app.clone(), &id, None, window, cx)
                    },
                )),
            )
        });
        h_flex()
            .w_full()
            .flex_none()
            .items_start()
            .gap(px(10.))
            .px(px(14.))
            .py(px(10.))
            .rounded(px(11.))
            .bg(look.hover)
            .text_size(ui::text_px(13.))
            .line_height(px(20.))
            .child(
                Icon::new(IconName::TriangleAlert)
                    .size(px(16.))
                    .mt(px(2.))
                    .flex_none()
                    .text_color(color),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(8.))
                    .child(div().whitespace_normal().child(notice.text))
                    .children(command)
                    .children(diagnose),
            )
            .into_any_element()
    }

    /// 一台主机现在连没连上：一句话、它的颜色（要留意的才有）、能不能点「连接」、提醒（连不上的原因，
    /// 或者连上了但主机上的 git 用不了）。
    fn conn_state(
        &self,
        key: &str,
        cx: &App,
    ) -> (Option<Hsla>, SharedString, bool, Option<Notice>) {
        let app = self.app.read(cx);
        let loaded = app.machine(key).map(|m| m.live);
        let look = Look::of(cx);
        if app.server_disabled(key) {
            return (None, tr("已停用").into(), false, None);
        }
        // 正在启动的照下面写「正在连接…」
        if let Some(closed) = app.closed_for(key)
            && app.daemon_turn(&closed).is_none()
        {
            let text = match closed == key {
                true => tr("常驻进程已关闭").into(),
                false => tf!("{name} 的常驻进程已关闭", name = app.machine_name(&closed)).into(),
            };
            return (None, text, true, None);
        }
        match app.status(key) {
            ConnStatus::Idle => (None, tr("未连接").into(), true, None),
            // 后台重连的这一轮还没连上：上次失败的原因和「诊断…」留着
            ConnStatus::Connecting => {
                let notice = app.last_failure(key).map(|err| Notice {
                    text: tf!("上次连接失败：{err}", err = err.as_ref()).into(),
                    warning: false,
                    command: None,
                    diagnose: true,
                });
                (None, app.connecting_text(key), false, notice)
            }
            // 连过，但订阅断了（还没来得及重连）。重连没连上的不在这里：照下面写「连接失败」和原因，
            // 不然主机密钥变了这样的原因看不到
            ConnStatus::Ready(_) | ConnStatus::Failed(_)
                if loaded == Some(false) && !app.connect_failed(key) =>
            {
                (None, tr("已断开").into(), true, None)
            }
            ConnStatus::Ready(conn) => {
                let time = connect_time(conn.connect_time);
                let text = match fr_ui::machines::split_relay(key) {
                    // kuaid 的版本是那台电脑上常驻的那个报的：和 Kuai 同一个版本号，连接时不是这一版
                    // 的会被换掉，只有别的电脑上更新的 Kuai 升过它时才比这边新。经由哪台在名字
                    // 后面写着（列表里、上面的小标签），这里不重复
                    Some(_) => tf!(
                        "已连接 · kuaid {version} · {time}",
                        version = conn.hello.version,
                        time
                    ),
                    None => tf!(
                        "已连接 · kuaid {version} · {git} · {time}{installed}",
                        version = conn.hello.version,
                        git = fr_ui::diagnose::git_label(&conn.hello.git),
                        time,
                        installed = if conn.installed {
                            tr(" · 已安装 kuaid")
                        } else {
                            ""
                        }
                    ),
                };
                // 连上了但 git 用不了：下面说明怎么装
                match git_notice(&conn.hello.git, conn.hello.os == "windows") {
                    Some(notice) => (None, text.into(), false, Some(notice)),
                    None => (None, text.into(), false, None),
                }
            }
            ConnStatus::Failed(err) => {
                let notice = Notice {
                    text: err,
                    warning: false,
                    command: None,
                    diagnose: true,
                };
                (Some(look.danger), tr("连接失败").into(), true, Some(notice))
            }
        }
    }

    /// 共用的这一页，窗口看着的主机认得没有。
    fn knows(&self, section: Section, cx: &App) -> bool {
        use fr_core::protocol as p;
        let conn = self.app.read(cx).live_conn(&self.host_key(cx));
        let cap = match section {
            Section::Presets => return true,
            Section::Sources => return crate::source_page::has(conn.as_deref()),
            Section::Mcp => p::CAP_MCP,
            Section::Skills => p::CAP_SKILL_LIB,
            Section::Memory => p::CAP_MEMORY,
            Section::Plugins => p::CAP_PLUGINS,
            Section::Forges => p::CAP_FORGES,
            _ => p::CAP_SYNC,
        };
        conn.is_some_and(|conn| conn.can(cap))
    }

    /// 现在有的各页：共用的，和窗口看着的主机自己的。
    pub fn sections(&self, cx: &App) -> Vec<Section> {
        let shared = SHARED.into_iter().filter(|one| self.knows(*one, cx));
        let own = self.own_rows(cx).into_iter().map(|(section, ..)| section);
        shared.chain(own).collect()
    }

    /// 窗口看着的主机自己的几页：图标和名称。
    pub fn own_rows(&self, cx: &App) -> Vec<(Section, IconName, &'static str)> {
        use fr_core::protocol as p;
        let host = self.host_key(cx);
        let app = self.app.read(cx);
        let conn = app.live_conn(&host);
        let can = |cap: &str| conn.as_ref().is_some_and(|conn| conn.can(cap));
        let all = [
            (
                self.has_overview(&host, cx),
                (Section::Overview, IconName::Activity, tr("概览")),
            ),
            (
                true,
                (Section::Repos, IconName::FolderGit2, trc("列表", "仓库")),
            ),
            (
                can(p::CAP_PROGRAMS),
                (Section::Programs, IconName::Bot, tr("AI 程序")),
            ),
            (
                host != LOCAL || can(p::CAP_SYNC),
                (Section::Conn, IconName::Network, trc("标题", "连接")),
            ),
            (true, (Section::Daemon, IconName::Cpu, tr("常驻进程"))),
            (can(p::CAP_WEB), (Section::Web, IconName::Globe, tr("网页"))),
            (
                app.server(&host).is_some(),
                (Section::Maps, IconName::Link, tr("目录映射")),
            ),
        ];
        (all.into_iter())
            .filter_map(|(on, row)| on.then_some(row))
            .collect()
    }

    /// 设置左栏里由这边画的几页，照 [`SHARED`] 的先后；主机不认得的没有。
    pub fn shared_rows(&mut self, cx: &mut Context<Self>) -> Vec<SharedRow> {
        let host = self.host_key(cx);
        // 要写有几个等着确认、几个服务、几个主机名
        let mcp = (self.mcp_page(&host, cx)).and_then(|page| page.read(cx).side());
        let skills = (self.skills_page(&host, cx)).and_then(|page| page.read(cx).side());
        let at = self.host_key(cx);
        let memory = (self.memory_page(&at, cx)).and_then(|page| page.read(cx).side());
        let plugins = self.plugins_page(&host, cx);
        let waiting = plugins.map_or(0, |page| page.read(cx).waiting(cx));
        let forges = (self.forges_page(&host, cx)).and_then(|page| page.read(cx).count());
        let row = |section: Section| SharedRow {
            section,
            icon: IconName::Rocket,
            label: "",
            count: None,
            need: String::new(),
            warn: String::new(),
        };
        (SHARED.into_iter())
            .filter_map(|section| {
                let (icon, label) = match section {
                    Section::Presets => (IconName::Rocket, tr("预设")),
                    Section::Mcp => (IconName::Wrench, "MCP"),
                    Section::Skills => (IconName::Layers, tr("技能")),
                    Section::Memory => (IconName::Brain, tr("记忆")),
                    Section::Plugins => (IconName::Plug, trc("列表", "插件")),
                    Section::Sources => (IconName::Library, trc("列表", "来源")),
                    Section::Forges => (IconName::GitPullRequest, tr("托管平台")),
                    _ => (IconName::Monitor, tr("主机")),
                };
                let seen = |count: u32| (count > 0).then_some(count as usize);
                let row = SharedRow {
                    icon,
                    label,
                    ..row(section)
                };
                self.knows(section, cx).then(|| match section {
                    Section::Presets => SharedRow {
                        count: Some(fr_ui::presets::all(&host, cx).len()),
                        ..row
                    },
                    Section::Mcp => SharedRow {
                        count: mcp.as_ref().and_then(|side| seen(side.count)),
                        need: (mcp.as_ref()).map_or(String::new(), |side| side.need.clone()),
                        ..row
                    },
                    Section::Skills => SharedRow {
                        count: skills.as_ref().and_then(|side| seen(side.count)),
                        need: (skills.as_ref()).map_or(String::new(), |side| side.need.clone()),
                        ..row
                    },
                    Section::Memory => SharedRow {
                        count: memory.as_ref().and_then(|side| seen(side.count)),
                        need: (memory.as_ref()).map_or(String::new(), |side| side.need.clone()),
                        ..row
                    },
                    Section::Plugins if waiting > 0 => SharedRow {
                        warn: tf!("{n} 个未确认", n = waiting),
                        ..row
                    },
                    Section::Forges => SharedRow {
                        count: forges.filter(|n| *n > 0),
                        ..row
                    },
                    _ => row,
                })
            })
            .collect()
    }

    /// 共用的那一页 `section`：设置里右边那一块。
    pub fn render_shared(
        &mut self,
        section: Section,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let host = self.host_key(cx);
        let compact = window.viewport_size().width.as_f32() < fr_git::repo_rows::COMPACT_BELOW;
        self.render_section(section, &host, compact, window, cx)
    }

    /// 左边：顶上是这台主机，下面是它的各项；经它连的别的主机列在后面；最下面「移除主机…」。别的主机
    /// 不在这一页出现（在标题栏的主机菜单里）。
    fn render_side(&self, selected: &str, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let panel = cx.theme().sidebar;
        let host = self.host_key(cx);
        let roll = fr_ui::roll::view(&self.app, cx);
        let local = host == LOCAL;
        let on_host = selected == host;
        let app = self.app.read(cx);
        let name = app.machine_name(&host);
        let summary: SharedString = match local {
            true => computer_name().unwrap_or_default().into(),
            false => crate::workspace::machine_status(app, &host, cx).0,
        };
        let repo_count = app.repos_on(&host).map(|repos| repos.len());
        let server = app.server(&host).cloned();
        let map_count = server.as_ref().map(|server| server.mappings.len());
        let relays = self.relay_groups(cx);
        let shown = self.shown_section(&host, cx);
        let item = |section: Section, icon: IconName, label: &'static str, count: Option<usize>| {
            side_row::nav_row_at(label, icon, label, on_host && shown == section, cx)
                .children(count.map(|n| side_row::nav_note(n.to_string(), look.muted).mr(px(6.))))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.show_section(section, None, cx);
                    this.want_scan(cx);
                }))
        };
        let mut rows: Vec<AnyElement> = (self.own_rows(cx).into_iter())
            .map(|(section, icon, label)| {
                let count = match section {
                    Section::Repos => repo_count,
                    Section::Maps => map_count.filter(|n| *n > 0),
                    _ => None,
                };
                item(section, icon, label, count).into_any_element()
            })
            .collect();
        for group in relays {
            let title = match group.id.is_empty() {
                true => tr("经此主机连接").into(),
                false => SharedString::from(group.name),
            };
            rows.push(
                div()
                    .px(px(side_row::ROW_LEFT))
                    .pt(px(14.))
                    .pb(px(4.))
                    .text_size(ui::text_px(12.))
                    .text_color(look.muted)
                    .child(title)
                    .into_any_element(),
            );
            for server in group.servers {
                let (key, way) = (server.id, server.way);
                let id = SharedString::from(format!("relay-host-{key}"));
                let on = selected == key;
                let row = match way.id.is_empty() {
                    true => {
                        side_row::nav_row_at(id, IconName::CornerDownRight, server.name, on, cx)
                    }
                    false => {
                        let way = (way.id.as_str(), way.icon.as_str(), !way.missing.is_empty());
                        let mark = ui::reach_mark(way, 16., side_row::nav_color(on, cx));
                        side_row::nav_row_with(id, mark, server.name, on, cx)
                    }
                };
                rows.push(
                    row.when(server.off, |row| row.opacity(0.5))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.selected = Some(key.clone());
                            this.want_scan(cx);
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
        }
        let own = server.is_some() && !fr_ui::settings::auto_listed(&host);
        let leave =
            (local && roll.as_ref().is_some_and(|roll| roll.listed)).then(|| {
                div().flex_none().p(px(8.)).child(
                    Button::new("leave-roll")
                        .small()
                        .ghost()
                        .w_full()
                        .label(tr("退出主机名单…"))
                        .text_color(look.danger)
                        .on_click(cx.listener(|this, _, window, cx| {
                            fr_ui::roll::leave(&this.app, window, cx)
                        })),
                )
            });
        // 本机自己不可连接其他主机的移除不了别的
        let can = roll.is_none_or(|roll| roll.can);
        let remove = (own && can).then(|| {
            div().flex_none().p(px(8.)).child(
                Button::new("remove-host")
                    .small()
                    .ghost()
                    .w_full()
                    .label(tr("移除主机…"))
                    .text_color(look.danger)
                    .on_click(cx.listener(|this, _, window, cx| this.remove_host(window, cx))),
            )
        });
        v_flex()
            .w(px(width))
            .flex_none()
            .relative()
            .h_full()
            .bg(panel)
            .child(
                v_flex()
                    .flex_none()
                    .px(px(side_row::PAD_LEFT + side_row::ROW_LEFT))
                    .pt(px(8.))
                    .pb(px(8.))
                    .child(
                        ui::clipped("servers-title", name)
                            .text_size(ui::text_px(14.))
                            .font_weight(FontWeight::MEDIUM),
                    )
                    .child(
                        ui::clipped("servers-summary", summary)
                            .text_size(ui::text_px(12.))
                            .text_color(look.muted),
                    ),
            )
            .child(
                v_flex()
                    .id("server-rows")
                    .flex_1()
                    .min_h_0()
                    .pl(px(side_row::PAD_LEFT))
                    .pr(px(side_row::PAD_RIGHT))
                    .pb(px(10.))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .children(leave)
            .children(remove)
            .child(fr_ui::side_split::handle("servers-side-split", &self.app))
            .into_any_element()
    }

    /// 经这台连的另一台主机的页头：名字，后面是连没连上、登录地址、经由哪台；没连着时右边「连接」。
    /// 另外返回连不上的原因（单放一块，整段显示）。它的连接设置保存在转接的那台上，这里不能改。
    fn render_head(&self, key: &str, cx: &mut Context<Self>) -> (AnyElement, Option<Notice>) {
        let (_, text, retry, failure) = self.conn_state(key, cx);
        let (name, notes) = {
            let app = self.app.read(cx);
            let login = app.relayed_server(key).map(|server| server.shown_target());
            let via = fr_ui::machines::split_relay(key)
                .map(|(via, _)| tf!("经由 {path}", path = app.machine_name(via)));
            let notes: Vec<String> = (std::iter::once(text.to_string()).chain(login).chain(via))
                .filter(|part| !part.is_empty())
                .collect();
            (app.machine_name(key), notes.join(" · "))
        };
        let connect = retry.then(|| {
            let id = key.to_string();
            Button::new("server-connect")
                .small()
                .primary()
                .label(self.connect_label(key, cx))
                .on_click(cx.listener(move |this, _, _, cx| this.connect(&id, cx)))
        });
        let head = lay::page_head(name, notes, h_flex().flex_none().children(connect), cx);
        (head.into_any_element(), failure)
    }

    /// 这台主机的连接设置（见 `host_conn`）：第一次看「连接」时建，换了主机重建。没保存的修改切到别的
    /// 项再回来还在。
    fn conn_form(&mut self, key: &str, cx: &mut Context<Self>) -> Option<Entity<HostConn>> {
        self.app.read(cx).server(key)?;
        if (self.conn_form.as_ref()).is_none_or(|(form, _)| form.read(cx).id() != key) {
            let app = self.app.clone();
            let form = cx.new(|cx| HostConn::new(app, key, cx));
            let heard = cx.subscribe(&form, |_, _, event: &HostConnEvent, cx| match event {
                HostConnEvent::Kept(id) => cx.emit(ManagerEvent::HostKept(id.clone())),
            });
            self.conn_form = Some((form, heard));
        }
        self.conn_form.as_ref().map(|(form, _)| form.clone())
    }

    /// 「连接」右边的卡片：连没连上（版本、用时），连不上的原因，正在转发的端口；下面「连接」或
    /// 「重新连接」「诊断…」「停用」，停用着的只有「启用」。
    fn render_conn_card(&self, key: &str, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let (tone, text, retry, notice) = self.conn_state(key, cx);
        let (blocker, status) = {
            let app = self.app.read(cx);
            let blocker = app
                .disabled_by(key)
                .map(|server| (server.id.clone(), server.name.clone()));
            (blocker, app.status(key))
        };
        let disabled = blocker.is_some();
        // 停用的是跳板机、经由的主机：写明是哪台，「启用」发给它（发给这台不起作用）
        let other = blocker.filter(|(id, _)| id != key);
        let connecting = !disabled && matches!(status, ConnStatus::Connecting);
        let connected = !disabled && !retry && matches!(status, ConnStatus::Ready(_));
        // 状态那句话是「已连接 · kuaid … · git … · 连接用时 …」：第一段当标题，后面的写在下面
        let (title, detail): (SharedString, Option<SharedString>) = match text.split_once(" · ") {
            Some((title, detail)) => (title.to_string().into(), Some(detail.to_string().into())),
            None => (text.clone(), None),
        };
        let detail = match (&other, disabled) {
            (Some((id, name)), _) => Some(
                match fr_ui::machines::split_relay(key).is_some_and(|(via, _)| via == id) {
                    true => tf!("{name} 已停用", name = name.as_str()).into(),
                    false => tf!("跳板机 {name} 已停用", name = name.as_str()).into(),
                },
            ),
            (None, true) => Some(tr("主机上的终端和定时任务不受影响。").into()),
            (None, false) => detail,
        };
        // 正在转发的端口（终端里点了主机上的 localhost 网址转过来的）：列出来，可以停掉
        let forwards: Vec<AnyElement> = fr_ui::port_forward::active(key, cx)
            .into_iter()
            .map(|(port, local)| {
                let id = key.to_string();
                h_flex()
                    .child(
                        Button::new(SharedString::from(format!("stop-forward-{port}")))
                            .xsmall()
                            .ghost()
                            .label(tf!("停止转发 {port}（localhost:{local}）", port, local))
                            .on_click(move |_, _, cx| fr_ui::port_forward::stop(&id, port, cx)),
                    )
                    .into_any_element()
            })
            .collect();
        let toggle = |target: &str, to: bool| {
            let (app, target) = (self.app.clone(), target.to_string());
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                app.update(cx, |app, cx| app.set_server_disabled(&target, to, cx));
            }
        };
        let mut buttons: Vec<AnyElement> = Vec::new();
        if disabled {
            let (target, label): (&str, SharedString) = match &other {
                Some((id, name)) => (id, tf!("启用 {name}", name = name.as_str()).into()),
                None => (key, tr("启用").into()),
            };
            buttons.push(
                Button::new("server-enable")
                    .small()
                    .primary()
                    .label(label)
                    .on_click(toggle(target, false))
                    .into_any_element(),
            );
        } else {
            if retry {
                let id = key.to_string();
                buttons.push(
                    Button::new("server-connect")
                        .small()
                        .primary()
                        .label(self.connect_label(key, cx))
                        .on_click(cx.listener(move |this, _, _, cx| this.connect(&id, cx)))
                        .into_any_element(),
                );
            }
            if connected {
                let (app, id) = (self.app.clone(), key.to_string());
                buttons.push(
                    Button::new("server-reconnect")
                        .secondary()
                        .small()
                        .label(tr("重新连接"))
                        .on_click(move |_, _, cx| {
                            app.update(cx, |app, cx| app.reconnect_server(&id, cx))
                        })
                        .into_any_element(),
                );
            }
            // 提示框里已经有「诊断…」的不重复
            if !notice.as_ref().is_some_and(|notice| notice.diagnose) {
                let id = key.to_string();
                buttons.push(
                    Button::new("server-diagnose")
                        .secondary()
                        .small()
                        .label(tr("诊断…"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            fr_ui::diagnose::Diagnose::open(this.app.clone(), &id, None, window, cx)
                        }))
                        .into_any_element(),
                );
            }
            // 重装了系统、重新加进来的：接替原来那台
            let heirs = (fr_ui::roll::row(&self.app, key, cx))
                .map(|row| row.heirs)
                .unwrap_or_default();
            if !heirs.is_empty() {
                let (app, id) = (self.app.clone(), key.to_string());
                buttons.push(
                    Button::new("server-succeed")
                        .secondary()
                        .small()
                        .label(tr("接替其他主机…"))
                        .on_click(move |_, window, cx| {
                            crate::heir_dialog::show(&app, &id, heirs.clone(), window, cx)
                        })
                        .into_any_element(),
                );
            }
            // 插件自动列出的只读
            if !fr_ui::settings::auto_listed(key) {
                buttons.push(
                    Button::new("server-disable")
                        .small()
                        .ghost()
                        .label(tr("停用"))
                        .on_click(toggle(key, true))
                        .into_any_element(),
                );
            }
        }
        let notice = notice.map(|notice| {
            let look = Look::of(cx);
            let color = if notice.warning {
                look.warning
            } else {
                look.danger
            };
            // 卡片自己就是淡底的：原因直接写，命令、诊断接在下面
            let (id, command) = (key.to_string(), notice.command);
            v_flex()
                .gap(px(8.))
                .text_size(ui::text_px(13.))
                .line_height(px(19.))
                .child(
                    div()
                        .whitespace_normal()
                        .text_color(color)
                        .child(notice.text),
                )
                .children(command.map(|command| {
                    div()
                        .px(px(10.))
                        .py(px(5.))
                        .rounded(px(8.))
                        .bg(cx.theme().background)
                        .font_family(fr_ui::fonts::mono())
                        .text_size(ui::text_px(12.5))
                        .whitespace_normal()
                        .child(command)
                }))
                .child(
                    h_flex()
                        .gap(px(6.))
                        .children(command.map(|command| {
                            prefs::button("notice-copy", tr("复制命令")).on_click(
                                move |_, _, cx| {
                                    let text = command.to_string();
                                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                                },
                            )
                        }))
                        .when(notice.diagnose, |row| {
                            row.child(prefs::button("notice-diagnose", tr("诊断…")).on_click(
                                cx.listener(move |this, _, window, cx| {
                                    let app = this.app.clone();
                                    fr_ui::diagnose::Diagnose::open(app, &id, None, window, cx)
                                }),
                            ))
                        }),
                )
        });
        lay::form_card(cx)
            .child(
                h_flex()
                    .gap(px(8.))
                    .text_size(ui::text_px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .when_some(tone, |line, tone| line.text_color(tone))
                    .when(connecting, |line| line.child(fr_ui::marks::sticks(15.)))
                    .child(title),
            )
            .children(detail.map(|detail| {
                div()
                    .text_size(ui::text_px(12.5))
                    .line_height(px(18.))
                    .text_color(look.muted)
                    .whitespace_normal()
                    .child(detail)
            }))
            .children(notice)
            .children(forwards)
            .child(h_flex().flex_wrap().gap(px(6.)).children(buttons))
            .into_any_element()
    }

    /// 仓库放在哪些工作区的菜单（点行上的工作区标记弹出来）：这台主机上的工作区一行一个，勾着的是
    /// 放在里面的，点一下放进去、拿出来；最下面「新建工作区…」（建好顺手放进去）。
    fn ws_menu(
        &self,
        entry: &RepoEntry,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let (app, entry, me) = (self.app.clone(), entry.clone(), self.me.clone());
        move |mut menu, _, cx| {
            // 经别的主机连的那台上的仓库，放的是那台主机的工作区
            let machine = crate::workspace::scope::host_of(&entry);
            let state = app.read(cx);
            let writable = state.writable(&machine);
            let list = state.workspaces_on(&machine).unwrap_or_default();
            menu = menu.min_w(px(200.)).label(tr("所属工作区"));
            for (key, name, _) in list {
                let held = holds(state, &key, &entry);
                let (app, entry) = (app.clone(), entry.clone());
                menu = menu.item(
                    PopupMenuItem::new(name)
                        .checked(held)
                        .disabled(!writable)
                        .on_click(move |_, _, cx| {
                            app.update(cx, |app, cx| match held {
                                true => drop(app.remove_from_workspace(&key, &entry, cx)),
                                false => drop(app.add_to_workspace(&key, &entry, cx)),
                            });
                        }),
                );
            }
            let (machine, entry, me) = (machine.clone(), entry.clone(), me.clone());
            menu.separator()
                .item(
                    PopupMenuItem::new(tr("新建工作区…")).on_click(move |_, window, cx| {
                        let (machine, entry) = (machine.clone(), entry.clone());
                        me.update(cx, |this, cx| {
                            this.new_workspace(machine, Some(entry), window, cx)
                        })
                        .ok();
                    }),
                )
        }
    }

    /// 仓库那一行「在哪些工作区里」那一格：几块小牌，点开改；哪个都不在的是「+ 工作区」。
    fn repo_spaces(&self, entry: &RepoEntry, cx: &App) -> AnyElement {
        let look = Look::of(cx);
        let app = self.app.read(cx);
        let mut machines: Vec<&String> = app.machines.keys().collect();
        machines.sort_by_key(|key| (key.as_str() != LOCAL, key.as_str()));
        let homes: Vec<(WorkspaceKey, String)> = (machines.into_iter())
            .flat_map(|machine| app.workspaces_on(machine).unwrap_or_default())
            .filter(|(key, ..)| app.members(key).contains(entry))
            .map(|(key, name, _)| (key, name))
            .collect();
        let tip = match homes.is_empty() {
            true => tr("添加到工作区").to_string(),
            false => (homes.iter())
                .map(|(key, name)| match key.is_local() {
                    true => tf!("工作区「{name}」 · 存于本机", name),
                    false => tf!(
                        "工作区「{name}」 · 存于 {machine}",
                        name,
                        machine = app.machine_name(&key.machine)
                    ),
                })
                .collect::<Vec<_>>()
                .join("\n"),
        };
        let chip = || {
            h_flex()
                .flex_none()
                .h(px(22.))
                .px(px(8.))
                .gap(px(4.))
                .rounded(px(7.))
                .text_size(ui::text_px(12.5))
                .whitespace_nowrap()
        };
        let chips: Vec<Div> = match homes.is_empty() {
            true => vec![
                chip()
                    .text_color(look.muted)
                    .child(Icon::new(IconName::Plus).size(px(13.)))
                    .child(tr("工作区")),
            ],
            false => (homes.into_iter())
                .map(|(_, name)| chip().bg(look.selected).child(name))
                .collect(),
        };
        // 在行里，行本身点了是打开仓库：按下的事件到这里为止
        div()
            .min_w_0()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Button::new(SharedString::from(format!("ws-chips:{}", entry.path)))
                    .ghost()
                    .small()
                    .px_0()
                    .child(h_flex().gap(px(4.)).children(chips))
                    .tooltip(tip)
                    .dropdown_menu(self.ws_menu(entry)),
            )
            .into_any_element()
    }

    /// 一个仓库都没有时（管理主机的「仓库」、Git 页、文件页）：打开、克隆、新建三张卡片，主机上的下面再列出
    /// 主目录下找到的仓库，一个个打开或全部打开。
    pub(crate) fn render_first_steps(&self, key: &str, cx: &mut Context<Self>) -> AnyElement {
        let local = key == LOCAL;
        // 还没找过主目录下的仓库：画完这一帧去找（连着才找）
        let ready = matches!(self.app.read(cx).status(key), ConnStatus::Ready(_));
        if !local && ready && !self.discovered.contains_key(key) {
            let key = key.to_string();
            cx.spawn(async move |this, cx| {
                this.update(cx, |this, cx| this.discover(&key, cx)).ok();
            })
            .detach();
        }
        let (muted, card_hover) = (cx.theme().muted_foreground, ui::tones(cx).card_hover);
        let ways = [
            (
                "first-open",
                IconName::FolderSearch,
                match local {
                    true => tr("添加本机仓库…"),
                    false => tr("打开仓库…"),
                },
                match local {
                    true => tr("可一次选择多个仓库。"),
                    false => tr("选择主机上的仓库。"),
                },
                AddRepo::Open,
            ),
            (
                "first-clone",
                IconName::Download,
                tr("克隆…"),
                tr("从网址克隆仓库。"),
                AddRepo::Clone,
            ),
            (
                "first-new",
                IconName::FolderPlus,
                tr("新建项目…"),
                tr("新建文件夹并初始化为 Git 仓库。"),
                AddRepo::New,
            ),
        ];
        let cards = ways.map(|(id, icon, title, says, what)| {
            let key = key.to_string();
            v_flex()
                .id(id)
                .test_support()
                .flex_1()
                .min_w(px(180.))
                // 边画在里面
                .px(px(17.5))
                .pt(px(17.5))
                .pb(px(16.5))
                .rounded(px(14.))
                .map(|card| match what {
                    AddRepo::Open => card.field_face_on(cx),
                    _ => card.field_face(cx),
                })
                .hover(|s| s.bg(card_hover))
                .cursor_pointer()
                .child(Icon::new(icon).size(px(20.)).text_color(muted))
                .child(
                    div()
                        .mt(px(10.))
                        .text_size(ui::text_px(13.5))
                        .font_weight(FontWeight::MEDIUM)
                        .child(title),
                )
                .child(
                    div()
                        .mt(px(2.))
                        .text_size(ui::text_px(12.5))
                        .text_color(muted)
                        .whitespace_normal()
                        .child(says),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.add_repo_on(&key, what, None, window, cx)
                }))
        });
        // 不用 h_flex（它把孩子竖着居中）：三张卡片一样高
        let cards = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(10.))
            .children(cards);
        let note = |text: SharedString| {
            div()
                .mt(px(18.))
                .text_size(ui::text_px(13.))
                .text_color(muted)
                .child(text)
        };
        // 主目录下找到的仓库
        let found = (self.discovered.get(key)).map(|found| match &found.repos {
            None => h_flex()
                .mt(px(22.))
                .gap(px(9.))
                .text_size(ui::text_px(13.))
                .text_color(muted)
                .child(fr_ui::marks::sticks(17.))
                .child(tr("正在查找主目录下的仓库…"))
                .into_any_element(),
            Some(repos) if repos.is_empty() => note(match found.failed {
                true => tr("无法查找主目录中的仓库。请使用「打开仓库…」。").into(),
                false => tr("主目录中未找到仓库。").into(),
            })
            .into_any_element(),
            Some(repos) => {
                let entry = |path: &String| RepoEntry {
                    server: Some(key.to_string()),
                    path: path.clone(),
                };
                let all: Vec<RepoEntry> = repos.iter().map(entry).collect();
                let title: SharedString = match found.truncated {
                    true => tf!("主目录：{n}+ 个仓库", n = repos.len()).into(),
                    false => tf!("主目录：{n} 个仓库", n = repos.len()).into(),
                };
                let more = repos.len().saturating_sub(8);
                let rows = repos.iter().take(8).enumerate().map(|(ix, path)| {
                    let entry = entry(path);
                    h_flex()
                        .min_h(px(48.))
                        .gap(px(12.))
                        .child(ui::icon(IconName::FolderGit2).text_color(muted))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_size(ui::text_px(13.5))
                                        .child(fr_ui::settings::base_name(path).to_string()),
                                )
                                .child(
                                    ui::clipped(("discovered-path", ix), path.clone())
                                        .text_size(ui::text_px(12.))
                                        .text_color(muted),
                                ),
                        )
                        .child(
                            Button::new(("discovered-open", ix))
                                .secondary()
                                .small()
                                .label(tr("打开"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.add_and_open(vec![entry.clone()], None, cx)
                                })),
                        )
                });
                v_flex()
                    .mt(px(22.))
                    .child(
                        h_flex()
                            .min_h(px(30.))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(ui::text_px(12.5))
                                    .text_color(muted)
                                    .child(title),
                            )
                            .child(
                                Button::new("discovered-all")
                                    .secondary()
                                    .small()
                                    .label(tr("全部打开"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.add_and_open(all.clone(), None, cx)
                                    })),
                            ),
                    )
                    .children(rows)
                    .when(more > 0, |list| {
                        list.child(note(tf!("{n} 个仓库未列出", n = more).into()))
                    })
                    .into_any_element()
            }
        });
        v_flex().child(cards).children(found).into_any_element()
    }

    /// 仓库页头上的按钮：新建项目、克隆、打开（本机是添加本机仓库）。`into`：下面筛着的工作区，这几个
    /// 按钮加的仓库也放进去。
    fn repo_buttons(
        &self,
        key: &str,
        live: bool,
        into: Option<WorkspaceKey>,
        cx: &mut Context<Self>,
    ) -> Div {
        let button = |id: &'static str, label: &'static str, what: AddRepo| {
            let (key, into) = (key.to_string(), into.clone());
            let button = match what {
                AddRepo::Open => lay::create(id, label),
                _ => lay::aside(id, label),
            };
            button
                .disabled(!live)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.add_repo_on(&key, what, into.clone(), window, cx)
                }))
        };
        let (id, label) = match key == LOCAL {
            true => ("server-add-local", tr("添加本机仓库…")),
            false => ("server-open-repo", tr("打开仓库…")),
        };
        h_flex()
            .flex_none()
            .gap(px(6.))
            .child(
                button("server-new-project", tr("新建项目…"), AddRepo::New)
                    .tooltip(tr("新建文件夹并初始化为 Git 仓库")),
            )
            .child(button("server-clone", tr("克隆…"), AddRepo::Clone))
            .child(button(id, label, AddRepo::Open))
    }

    /// 这次还没连上的服务器：不知道上面有什么（不做缓存，见 2.26 节），给一个「连接」。
    fn render_offline(&self, key: &str, connecting: bool, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let id = key.to_string();
        v_flex()
            .items_center()
            .gap(px(8.))
            .py(px(44.))
            .child(lay::nt(tr("主机未连接"), look))
            .child(
                ui::busy(
                    Button::new("server-connect-blank"),
                    IconName::Plug,
                    self.connect_label(key, cx),
                    connecting,
                )
                .small()
                .primary()
                .disabled(connecting)
                .on_click(cx.listener(move |this, _, _, cx| this.connect(&id, cx))),
            )
            .into_any_element()
    }

    /// 筛选那一排：全部、各个工作区、未加入，最后「+」新建工作区；选着一个工作区时下面多一行它的名字和
    /// 重命名、删除。工作区只是标签：删了它仓库还在。
    fn render_filters(
        &self,
        key: &str,
        filter: &str,
        counts: (usize, usize),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let app = self.app.read(cx);
        let workspaces = app.workspaces_on(key).unwrap_or_default();
        let mut choices: Vec<(String, SharedString, usize)> =
            vec![(String::new(), tr("全部").into(), counts.0)];
        choices.extend(
            (workspaces.iter()).map(|(ws, name, n)| (ws.id.clone(), name.clone().into(), *n)),
        );
        if !workspaces.is_empty() {
            choices.push((UNBOUND.to_string(), tr("未加入").into(), counts.1));
        }
        let chips = choices.into_iter().map(|(to, name, n)| {
            let id = SharedString::from(format!("ws-filter:{to}"));
            ui::pick_chip(id, name, Some(n), filter == to, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.filter = to.clone();
                    cx.notify();
                },
            ))
        });
        let chips: Vec<_> = chips.collect();
        let machine = key.to_string();
        let new = ui::icon_button("ws-filter-new", IconName::Plus, false, (28., 15.), cx)
            .tooltip(|window, cx| ui::tip(tr("新建工作区"), window, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.new_workspace(machine.clone(), None, window, cx)
            }));
        let chosen = (workspaces.into_iter()).find(|(ws, ..)| ws.id == filter);
        let bar = chosen.map(|(ws, name, _)| {
            let (rename, delete) = (ws.clone(), ws);
            h_flex()
                .min_h(px(30.))
                .mt(px(8.))
                .gap(px(6.))
                .child(
                    ui::clipped("ws-name", name)
                        .flex_1()
                        .text_size(ui::text_px(13.))
                        .font_weight(FontWeight::MEDIUM),
                )
                .child(
                    prefs::button("ws-rename", tr("重命名…")).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.rename_workspace(rename.clone(), window, cx)
                        },
                    )),
                )
                .child(
                    prefs::button("ws-delete", tr("删除工作区…")).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.delete_workspace(delete.clone(), window, cx)
                        },
                    )),
                )
        });
        v_flex()
            .w_full()
            .flex_none()
            .mb(px(8.))
            .child(
                h_flex()
                    .flex_wrap()
                    .ml(px(-11.))
                    .gap(px(3.))
                    .children(chips)
                    .child(new),
            )
            .children(bar)
            .into_any_element()
    }

    /// 选中那台上的仓库：页头上写什么、有哪些按钮，下面是什么。`filtered`：这台主机自己的列表可以按
    /// 工作区筛（经它连的别的主机的不筛）。
    fn render_repos(
        &self,
        key: &str,
        compact: bool,
        filtered: bool,
        cx: &mut Context<Self>,
    ) -> (SharedString, Option<Div>, AnyElement) {
        let local = key == LOCAL;
        let (repos, live, writable, jump_only, connecting, trees_ok) = {
            let app = self.app.read(cx);
            let live = local || app.machine(key).is_some_and(|m| m.live);
            (
                app.repos_on(key),
                live,
                app.writable(key),
                !local && !app.settings.jump_users(key).is_empty(),
                matches!(app.status(key), ConnStatus::Connecting),
                // 工作树设置：旧版 kuaid 不认（还没连上的进了页再说）
                live && (app.live_conn(key)).is_none_or(|conn| conn.can(CAP_WORKTREE)),
            )
        };
        let count = repos.as_ref().map_or(0, Vec::len);
        // 按工作区筛：全部、某个工作区里的、哪个工作区都不在的
        let filter = match filtered {
            true => self.filter_now(key, cx),
            false => String::new(),
        };
        // 看着某个工作区时，新加的仓库也放进去
        let into = (!matches!(filter.as_str(), "" | UNBOUND))
            .then(|| fr_ui::machines::WorkspaceKey::new(key, &filter));
        // 一个仓库都没有时下面是「下一步」三张卡片，同样的三个按钮不再放在页头
        let buttons = !(repos.is_some() && count == 0 && !jump_only);
        let buttons = buttons.then(|| self.repo_buttons(key, live, into, cx));
        // 没连上时不知道有几个仓库：不写个数（写 0 像是真的没有）
        let note: SharedString = match live && count > 0 {
            true => tf!("{n} 个仓库", n = count).into(),
            false => SharedString::default(),
        };
        let Some(repos) = repos else {
            let blank = self.render_offline(key, connecting, cx);
            return (note, buttons, blank);
        };
        // 一个仓库都没有（刚连上的主机、刚装好的 Kuai）：下一步的三张卡片，主机上的再列出主目录下
        // 找到的仓库。只用作跳板机的照旧一句话
        if count == 0 && !jump_only {
            return (note, buttons, self.render_first_steps(key, cx));
        }
        let (repos, counts) = {
            let app = self.app.read(cx);
            let workspaces = app.workspaces_on(key).unwrap_or_default();
            let bound = |entry: &RepoEntry| workspaces.iter().any(|(ws, ..)| holds(app, ws, entry));
            let unbound = repos.iter().filter(|entry| !bound(entry)).count();
            let chosen = fr_ui::machines::WorkspaceKey::new(key, &filter);
            let repos: Vec<RepoEntry> = repos
                .into_iter()
                .filter(|entry| match filter.as_str() {
                    "" => true,
                    UNBOUND => !bound(entry),
                    _ => holds(app, &chosen, entry),
                })
                .collect();
            (repos, (count, unbound))
        };
        let filters =
            (filtered && live && count > 0).then(|| self.render_filters(key, &filter, counts, cx));
        let this = cx.entity().downgrade();
        let menu_app = self.app.clone();
        let menu: MenuFor = Rc::new(
            move |menu: PopupMenu, entry: RepoEntry, sub: bool, window, cx| {
                let at = |this: &WeakEntity<ManagerView>| (this.clone(), entry.clone());
                let (open, rename, remove, term) = (at(&this), at(&this), at(&this), at(&this));
                let path = entry.path.clone();
                let menu = menu.item(PopupMenuItem::new(tr("打开")).on_click(move |_, _, cx| {
                    open.0
                        .update(cx, |_, cx| cx.emit(ManagerEvent::Open(open.1.clone())))
                        .ok();
                }));
                // 新建终端（和工作区页、会话页的仓库右键一样）：到会话页显示
                let place = menu_app.read(cx).repo_name(&entry);
                let machine = fr_ui::machines::machine_of(&entry).to_string();
                let on_start: fr_ui::presets::OnStart = Rc::new(move |start, _, cx| {
                    let entry = term.1.clone();
                    term.0
                        .update(cx, |_, cx| {
                            cx.emit(ManagerEvent::RunInTerminal(entry, start))
                        })
                        .ok();
                });
                let menu = menu.submenu(
                    tr("新建终端"),
                    window,
                    cx,
                    fr_ui::presets::menu_builder(machine, place, on_start),
                );
                // 不在任何工作区里是「添加到工作区 ▸」；在的话是「打开工作区」，后面跟「添加到其他工作区 ▸」
                let add = fr_ui::ws_links::plain_add(&menu_app);
                let menu = fr_ui::ws_links::context_items(
                    menu, &menu_app, &entry, None, true, &add, window, cx,
                );
                let trees = at(&this);
                let menu = menu
                    .separator()
                    .item(
                        PopupMenuItem::new(tr("工作树设置"))
                            .disabled(!trees_ok)
                            .on_click(move |_, window, cx| {
                                trees
                                    .0
                                    .update(cx, |this, cx| {
                                        this.open_worktrees(trees.1.clone(), window, cx)
                                    })
                                    .ok();
                            }),
                    )
                    .item(
                        PopupMenuItem::new(tr("重命名…"))
                            .disabled(!writable)
                            .on_click(move |_, _, cx| {
                                rename
                                    .0
                                    .update(cx, |_, cx| {
                                        cx.emit(ManagerEvent::Rename(rename.1.clone()))
                                    })
                                    .ok();
                            }),
                    )
                    .item(
                        PopupMenuItem::new(tr("复制仓库路径")).on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                        }),
                    );
                if sub {
                    return menu;
                }
                // 映射到本机只对直接连的服务器
                let menu = match &entry.server {
                    Some(server) if fr_ui::machines::split_relay(server).is_none() => {
                        let path = entry.path.clone();
                        fr_ui::mapping::menu_items(menu, &menu_app, server, &path, true, &path, cx)
                    }
                    _ => menu,
                };
                menu.separator().item(
                    PopupMenuItem::new(tr("从列表中移除…"))
                        .disabled(!writable)
                        .on_click(move |_, window, cx| {
                            remove
                                .0
                                .update(cx, |this, cx| {
                                    this.confirm_remove(remove.1.clone(), window, cx)
                                })
                                .ok();
                        }),
                )
            },
        );
        let handlers: Handlers<Self> = Handlers {
            open: Rc::new(|_, entry, _, cx| cx.emit(ManagerEvent::Open(entry))),
            fold: Rc::new(|this, entry, _, cx| this.toggle_subs(entry, cx)),
            terms: Rc::new(|_, entry, _, cx| cx.emit(ManagerEvent::Terminals(entry))),
            menu,
        };
        let blocks: Vec<Block> = (repos.iter())
            .map(|entry| {
                let (app, scan, board) =
                    (self.app.read(cx), self.scan.read(cx), self.board.read(cx));
                let scanned = scan.get(entry).cloned();
                // 映射到了本机的：写本机的路径
                let local = (entry.server.as_deref())
                    .and_then(|server| app.local_path(server, &entry.path));
                Block {
                    entry: entry.clone(),
                    name: app.repo_name(entry),
                    sub_names: fr_git::repo_rows::sub_names(app, entry, scanned.as_ref()),
                    scanned,
                    loading: scan.pending(entry),
                    offline: !live,
                    folded: !app.settings.unfolded_subs.contains(entry),
                    terms: terminal_summary(board, entry),
                    local,
                    spaces: self.repo_spaces(entry, cx),
                }
            })
            .collect();
        let columns = Columns::for_blocks(&blocks, compact);
        let mut rows: Vec<AnyElement> = (blocks.into_iter().enumerate())
            .map(|(ix, block)| render_block(ix, block, columns, &handlers, cx))
            .collect();
        if rows.is_empty() {
            let said = match count {
                0 => tr("仅用作跳板机，暂无仓库。"),
                _ => tr("没有匹配的仓库"),
            };
            rows.push(prefs::nothing(said, cx));
        }
        let body = v_flex()
            .w_full()
            .children(filters)
            .child(prefs::list(rows, cx))
            .into_any_element();
        (note, buttons, body)
    }

    /// 占满右边的一页：页头、下面自己滚的一列。
    fn sheet(
        &self,
        id: &'static str,
        head: impl IntoElement,
        width: f32,
        body: impl IntoIterator<Item = AnyElement>,
    ) -> AnyElement {
        prefs::page(id, head, width, Some(&self.scroll), body).into_any_element()
    }

    /// 开着主机 `host` 上某个仓库的工作树设置：盖住仓库列表。
    fn worktrees_on(&self, host: &str, cx: &App) -> Option<AnyElement> {
        let (page, _) = self.worktrees.as_ref()?;
        let on = fr_ui::machines::machine_of(page.read(cx).entry()) == host;
        on.then(|| page.clone().into_any_element())
    }

    /// 经这台连的别的主机：一页看完（连接情况、常驻进程、仓库）。
    fn render_relay(
        &mut self,
        key: &str,
        compact: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(page) = self.worktrees_on(key, cx) {
            return page;
        }
        let (head, failure) = self.render_head(key, cx);
        let mut parts: Vec<AnyElement> = Vec::new();
        if let Some(notice) = failure {
            let notice = self.render_notice(key, notice, cx);
            parts.push(notice);
            // 它的连接设置保存在转接的那台上
            if let Some((via, _)) = fr_ui::machines::split_relay(key) {
                let via = self.app.read(cx).machine_name(via);
                let tip = tf!("请在 {via} 上修改连接设置。", via = via);
                parts.push(prefs::lead(tip, cx).mt(px(10.)).into_any_element());
            }
        }
        if let Some(daemon) = self.render_daemon(key, window, cx) {
            let title = trc("标题", "常驻进程");
            parts.push(prefs::heading(title, cx).into_any_element());
            parts.push(daemon);
        }
        let (note, buttons, body) = self.render_repos(key, compact, false, cx);
        parts.push(
            prefs::heading(trc("列表", "仓库"), cx)
                .mb(px(6.))
                .child(note)
                .child(div().flex_1())
                .children(buttons)
                .into_any_element(),
        );
        parts.push(body);
        self.sheet("server-relay", head, prefs::WIDE, parts)
    }

    /// 「常驻进程」：在运行多久、开机时启动、代理、重启（定时任务要它在）；没连着、太旧的没有。
    fn render_daemon(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let proxy = self.proxy_field(key, window, cx);
        let proxy = proxy.map(|field| field.into_any_element());
        fr_tasks::tasks::daemon::render(&self.app, key, proxy, window, cx)
    }

    /// 右边：这台主机的 `section` 那一项。
    fn render_section(
        &mut self,
        section: Section,
        host: &str,
        compact: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let none = || div();
        match section {
            Section::Overview => self.overview_page(host, window, cx).into_any_element(),
            Section::Programs => self.programs_page(host, cx).into_any_element(),
            Section::Notify => self.notify_page(host, cx).into_any_element(),
            Section::Web => self.web_page(host, window, cx).into_any_element(),
            Section::Plugins => match self.plugins_page(host, cx) {
                Some(page) => page.into_any_element(),
                None => self.offline_page(trc("列表", "插件"), cx),
            },
            Section::Mcp => match self.mcp_page(host, cx) {
                Some(page) => page.into_any_element(),
                None => self.offline_page("MCP", cx),
            },
            Section::Skills => match self.skills_page(host, cx) {
                Some(page) => page.into_any_element(),
                None => self.offline_page(tr("技能"), cx),
            },
            Section::Memory => match self.memory_page(&self.host_key(cx), cx) {
                Some(page) => page.into_any_element(),
                None => self.offline_page(tr("记忆"), cx),
            },
            Section::Sources => match self.sources_page(host, cx) {
                Some(page) => page.into_any_element(),
                None => self.offline_page(trc("列表", "来源"), cx),
            },
            Section::Forges => match self.forges_page(host, cx) {
                Some(page) => page.into_any_element(),
                None => self.offline_page(tr("托管平台"), cx),
            },
            Section::Hosts => self.hosts_page(host, cx).into_any_element(),
            Section::Conn if host == LOCAL => {
                let code = self.host_code(host, cx);
                let page = self.own.get_or_insert_with(|| {
                    let app = self.app.clone();
                    cx.new(|cx| crate::own_conn::OwnConn::new(app, code, window, cx))
                });
                page.clone().into_any_element()
            }
            Section::Conn => {
                // 表单在左（和添加主机页是同一张），状态在右；窄了状态排到下面
                let form = self.conn_form(host, cx);
                let card = self.render_conn_card(host, cx);
                let code = self.host_code(host, cx);
                let form = v_flex().gap(px(14.)).children(form).child(code);
                let title = trc("标题", "连接");
                let scroll = Some(&self.scroll);
                lay::form_page("server-main", title, none(), form, card, scroll, cx)
                    .into_any_element()
            }
            Section::Daemon => {
                let head = lay::page_head(
                    trc("标题", "常驻进程"),
                    tr("kuaid · 管理终端和定时任务"),
                    none(),
                    cx,
                );
                match self.render_daemon(host, window, cx) {
                    Some(daemon) => self.sheet("server-main", head, prefs::NARROW, [daemon]),
                    None => self.offline_page(trc("标题", "常驻进程"), cx),
                }
            }
            Section::Repos => {
                if let Some(page) = self.worktrees_on(host, cx) {
                    return page;
                }
                let (note, buttons, body) = self.render_repos(host, compact, true, cx);
                let buttons = h_flex().flex_none().children(buttons);
                let head = lay::page_head(trc("列表", "仓库"), note, buttons, cx);
                self.sheet("server-main", head, prefs::WIDE, [body])
            }
            Section::Presets => {
                let note = fr_ui::presets::host_note(&self.app, host, cx);
                let head = lay::page_head(tr("预设"), note, none(), cx);
                let presets = fr_ui::presets::host_section(&self.app, host, cx);
                let loaded = self.app.read(cx).machine(host).is_some();
                let skill = loaded.then(|| self.skill_card(host, cx)).flatten();
                let skill = skill.map(|card| card.into_any_element());
                let parts = std::iter::once(presets).chain(skill);
                self.sheet("server-main", head, prefs::WIDE, parts)
            }
            Section::Maps => {
                let Some(server) = self.app.read(cx).server(host).cloned() else {
                    return none().into_any_element();
                };
                let add = fr_ui::mapping::add_button(&self.app, &server);
                let head = lay::page_head(tr("目录映射"), "", add, cx);
                let body = fr_ui::mapping::section(&self.app, &server, cx);
                self.sheet("server-main", head, prefs::WIDE, [body])
            }
        }
    }

    /// 没连着、那一项又还没读过的。
    fn offline_page(&self, title: &'static str, cx: &App) -> AnyElement {
        let head = lay::page_head(title, "", div(), cx);
        let said = prefs::lead(tr("主机未连接"), cx).into_any_element();
        self.sheet("server-main", head, prefs::NARROW, [said])
    }
}

impl Render for ManagerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(page) = &self.adding {
            return page.clone().into_any_element();
        }
        let background = cx.theme().background;
        let viewport = window.viewport_size().width.as_f32();
        let width = fr_ui::side_split::sidebar_open(&self.app.read(cx).settings.layout, viewport);
        let selected = self.selected(cx);
        let host = self.host_key(cx);
        let side = self.render_side(&selected, width, cx);
        let compact = viewport < fr_git::repo_rows::COMPACT_BELOW;
        let main = match selected == host {
            true => {
                let section = self.shown_section(&host, cx);
                self.render_section(section, &host, compact, window, cx)
            }
            false => self.render_relay(&selected, compact, window, cx),
        };
        h_flex()
            .size_full()
            .bg(background)
            // 拖左边那一栏的分隔条，见 side_split
            .on_drag_move(cx.listener(
                |this, event: &DragMoveEvent<fr_ui::side_split::DragSide>, window, cx| {
                    fr_ui::side_split::drag(&this.app, event, window, cx);
                    cx.notify();
                },
            ))
            .child(side)
            .child(div().flex_1().min_w_0().h_full().child(main))
            .into_any_element()
    }
}
