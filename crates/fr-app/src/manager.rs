//! 服务器页（标题栏上的「服务器」）：左边是本机和各台服务器，右边是选中那台的状态和它上面的仓库。
//!
//! 左边一行写连没连上、几个仓库；连着的服务器上配置的服务器（经由它连接）缩进挂在它下面，
//! 本机也直接配置了的不重复列。最下面「添加服务器…」。
//! 右边顶上是名字、状态（kuaid、git 的版本、延迟，「N 个工作区」点了到工作区页看那台的）、登录信息，
//! 「连接」「编辑…」和 ⋯（映射目录到本机、移除）。下面是这台上的仓库：克隆、打开仓库（本机是添加本机
//! 仓库）；每行写分支、改动数、在哪些工作区里（只显示）、已打开、终端个数，悬停出改显示名称、映射到
//! 本机、从列表中移除。子仓库默认收着（列的是整台的仓库，全展开太长）。点仓库只开标签页，不碰工作区。
//! 行的样子和工作区页一样，见 `repo_rows`。设计见 `docs/design/server-workspace/`（第二版）。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use fr_core::i18n::{tr, trc};
use fr_core::tf;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::radio::Radio;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app_state::{AppState, ConnStatus};
use crate::browser::{BrowserEvent, RemoteBrowser};
use crate::clone::{CloneEvent, CloneView};
use crate::machines::LOCAL;
use crate::new_project::{NewProjectEvent, NewProjectView};
use crate::repo_rows::{Block, Columns, Handlers, MenuFor, render_block};
use crate::repo_scan::RepoScan;
use crate::secrets::Saved;
use crate::settings::{Auth, RepoEntry, Server, Target};
use crate::term_board::TermBoard;
use crate::ui;

/// 左边顶上那一条的高度（和工作区页、会话页一样）
const HEAD_HEIGHT: f32 = 52.;

pub enum ManagerEvent {
    /// 在标签页中打开（只开标签页，不放进哪个工作区）
    Open(RepoEntry),
    /// 给这个仓库改名（对话框由主窗口开）
    Rename(RepoEntry),
    /// 新加了一台主机：窗口换到它
    HostAdded(String),
    /// 添加主机页关了（不加了，或者加好了在别的窗口看）：回到来的那一页
    AddClosed,
    /// 到会话页看这个仓库的终端（点了仓库那一行的终端个数）
    Terminals(RepoEntry),
    /// 在这个仓库里新开一个终端，运行选的这个（None 是只开 shell），到会话页显示
    RunInTerminal(RepoEntry, Option<crate::presets::Start>),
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
    /// 仓库列表按工作区筛：空的是全部，`-` 是未加入工作区的，别的是工作区的 id
    filter: String,
    /// 左边选了经这台主机连的另一台（「经此主机连接」下面的）：右边看它
    selected: Option<String>,
    /// 这一页显示着
    visible: bool,
    /// 自己（菜单里的事要回到这里做）
    me: WeakEntity<Self>,
    /// 添加主机页开着（见 `host_add`）：盖住这一页，加完、取消了才回来
    adding: Option<Entity<crate::host_add::HostAdd>>,
    /// 主机主目录下找到的仓库（连上、列表还空着时找一次，见 [`Self::discover`]）
    discovered: std::collections::HashMap<String, Discovered>,
    _subscriptions: Vec<Subscription>,
}

/// 添加仓库的三种办法（仓库那一行末尾的「+」）。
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
    Repos,
    Conn,
    Daemon,
    Maps,
}

/// 未加入工作区的仓库在筛选里记成这个。
const UNBOUND: &str = "-";

/// 一个仓库的终端：几个还在的，和最要紧的那个的状态（待查看比运行中要紧，运行中比静默、空闲要紧；
/// 离开期间有更新的算待查看）。
pub(crate) fn terminal_summary(
    board: &TermBoard,
    entry: &RepoEntry,
) -> Option<(usize, crate::term_board::TermState)> {
    use crate::term_board::TermState;
    let rows = board.terms_of(entry)?;
    let alive: Vec<_> = rows.iter().filter(|row| row.alive).collect();
    let rank = |state: TermState| match state {
        TermState::Waiting => 0,
        TermState::Running => 1,
        TermState::Quiet => 2,
        TermState::Idle => 3,
        TermState::Unknown => 4,
    };
    let state = |row: &&crate::term_board::Row| match row.wants_look() {
        true => TermState::Waiting,
        false => row.state,
    };
    let worst = alive.iter().map(state).min_by_key(|s| rank(*s))?;
    Some((alive.len(), worst))
}

/// 工作区 `key` 里有没有这个仓库。
fn holds(app: &AppState, key: &crate::machines::WorkspaceKey, entry: &RepoEntry) -> bool {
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
            section: Section::Repos,
            filter: String::new(),
            selected: None,
            visible: false,
            me: cx.weak_entity(),
            adding: None,
            discovered: std::collections::HashMap::new(),
            _subscriptions: subscriptions,
        }
    }

    /// 在主机主目录下找仓库（列表还空着时找一次，结果留着）。找法同子仓库总览（`fs_repos`）：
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
                                .map(|rel| crate::clone::join(&home, rel, false))
                                .collect(),
                        ),
                        truncated: found.truncated,
                        failed: false,
                    },
                    Err(err) => {
                        log::warn!("在 {key} 的主目录下找仓库失败：{err:#}");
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
        cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
            NewProjectEvent::Done(entry) => {
                window.close_dialog(cx);
                this.add_and_open(vec![entry.clone()], cx);
            }
        })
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

    /// 新加的仓库：进它所在那台电脑的列表，各开一个标签页，按给的先后，最后一个是选中的。
    fn add_and_open(&mut self, entries: Vec<RepoEntry>, cx: &mut Context<Self>) {
        for entry in entries {
            self.app
                .update(cx, |app, cx| app.add_repo(entry.clone(), cx));
            self.open(entry, cx);
        }
    }

    /// 「添加主机…」、欢迎页的「连接远程主机」：这一页换成添加主机页（见 `host_add`）。
    pub fn add_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::host_add::{HostAdd, HostAddEvent};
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

    /// 不看添加主机页了（要看这台主机自己的那几项）。填了一半的不留；已经存下的那台留着。
    pub fn stop_adding(&mut self, cx: &mut Context<Self>) {
        if self.adding.take().is_some() {
            cx.notify();
        }
    }

    /// 欢迎页「在本机开始」的「打开仓库…」：选本机的目录（同「添加本机仓库…」）。
    pub fn open_local(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add_local(window, cx);
    }

    /// 欢迎页「在本机开始」的「新建项目…」：在本机新建文件夹、初始化成仓库（同本机那一页的「新建项目…」）。
    pub fn new_local_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_project_dialog(None, window, cx);
    }

    /// 欢迎页「在本机开始」的「克隆…」：克隆到本机（同本机那一页的「克隆…」）。
    pub fn clone_local(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clone_dialog(None, window, cx);
    }

    /// 选本机的目录，可以一次选几个；在仓库中就找到仓库根目录加进列表。
    /// 只选了一个、又不是仓库时问是否初始化；选了几个时不是仓库的不逐个问（见 `open_dir::open_dirs`）。
    fn add_local(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
            this.update_in(cx, |this, window, cx| {
                let app = this.app.clone();
                crate::open_dir::open_dirs(
                    &app,
                    None,
                    dirs,
                    window,
                    cx,
                    |this: &mut Self, entries, _, cx| this.add_and_open(entries, cx),
                );
            })
            .ok();
        })
        .detach();
    }

    /// 添加服务器；`edit` 有值时是改一台已有的：id 和它名下登记的仓库都留着。
    ///
    /// 主机、端口、用户名分开填，存的时候拼成 ssh 的目标；登录方式选密钥或密码。
    /// 填了的密码、私钥口令存进系统的凭据管理器（见 `secrets`），不进设置文件。
    ///
    /// 「测试连接」拿表单里现在填的打开诊断对话框（[`crate::diagnose::Diagnose::open_form`]）：
    /// 逐步登录一次，不保存，不装、不启动 kuaid。
    fn server_dialog(&mut self, edit: Option<Server>, window: &mut Window, cx: &mut Context<Self>) {
        let editing = edit.is_some();
        let me = cx.entity().downgrade();
        let old = edit.unwrap_or_default();
        let target = Target::parse(&old.destination);
        // 这台服务器存着的密码或口令（是哪一种，看它原来的登录方式）
        let saved = match editing {
            true => crate::secrets::saved_for(&old),
            false => Saved::Absent,
        };
        // 存着、连接时在用：提示「已保存」，可以点「清除」
        let had_secret = saved == Saved::Usable;
        let old_auth = old.auth;
        let secret_hint = move |auth: Auth| {
            if had_secret && auth == old_auth {
                tr("留空保留原值")
            } else {
                tr("留空则在连接时输入")
            }
        };
        let mut input = |value: &str, placeholder: SharedString, masked: bool| {
            let state = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .masked(masked)
            });
            if !value.is_empty() {
                state.update(cx, |state, cx| {
                    state.set_value(value.to_string(), window, cx)
                });
            }
            state
        };
        let host = input(
            &target.host,
            tr("主机名、IP 或 ~/.ssh/config 中的别名").into(),
            false,
        );
        let port = input(&target.port, "22".into(), false);
        // 留空时 ssh 用本机的用户名（~/.ssh/config 里给了的除外）：写出来是谁，免得拿本机的
        // 用户名去登录 VPS 还不知道
        let local_user = fr_core::ssh::local_user();
        let user_hint: SharedString = match local_user.is_empty() {
            true => tr("留空则使用 ssh 默认值").into(),
            false => tf!("留空使用本机用户名 {user}", user = local_user).into(),
        };
        let user = input(&target.user, user_hint, false);
        // ~/.ssh/config 里配好的主机：主机地址一栏可以直接选（U08）
        let config_hosts: Rc<Vec<String>> = Rc::new(fr_core::ssh::user_config_hosts());
        let key = input(
            old.identity_file.as_deref().unwrap_or_default(),
            tr("留空则使用默认密钥和 ssh-agent").into(),
            false,
        );
        let passphrase = input("", secret_hint(Auth::Key).into(), true);
        let password = input("", secret_hint(Auth::Password).into(), true);
        // 提示起个名字（几台 VPS 都显示成 IP 时分不清）。框只有 190 宽，写短；留空用的是主机地址，
        // 原来写「默认使用主机名」不对
        let name = input(&old.name, tr("例如 生产服务器").into(), false);
        let start_dir = input(
            old.start_dir.as_deref().unwrap_or_default(),
            tr("留空则为主目录").into(),
            false,
        );
        // 能选作跳板机的：别的已配置的服务器，而且不经这台连接（不然绕圈）。
        // 每项是 id、名字、ssh 目标、从本机到它要经过的跳板机的名字
        let candidates: Rc<Vec<JumpChoice>> = {
            let settings = &self.app.read(cx).settings;
            Rc::new(
                settings
                    .servers
                    .iter()
                    .filter(|server| settings.can_jump(&old.id, &server.id))
                    .map(|server| JumpChoice {
                        id: server.id.clone(),
                        name: server.name.clone().into(),
                        destination: server.destination.clone().into(),
                        via: settings
                            .route(&server.id)
                            .iter()
                            .map(|jump| jump.name.clone().into())
                            .collect(),
                    })
                    .collect(),
            )
        };
        let jump: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(
            old.jump
                .clone()
                .filter(|id| candidates.iter().any(|choice| choice.id == *id)),
        ));
        if jump.borrow().is_some() {
            host.update(cx, |state, cx| {
                state.set_placeholder(tr(HOST_VIA_JUMP), window, cx)
            });
        }

        let app = self.app.clone();
        let view = cx.entity().downgrade();
        let first_build = Cell::new(true);
        let auth = Rc::new(Cell::new(old.auth));
        let forward_agent = Rc::new(Cell::new(old.forward_agent));
        // 新加的默认勾着
        let auto_connect = Rc::new(Cell::new(!old.manual_connect));
        // 「高级选项」（跳板机、初始目录、转发 ssh-agent、启动时自动连接）平时收着；改一台这几项
        // 不是默认值的主机时展开着，免得看不到它设了什么（`docs/design/sandbox-1126/` 第 4 题方向 A）
        let advanced = Rc::new(Cell::new(
            editing
                && (jump.borrow().is_some()
                    || old.start_dir.as_deref().is_some_and(|dir| !dir.is_empty())
                    || old.forward_agent
                    || old.manual_connect),
        ));
        // 点了「清除」：存着的密码、口令不要了
        let forget = Rc::new(Cell::new(false));
        // 没填对时的提示，显示在对话框里
        let problem: Rc<RefCell<Option<SharedString>>> = Rc::default();
        window.open_dialog(cx, move |dialog, window, cx| {
            if first_build.replace(false) {
                host.focus_handle(cx).focus(window, cx);
            }
            let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
            // 把表单里填的读成一台服务器，连同这次填的密码或口令；没填对就是该提示的那句话
            let collect = {
                let (host, port, user, key) =
                    (host.clone(), port.clone(), user.clone(), key.clone());
                let (passphrase, password, name) =
                    (passphrase.clone(), password.clone(), name.clone());
                let start_dir = start_dir.clone();
                let (auth, forward_agent) = (auth.clone(), forward_agent.clone());
                let (auto_connect, jump, id) = (auto_connect.clone(), jump.clone(), old.id.clone());
                move |cx: &App| -> Result<(Server, String), &'static str> {
                    let read = |input: &Entity<InputState>| input.read(cx).value().to_string();
                    let (host, user, port) = (read(&host), read(&user), read(&port));
                    let (key, name) = (read(&key), read(&name));
                    let start_dir = read(&start_dir);
                    let auth = auth.get();
                    // 密码原样用，不去掉两头的空格
                    let secret = match auth {
                        Auth::Key => read(&passphrase),
                        Auth::Password => read(&password),
                    };
                    // 主机那一格里贴进整个 user@host:端口 的也认；单独填了的用户名、端口优先。
                    // 解释不了的部分不悄悄丢掉，让用户改
                    if !host.trim().is_empty() && !Target::well_formed(&host) {
                        return Err(tr("主机地址格式不正确"));
                    }
                    let mut target = Target::parse(&host);
                    if !user.trim().is_empty() {
                        target.user = user.trim().to_string();
                    }
                    if !port.trim().is_empty() {
                        target.port = port.trim().to_string();
                    }
                    if target.host.is_empty() {
                        return Err(tr("请填写主机"));
                    }
                    if !target.port.is_empty() && !target.port_ok() {
                        return Err(tr("端口须为 1～65535 的整数"));
                    }
                    let key = key.trim();
                    if auth == Auth::Key && !key.is_empty() {
                        if key.to_lowercase().ends_with(".pub") {
                            return Err(tr("请选择无 .pub 后缀的私钥文件"));
                        }
                        // ~ 开头的由 ssh 自己展开，这里不查
                        if !key.starts_with('~') && !std::path::Path::new(key).is_file() {
                            return Err(tr("未找到私钥文件"));
                        }
                    }
                    let mut label = name.trim().to_string();
                    if label.is_empty() {
                        label = target.host.clone();
                    }
                    let server = Server {
                        id: id.clone(),
                        name: label,
                        destination: target.compose(),
                        forward_agent: forward_agent.get(),
                        auth,
                        // 换成密码登录时填过的私钥文件留着，换回来还在
                        identity_file: (!key.is_empty()).then(|| key.to_string()),
                        jump: jump.borrow().clone(),
                        start_dir: Some(start_dir.trim().to_string()).filter(|dir| !dir.is_empty()),
                        // 上次打开的目录留不留由 `update_server` 定
                        last_dir: None,
                        // 映射、它是哪台电脑不在这张表单里，`update_server` 留着原来的
                        mappings: Vec::new(),
                        manual_connect: !auto_connect.get(),
                        // 停用不在这张表单里，`update_server` 留着原来的
                        disabled: false,
                        machine: None,
                    };
                    Ok((server, secret))
                }
            };
            let submit = {
                let (collect, app) = (collect.clone(), app.clone());
                let (forget, problem, old) = (forget.clone(), problem.clone(), old.clone());
                let me = me.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    let (server, secret) = match collect(cx) {
                        Ok(read) => read,
                        Err(message) => {
                            *problem.borrow_mut() = Some(message.into());
                            window.refresh();
                            return;
                        }
                    };
                    let auth = server.auth;
                    // 存着的密码、口令：填了新的就换；没填、登录方式没变、也没点清除，就留着（钥匙圈锁着
                    // 读不出来的也留着）。密码只对原来的地址作数，口令只对原来的私钥文件作数：改了就不留，
                    // 不然旧密码会自动交给新地址；存着的对不上现在这种登录的（见 secrets::binding）也删掉
                    let bound = same_secret_binding(&old, &server);
                    let keep = matches!(saved, Saved::Usable | Saved::Unknown)
                        && auth == old.auth
                        && bound
                        && !forget.get();
                    let secret_changed = !secret.is_empty() || (had_secret && !keep);
                    let unbound = had_secret && secret.is_empty() && auth == old.auth && !bound;
                    let job = if !secret.is_empty() {
                        SecretJob::Save(secret)
                    } else if forget.get() {
                        SecretJob::Forget
                    } else if saved != Saved::Absent && !keep {
                        SecretJob::Drop
                    } else {
                        SecretJob::Keep
                    };
                    let mut stored = server.clone();
                    window.close_dialog(cx);
                    let (id, reconnect) = app.update(cx, |app, cx| {
                        if editing {
                            let id = server.id.clone();
                            (id, app.update_server(server, secret_changed, cx))
                        } else {
                            (app.add_server(server, cx), true)
                        }
                    });
                    stored.id = id.clone();
                    // 新加的：窗口换到它（连上以后是它的下一步、主目录下找到的仓库）
                    if !editing {
                        me.update(cx, |_, cx| cx.emit(ManagerEvent::HostAdded(id.clone())))
                            .ok();
                    }
                    // 存、删可能要等（Linux 上钥匙圈锁着、还没有时弹系统的框等用户），放到后台做，不卡
                    // 界面；做完再连，连接时要读存着的
                    let done = cx.background_executor().spawn(async move { job.run(&stored) });
                    let (app, forgot) = (app.clone(), forget.get());
                    window
                        .spawn(cx, async move |cx| {
                            let done = done.await;
                            cx.update(|window, cx| {
                                match done {
                                    Err(text) => {
                                        window.push_notification(Notification::error(text).autohide(false), cx)
                                    }
                                    Ok(()) if unbound && !forgot => {
                                        let text = match auth {
                                            Auth::Password => tr("地址已修改，保存的密码已清除。"),
                                            Auth::Key => tr("私钥文件已修改，保存的口令已清除。"),
                                        };
                                        window.push_notification(Notification::info(text), cx);
                                    }
                                    Ok(()) => {}
                                }
                                if reconnect {
                                    // 马上开始连接，结果显示在列表上
                                    app.update(cx, |app, cx| drop(app.connect(&id, cx)));
                                    if editing {
                                        window.push_notification(
                                            Notification::info(tr(
                                                "重新打开仓库后，新设置生效。",
                                            )),
                                            cx,
                                        );
                                    }
                                }
                            })
                            .ok();
                        })
                        .detach();
                }
            };
            // 测试连接：拿表单里现在填的打开诊断对话框，逐步登录一次，不保存。密码、口令用这次填的；
            // 没填、存着的又还作数就用存着的；都没有就照常弹窗问。跳板机照它们自己存着的设置登录
            let run_test = {
                let (collect, app, forget) = (collect.clone(), app.clone(), forget.clone());
                let old = old.clone();
                let problem = problem.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    let (server, secret) = match collect(cx) {
                        Ok(read) => read,
                        Err(message) => {
                            *problem.borrow_mut() = Some(message.into());
                            window.refresh();
                            return;
                        }
                    };
                    *problem.borrow_mut() = None;
                    let bound = same_secret_binding(&old, &server);
                    let keep = had_secret && server.auth == old_auth && bound && !forget.get();
                    let mut options = crate::app_state::connect_options(&server);
                    options.forward_agent = false;
                    options.secret = match secret.is_empty() {
                        false => Some(secret),
                        true => options.secret.filter(|_| keep),
                    };
                    // 依次经过的跳板机：连接选项，和对话框里显示的名字、地址
                    let jumps: Vec<(String, String)> = {
                        let settings = &app.read(cx).settings;
                        let last = server.jump.as_deref().and_then(|id| settings.server(id));
                        let before = last.map(|jump| settings.route(&jump.id));
                        let route: Vec<&Server> = before.into_iter().flatten().chain(last).collect();
                        options.jumps = route
                            .iter()
                            .map(|jump| crate::app_state::jump_options(jump))
                            .collect();
                        route
                            .iter()
                            .map(|jump| (jump.name.clone(), jump.destination.clone()))
                            .collect()
                    };
                    window.refresh();
                    crate::diagnose::Diagnose::open_form(
                        app.clone(),
                        &server,
                        jumps,
                        options,
                        window,
                        cx,
                    );
                }
            };
            let auth_now = auth.get();
            let pick_auth = |to: Auth| {
                let auth = auth.clone();
                move |_: &bool, window: &mut Window, _: &mut App| {
                    auth.set(to);
                    window.refresh();
                }
            };
            let browse = {
                let (view, key) = (view.clone(), key.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    view.update(cx, |this, cx| this.pick_key_file(key.clone(), window, cx))
                        .ok();
                }
            };
            // 密码、口令那一格；存着的可以点「清除」
            let secret_field = |label: &'static str, input: &Entity<InputState>| {
                let shown = had_secret && auth_now == old_auth && !forget.get();
                let clear = shown.then(|| {
                    let (forget, input) = (forget.clone(), input.clone());
                    Button::new("forget-secret")
                        .ghost()
                        .xsmall()
                        .label(tr("清除"))
                        .on_click(move |_, window, cx| {
                            forget.set(true);
                            input.update(cx, |state, cx| {
                                state.set_placeholder(tr("留空则在连接时输入"), window, cx)
                            });
                            window.refresh();
                        })
                        .into_any_element()
                });
                field_with(label, clear, Input::new(input).mask_toggle())
            };
            let jump_now = jump.borrow().clone();
            let chosen = jump_now
                .as_deref()
                .and_then(|id| candidates.iter().find(|choice| choice.id == id))
                .cloned();
            // 选一台：记下来，主机那一格的提示跟着换
            let pick_jump = {
                let (jump, host) = (jump.clone(), host.clone());
                move |to: Option<String>| {
                    let (jump, host) = (jump.clone(), host.clone());
                    move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    let hint = if to.is_some() {
                        tr(HOST_VIA_JUMP)
                    } else {
                        tr("主机名、IP 或 ~/.ssh/config 中的别名")
                    };
                        host.update(cx, |state, cx| state.set_placeholder(hint, window, cx));
                        *jump.borrow_mut() = to.clone();
                        window.refresh();
                    }
                }
            };
            let jump_field = {
                let candidates = candidates.clone();
                let pick_jump = pick_jump.clone();
                let jump_now = jump_now.clone();
                let shown = match &chosen {
                    Some(choice) => h_flex()
                        .gap_2()
                        .min_w_0()
                        .child(div().flex_none().child(choice.name.clone()))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_family(crate::fonts::mono())
                                .text_xs()
                                .text_color(muted)
                                .child(choice.destination.clone()),
                        ),
                    None => h_flex()
                        .gap_2()
                        .child(tr("不使用"))
                        .child(div().text_xs().text_color(muted).child(tr("直接连接"))),
                };
                field(
                    tr("跳板机"),
                    Button::new("jump")
                        .outline()
                        .w_full()
                        .child(shown)
                        .dropdown_caret(true)
                        .dropdown_menu(move |menu, _, cx| {
                            let muted = cx.theme().muted_foreground;
                            let mut menu = menu.min_w(px(512.)).item(
                                PopupMenuItem::new(tr("直接连接"))
                                    .checked(jump_now.is_none())
                                    .on_click(pick_jump(None)),
                            );
                            if candidates.is_empty() {
                                return menu.separator().label(tr("暂无可选主机"));
                            }
                            menu = menu.separator().label(tr("已配置主机"));
                            for choice in candidates.iter() {
                                let (name, destination) =
                                    (choice.name.clone(), choice.destination.clone());
                                menu = menu.item(
                                    PopupMenuItem::element(move |_, _| {
                                        h_flex()
                                            .gap_3()
                                            .child(name.clone())
                                            .child(
                                                div()
                                                    .font_family(crate::fonts::mono())
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child(destination.clone()),
                                            )
                                    })
                                    .checked(jump_now.as_deref() == Some(&choice.id))
                                    .on_click(pick_jump(Some(choice.id.clone()))),
                                );
                            }
                            menu
                        }),
                )
            };
            // 选了跳板机：把从本机到目标要经过的几台画出来
            let route_line = chosen.as_ref().map(|choice| {
                let typed = Target::parse(host.read(cx).value().as_ref()).host;
                let target: SharedString = if typed.is_empty() {
                    tr("目标主机").into()
                } else {
                    typed.into()
                };
                let mut stops: Vec<(SharedString, bool)> = vec![(tr("本机").into(), false)];
                stops.extend(choice.via.iter().cloned().map(|name| (name, false)));
                stops.push((choice.name.clone(), false));
                stops.push((target, true));
                let accent = cx.theme().primary;
                let chip_bg = cx.theme().secondary;
                let mut line = h_flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(div().text_xs().text_color(muted).child(tr("连接路径")));
                for (index, (name, last)) in stops.into_iter().enumerate() {
                    if index > 0 {
                        line = line.child(ui::icon_small(IconName::ArrowRight).text_color(muted));
                    }
                    line = line.child(
                        div()
                            .px(px(8.))
                            .h(px(22.))
                            .flex()
                            .items_center()
                            .rounded(px(11.))
                            .text_xs()
                            .max_w(px(200.))
                            .truncate()
                            .map(|chip| match last {
                                true => chip.bg(accent.opacity(0.16)).text_color(accent),
                                false => chip.bg(chip_bg),
                            })
                            .child(name),
                    );
                }
                line
            });
            // 高级选项：收着时在那一行上写出改过的几项，都没改就列出里面有什么
            let advanced_now = advanced.get();
            let advanced_summary: Option<SharedString> = {
                let mut parts: Vec<String> = Vec::new();
                if let Some(choice) = &chosen {
                    parts.push(tf!("经 {name}", name = choice.name));
                }
                let dir = start_dir.read(cx).value().trim().to_string();
                if !dir.is_empty() {
                    parts.push(tf!("初始目录 {dir}", dir));
                }
                if forward_agent.get() {
                    parts.push(tr("转发 ssh-agent").to_string());
                }
                if !auto_connect.get() {
                    parts.push(tr("启动时不自动连接").to_string());
                }
                (!parts.is_empty()).then(|| parts.join(tr("，")).into())
            };
            let advanced_toggle = {
                let advanced = advanced.clone();
                let primary = cx.theme().primary;
                h_flex()
                    .gap_2()
                    // 按钮自己有内边距：往左挪一点，字和上面各格的标题对齐
                    .ml(px(-8.))
                    .child(
                        Button::new("advanced")
                            .ghost()
                            .small()
                            .icon(ui::icon(match advanced_now {
                                true => IconName::ChevronDown,
                                false => IconName::ChevronRight,
                            }))
                            .label(tr("高级选项"))
                            .on_click(move |_, window, _| {
                                advanced.set(!advanced.get());
                                window.refresh();
                            }),
                    )
                    .when(!advanced_now, |row| {
                        row.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(match advanced_summary {
                                    Some(_) => primary,
                                    None => muted,
                                })
                                .child(advanced_summary.clone().unwrap_or_else(|| {
                                    tr("跳板机、初始目录、ssh-agent 转发、启动时自动连接").into()
                                })),
                        )
                    })
            };
            // 映射到本机：已经添加的服务器才有（映射是挂在服务器的 id 上的）
            let mapping_section = editing.then(|| crate::mapping::section(&app, &old, cx));
            dialog
                .title(if editing {
                    tr("编辑主机")
                } else {
                    tr("添加主机")
                })
                // 回车等于点确定；关不关对话框由 submit 自己决定
                .on_ok({
                    let submit = submit.clone();
                    move |event, window, cx| {
                        submit(event, window, cx);
                        false
                    }
                })
                .w(px(560.))
                // 矮的屏幕（150% 缩放的 13 寸笔记本只有 700 来高）上表单放不下：内容区按窗口高度
                // 限高、可以滚动，按钮一直在下面。原来最后一行被按钮切掉一半
                .child(
                    div()
                        .id("host-form-scroll")
                        .max_h((window.viewport_size().height - px(230.)).max(px(240.)))
                        .overflow_y_scroll()
                        .pr(px(4.))
                        .child(
                    v_flex()
                        .gap_3()
                        // 主机要满足的条件先说：ARM 的主机、git 太旧的主机连上了也用不了
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(tr("主机要求：x86_64（amd64）的 Linux 或 Windows，Git 2.31 及以上。")),
                        )
                        .child(
                            h_flex()
                                .gap_3()
                                .items_start()
                                .child(div().flex_1().min_w_0().child(field_with(
                                    tr("主机地址"),
                                    // ~/.ssh/config 里有配好的主机：可以直接选一个；没有就写一句
                                    // VPS 控制台里哪一项填在这里
                                    Some(match config_hosts.is_empty() {
                                        true => div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(tr("VPS 控制台中的公网 IP"))
                                            .into_any_element(),
                                        false => {
                                            let (hosts, host) = (config_hosts.clone(), host.clone());
                                            Button::new("ssh-config-hosts")
                                                .ghost()
                                                .xsmall()
                                                .icon(ui::icon_small(IconName::ChevronDown))
                                                .label(tr("选择 ~/.ssh/config 中的主机"))
                                                .dropdown_menu(move |mut menu, _, _| {
                                                    for name in hosts.iter() {
                                                        let (name, host) = (name.clone(), host.clone());
                                                        menu = menu.item(
                                                            PopupMenuItem::new(name.clone()).on_click(
                                                                move |_, window, cx| {
                                                                    host.update(cx, |state, cx| {
                                                                        state.set_value(name.clone(), window, cx)
                                                                    });
                                                                },
                                                            ),
                                                        );
                                                    }
                                                    menu
                                                })
                                                .into_any_element()
                                        }
                                    }),
                                    Input::new(&host),
                                )))
                                .child(
                                    div()
                                        .w(px(96.))
                                        .flex_none()
                                        .child(field(tr("端口"), Input::new(&port))),
                                ),
                        )
                        .child(field(tr("用户名"), Input::new(&user)))
                        .child(
                            h_flex()
                                .gap_4()
                                .child(div().text_sm().child(tr("登录方式")))
                                .child(
                                    Radio::new("auth-key")
                                        .label(tr("密钥"))
                                        .checked(auth_now == Auth::Key)
                                        .on_click(pick_auth(Auth::Key)),
                                )
                                .child(
                                    Radio::new("auth-password")
                                        .label(tr("密码"))
                                        .checked(auth_now == Auth::Password)
                                        .on_click(pick_auth(Auth::Password)),
                                ),
                        )
                        .map(|body| match auth_now {
                            Auth::Key => body
                                .child(field_with(
                                    tr("私钥文件"),
                                    None,
                                    h_flex()
                                        .gap_2()
                                        .child(div().flex_1().min_w_0().child(Input::new(&key)))
                                        .child(
                                            Button::new("browse")
                                                .label(tr("浏览…"))
                                                .on_click(browse),
                                        ),
                                ))
                                .child(secret_field(tr("私钥口令"), &passphrase)),
                            Auth::Password => body.child(secret_field(tr("密码"), &password)),
                        })
                        .child(field(tr("名称"), Input::new(&name)))
                        .child(advanced_toggle)
                        .when(advanced_now, |body| {
                            body.child(
                                v_flex()
                                    .gap_3()
                                    .p_3()
                                    .rounded(px(crate::ui::RADIUS))
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .child(v_flex().gap_2().child(jump_field).children(route_line))
                                    .child(field(tr("初始目录"), Input::new(&start_dir)))
                                    .child(
                                        Checkbox::new("forward-agent")
                                            .label(tr(
                                                "转发本机 ssh-agent（仅限受信任的主机）",
                                            ))
                                            .checked(forward_agent.get())
                                            .on_click({
                                                let forward_agent = forward_agent.clone();
                                                move |checked, window, _| {
                                                    forward_agent.set(*checked);
                                                    window.refresh();
                                                }
                                            }),
                                    )
                                    .child(
                                        Checkbox::new("auto-connect")
                                            .label(tr("启动时自动连接"))
                                            .checked(auto_connect.get())
                                            .on_click({
                                                let auto_connect = auto_connect.clone();
                                                move |checked, window, _| {
                                                    auto_connect.set(*checked);
                                                    window.refresh();
                                                }
                                            }),
                                    ),
                            )
                        })
                        .when_some(problem.borrow().clone(), |body, found| {
                            body.child(div().text_sm().text_color(danger).child(found))
                        })
                        // 这句说的是上面的登录信息，紧跟着它们；映射是单独的一节，放在最后
                        .child(div().text_xs().text_color(muted).child(
                            match (cfg!(windows), jump_now.is_some()) {
                                (true, true) => tr(
                                    "密码和私钥口令存入 Windows 凭据管理器。首次连接时在主机的 ~/.kuai/ 安装 kuaid，跳板机不安装。",
                                ),
                                (true, false) => tr(
                                    "密码和私钥口令存入 Windows 凭据管理器。首次连接时在主机的 ~/.kuai/ 安装 kuaid。",
                                ),
                                (false, true) => tr(
                                    "密码和私钥口令存入系统钥匙圈。首次连接时在主机的 ~/.kuai/ 安装 kuaid，跳板机不安装。",
                                ),
                                (false, false) => tr(
                                    "密码和私钥口令存入系统钥匙圈。首次连接时在主机的 ~/.kuai/ 安装 kuaid。",
                                ),
                            },
                        ))
                        .children(mapping_section),
                        ),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("test")
                                .label(tr("测试连接"))
                                .on_click(run_test),
                        )
                        .child(
                            Button::new("cancel")
                                .label(tr("取消"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("ok")
                                .primary()
                                .label(if editing {
                                    tr("保存")
                                } else {
                                    tr("添加并连接")
                                })
                                .on_click(submit),
                        ),
                )
        });
    }

    /// 选一个私钥文件，填进对话框的那一格。
    fn pick_key_file(
        &mut self,
        input: Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("选择私钥文件").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let path = path.to_string_lossy().into_owned();
            this.update_in(cx, |_, window, cx| {
                input.update(cx, |state, cx| state.set_value(path, window, cx));
            })
            .ok();
        })
        .detach();
    }

    /// 克隆仓库到本机（`server` 为空）或者某台服务器上，克隆完打开。
    fn clone_dialog(
        &mut self,
        server: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = match server.as_deref() {
            Some(id) => tf!("克隆到 {name}", name = self.app.read(cx).machine_name(id)),
            None => tr("克隆到本机").into(),
        };
        let app = self.app.clone();
        let view = cx.new(|cx| CloneView::new(app, server, window, cx));
        cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
            CloneEvent::Done(entry) => {
                window.close_dialog(cx);
                this.add_and_open(vec![entry.clone()], cx);
            }
        })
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
    fn open_remote_dialog(&mut self, server: String, window: &mut Window, cx: &mut Context<Self>) {
        let title = tf!(
            "打开 {name} 上的仓库",
            name = self.app.read(cx).machine_name(&server)
        );
        let app = self.app.clone();
        let browser = cx.new(|cx| RemoteBrowser::new(app, server, window, cx));
        cx.subscribe_in(&browser, window, |this, _, event, window, cx| match event {
            BrowserEvent::Open(entries) => {
                window.close_dialog(cx);
                this.add_and_open(entries.clone(), cx);
            }
            BrowserEvent::Dir(_) => {}
        })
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

/// 经服务器连的（服务器页上它的名字后面）：「经由 A」。
/// 存着的密码、口令还能不能给改过的设置用：密码只对原来的地址（用户、主机、端口）作数，私钥口令
/// 只对原来的私钥文件作数。
/// 主机表单保存时对存着的密码、口令做什么。
enum SecretJob {
    /// 不用动
    Keep,
    /// 存下这次填的
    Save(String),
    /// 用户点了「清除」：删掉，钥匙圈锁着就弹框要解锁
    Forget,
    /// 已经不作数了（登录方式、地址、私钥文件改了）：删掉，钥匙圈锁着就算了（留着也不会交错）
    Drop,
}

impl SecretJob {
    /// 做完；出错时是给用户看的那句话。可能要等（见 [`crate::secrets::set`]），在后台线程上跑。
    fn run(self, server: &Server) -> Result<(), String> {
        match self {
            Self::Keep => Ok(()),
            Self::Save(secret) => crate::secrets::set(server, &secret)
                .map_err(|err| tf!("密码保存失败：{err}。连接时请重新输入。", err)),
            Self::Forget => crate::secrets::forget(&server.id)
                .map_err(|err| tf!("未能清除保存的密码：{err}", err)),
            Self::Drop => {
                crate::secrets::delete(&server.id);
                Ok(())
            }
        }
    }
}

fn same_secret_binding(old: &Server, new: &Server) -> bool {
    match new.auth {
        Auth::Password => new.destination == old.destination,
        Auth::Key => new.identity_file == old.identity_file,
    }
}

fn relay_tag(key: &str, via: SharedString, tip: SharedString, colors: Colors) -> AnyElement {
    name_tag(
        format!("relay:{key}"),
        Some(IconName::CornerDownRight),
        tf!("经由 {path}", path = &via).into(),
        tip,
        true,
        colors,
    )
}

/// 服务器上的仓库映射到了本机：行尾写出它在本机的路径。
fn local_badge(local: String, colors: Colors) -> Div {
    h_flex()
        .flex_none()
        .max_w(px(260.))
        .gap(px(4.))
        .text_xs()
        .text_color(colors.muted)
        .child(Icon::new(IconName::HardDrive).size_3().flex_none())
        .child(
            ui::clipped("local", local)
                .font_family(crate::fonts::mono())
                .text_ellipsis_start(),
        )
}

#[derive(Clone, Copy)]
struct Colors {
    muted: Hsla,
    border: Hsla,
    danger: Hsla,
    warning: Hsla,
    success: Hsla,
    accent: Hsla,
    /// 侧栏、仓库列表的底色
    panel: Hsla,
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

/// 连上的主机上的 git 能不能用：没有、太旧时返回给提示框的说明和安装命令（Debian、Ubuntu 的）。
fn git_notice(raw: &str) -> Option<Notice> {
    let (major, minor, _) = fr_core::git::MIN_VERSION;
    let minimum = format!("{major}.{minor}");
    match fr_core::git::parse_version(raw) {
        // Ubuntu 20.04 这类旧系统自带的 git 低于要求，要从 git 官方的 PPA 装
        Some(version) => fr_core::git::too_old(Some(version)).map(|old| Notice {
            text: tf!(
                "主机 Git {old}（最低 {minimum}），无法打开仓库。请升级 Git 后重新连接。Ubuntu 升级命令：",
                old,
                minimum
            )
            .into(),
            warning: true,
            command: Some(
                "sudo add-apt-repository -y ppa:git-core/ppa && sudo apt update && sudo apt install -y git",
            ),
            diagnose: false,
        }),
        None => Some(Notice {
            text: tr("主机上未找到 Git，无法打开仓库。请安装 Git 后重新连接。Debian、Ubuntu 安装命令：").into(),
            warning: true,
            command: Some("sudo apt update && sudo apt install -y git"),
            diagnose: false,
        }),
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

/// 移除之前问一下。`danger` 时按钮是红的，回车不执行，要明确点按钮。
pub(crate) fn confirm(
    title: String,
    description: String,
    ok: &'static str,
    danger: bool,
    window: &mut Window,
    cx: &mut App,
    action: impl Fn(&mut App) + 'static,
) {
    confirm_in(title, description, ok, danger, window, cx, move |_, cx| {
        action(cx)
    });
}

/// 同 [`confirm`]，要做的事还用得到窗口（比如接着要建视图、放焦点）。
pub(crate) fn confirm_in(
    title: String,
    description: String,
    ok: &'static str,
    danger: bool,
    window: &mut Window,
    cx: &mut App,
    action: impl Fn(&mut Window, &mut App) + 'static,
) {
    let action = Rc::new(action);
    ui::cancel_pending_tip(window, cx);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let action = action.clone();
        let run = move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            window.close_dialog(cx);
            action(window, cx);
        };
        let on_enter = run.clone();
        alert
            .title(title.clone())
            .description(description.clone())
            .on_ok(move |event, window, cx| {
                if !danger {
                    on_enter(event, window, cx);
                }
                false
            })
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("cancel")
                            .label(tr("取消"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("ok")
                            .label(ok)
                            .with_variant(if danger {
                                ButtonVariant::Danger
                            } else {
                                ButtonVariant::Primary
                            })
                            .on_click(run),
                    ),
            )
    });
}

fn field(label: &'static str, input: impl IntoElement) -> impl IntoElement {
    field_with(label, None, input)
}

/// 选了跳板机以后，主机那一格的提示
const HOST_VIA_JUMP: &str = "跳板机能访问到的地址，例如内网 IP";

/// 「跳板机」下拉里的一项。
#[derive(Clone)]
struct JumpChoice {
    id: String,
    name: SharedString,
    destination: SharedString,
    /// 从本机到这台要先经过的跳板机的名字（它自己也经跳板机连接时才有）
    via: Vec<SharedString>,
}

/// 名字后面的小标签：`accent` 时用强调色（「经由 …」），否则是灰的（「跳板机」）。
fn name_tag(
    key: String,
    icon: Option<IconName>,
    text: SharedString,
    tip: SharedString,
    accent: bool,
    colors: Colors,
) -> AnyElement {
    let color = if accent { colors.accent } else { colors.muted };
    h_flex()
        .id(ElementId::Name(key.into()))
        .flex_none()
        .h(px(18.))
        .px(px(6.))
        .gap(px(3.))
        .rounded(px(9.))
        .text_xs()
        .text_color(color)
        .bg(color.opacity(if accent { 0.14 } else { 0.12 }))
        .when_some(icon, |tag, icon| {
            tag.child(Icon::new(icon).size_3().text_color(color))
        })
        .child(text)
        .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
        .into_any_element()
}

/// 一格：上面是名字（右边可以带个小按钮），下面是填的地方。
fn field_with(
    label: &'static str,
    aside: Option<AnyElement>,
    body: impl IntoElement,
) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .h(px(20.))
                .justify_between()
                .child(div().text_sm().child(label))
                .children(aside),
        )
        .child(body)
}

impl ManagerView {
    /// 这一页管的主机：窗口看的那台（已经移除了就是本机）。
    fn host_key(&self, cx: &App) -> String {
        match self.host == LOCAL || self.app.read(cx).server(&self.host).is_some() {
            true => self.host.clone(),
            false => LOCAL.to_string(),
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
            .filter(|key| crate::machines::split_relay(key).is_some_and(|(via, _)| via == host))
            .collect()
    }

    /// 右边看的是哪台：这台主机，或者左边选的经它连的那台（那台不在了就回到这台）。
    fn selected(&self, cx: &App) -> String {
        match &self.selected {
            Some(id) if self.relay_keys(cx).contains(id) => id.clone(),
            _ => self.host_key(cx),
        }
    }

    /// 往这台主机加一个仓库（Git、文件上面那一行末尾的「+」）：对话框和这一页上的按钮是同一个。
    pub fn add_repo(&mut self, what: AddRepo, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.host_key(cx);
        let server = (key != LOCAL).then(|| key.clone());
        match (what, server) {
            (AddRepo::Open, None) => self.add_local(window, cx),
            (AddRepo::Open, Some(server)) => self.open_remote_dialog(server, window, cx),
            (AddRepo::Clone, server) => self.clone_dialog(server, window, cx),
            (AddRepo::New, server) => self.new_project_dialog(server, window, cx),
        }
    }

    /// 窗口换了主机：这一页跟着管那台，回到「仓库」。
    pub fn set_host(&mut self, host: String, cx: &mut Context<Self>) {
        if self.host != host {
            self.host = host;
            self.adding = None;
            self.selected = None;
            self.section = Section::Repos;
            self.filter.clear();
            if self.visible {
                self.want_scan(cx);
            }
            cx.notify();
        }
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
        self.section = section;
        if let Some(filter) = filter {
            self.filter = filter;
        }
        cx.notify();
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
        crate::workspace::new_workspace_dialog(place, window, cx, move |name, machine, _, cx| {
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
        key: crate::machines::WorkspaceKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.check_writable(&key.machine, window, cx) {
            return;
        }
        let old = self.app.read(cx).workspace_name(&key).to_string();
        let app = self.app.clone();
        crate::workspace::ask_name(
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
        key: crate::machines::WorkspaceKey,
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
        let mut description = String::new();
        // 服务器上的工作区：别的电脑上也跟着没了
        if !key.is_local() {
            description.push_str(&tf!(
                "工作区保存在 {machine}，所有电脑将同步删除。",
                machine
            ));
        }
        description.push_str(tr("仓库仍在列表中。"));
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
        let users: Vec<String> = self
            .app
            .read(cx)
            .settings
            .jump_users(&key)
            .iter()
            .map(|user| user.name.clone())
            .collect();
        let jump = match users.is_empty() {
            true => String::new(),
            false => tf!(
                "{names} 经此主机连接，移除后改为直接连接，需重新选择跳板机。\n",
                names = users.join(tr("、"))
            ),
        };
        // 仓库列表保存在服务器上，不跟着没；这里只是不再连它
        let repos = match self.app.read(cx).repos_on(&key).map(|repos| repos.len()) {
            Some(n) if n > 0 => tf!("{n} 个仓库将从列表移除。", n = n),
            _ => String::new(),
        };
        let (app, id) = (self.app.clone(), server.id.clone());
        confirm(
            tf!("移除主机 {name}？", name = server.name),
            tf!(
                "{destination}\n{jump}{repos}主机上的内容不受影响。",
                destination = server.destination,
                jump = &jump,
                repos = repos
            ),
            tr("移除主机"),
            true,
            window,
            cx,
            move |cx| app.update(cx, |app, cx| app.remove_server(&id, cx)),
        );
    }

    /// 这一页显示出来了：读一遍选中那台上各个仓库的子仓库、分支、改动数。
    pub fn shown(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.visible = true;
        self.want_scan(cx);
        cx.notify();
    }

    /// 这一页不显示了。
    pub fn hidden(&mut self) {
        self.visible = false;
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

    fn connect(&mut self, key: &str, cx: &mut Context<Self>) {
        let key = key.to_string();
        self.app.update(cx, |app, cx| drop(app.connect(&key, cx)));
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
        let terminals = crate::repo::parked_terminals_of(&entry, cx);
        if terminals > 0 {
            description.push('\n');
            description.push_str(&tf!("{n} 个后台终端将一并结束。", n = terminals));
        }
        confirm(
            tf!("从列表中移除 {name}？", name = &name),
            description,
            tr("移除"),
            terminals > 0,
            window,
            cx,
            move |cx| {
                app.update(cx, |app, cx| app.remove_repo(&entry, cx));
                crate::repo::end_parked_terminals(&entry, cx);
            },
        );
    }

    /// 主机页标题下面的提示框（见 [`Notice`]）：说明，下面一排按钮（复制安装命令、诊断）。
    fn render_notice(
        &self,
        key: &str,
        notice: Notice,
        colors: Colors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let color = if notice.warning {
            colors.warning
        } else {
            colors.danger
        };
        let id = key.to_string();
        let command = notice.command.map(|command| {
            h_flex()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(4.))
                        .bg(colors.muted.opacity(0.10))
                        .font_family(crate::fonts::mono())
                        .text_color(colors.muted)
                        .whitespace_normal()
                        .child(command),
                )
                .child(
                    Button::new("notice-copy")
                        .xsmall()
                        .icon(ui::icon(IconName::Copy))
                        .label(tr("复制命令"))
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(command.to_string()));
                        }),
                )
        });
        v_flex()
            .gap(px(8.))
            .px(px(14.))
            .py(px(8.))
            .rounded(px(8.))
            .bg(color.opacity(0.08))
            .text_xs()
            .child(
                div()
                    .text_color(color)
                    .whitespace_normal()
                    .child(notice.text),
            )
            .children(command)
            .when(notice.diagnose, |notice| {
                notice.child(
                    h_flex().child(
                        Button::new("notice-diagnose")
                            .xsmall()
                            .icon(ui::icon(IconName::Stethoscope))
                            .label(tr("诊断…"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                crate::diagnose::Diagnose::open(
                                    this.app.clone(),
                                    &id,
                                    None,
                                    window,
                                    cx,
                                )
                            })),
                    ),
                )
            })
            .into_any_element()
    }

    /// 一台服务器现在连没连上：圆点的颜色、一句话、能不能点「连接」、提示框（连不上的原因，或者
    /// 连上了但主机上的 git 用不了）。
    fn conn_state(
        &self,
        key: &str,
        colors: Colors,
        cx: &App,
    ) -> (Hsla, SharedString, bool, Option<Notice>) {
        let app = self.app.read(cx);
        let loaded = app.machine(key).map(|m| m.live);
        let off = colors.muted.opacity(0.6);
        if app.server_disabled(key) {
            return (off, tr("已停用").into(), false, None);
        }
        match app.status(key) {
            ConnStatus::Idle => (off, tr("未连接").into(), true, None),
            // 后台重连的这一轮还没连上：上次失败的原因和「诊断…」留着
            ConnStatus::Connecting => {
                let notice = app.last_failure(key).map(|err| Notice {
                    text: tf!("上次连接失败：{err}", err = err.as_ref()).into(),
                    warning: false,
                    command: None,
                    diagnose: true,
                });
                (colors.accent, app.connecting_text(key), false, notice)
            }
            // 连过，但订阅断了（还没来得及重连）。重连没连上的不在这里：照下面写「连接失败」和原因，
            // 不然主机密钥变了这样的原因看不到
            ConnStatus::Ready(_) | ConnStatus::Failed(_)
                if loaded == Some(false) && !app.connect_failed(key) =>
            {
                (off, tr("已断开").into(), true, None)
            }
            ConnStatus::Ready(conn) => {
                let time = connect_time(conn.connect_time);
                let text = match crate::machines::split_relay(key) {
                    // kuaid 的版本是那台电脑上常驻的那个报的：和 Kuai 同一个版本号，连接时不是这一版
                    // 的会被换掉，只有别的电脑上更新的 Kuai 升过它时才比这边新。经由哪台在名字
                    // 后面写着（列表里、上面的小标签），这里不重复
                    Some(_) => tf!(
                        "已连接 · kuaid {version} · {time}",
                        version = conn.hello.version,
                        time
                    ),
                    None => tf!(
                        "已连接 · kuaid {version} · git {git} · {time}{installed}",
                        version = conn.hello.version,
                        git = conn.hello.git.trim_start_matches("git version "),
                        time,
                        installed = if conn.installed {
                            tr(" · 已安装 kuaid")
                        } else {
                            ""
                        }
                    ),
                };
                // 连上了但 git 用不了：圆点黄色，下面说明怎么装（原来照样绿色「已连接」，打开仓库才报错）
                match git_notice(&conn.hello.git) {
                    Some(notice) => (colors.warning, text.into(), false, Some(notice)),
                    None => (colors.success, text.into(), false, None),
                }
            }
            ConnStatus::Failed(err) => {
                let notice = Notice {
                    text: err,
                    warning: false,
                    command: None,
                    diagnose: true,
                };
                (colors.danger, tr("连接失败").into(), true, Some(notice))
            }
        }
    }

    /// 左边的一行：图标、名字、右边的个数。
    fn nav_row(
        id: impl Into<ElementId>,
        icon: IconName,
        label: SharedString,
        count: Option<usize>,
        on: bool,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (selected, hover, muted) =
            (theme.list_active, theme.list_hover, theme.muted_foreground);
        h_flex()
            .id(id)
            .h(px(32.))
            .mx(px(6.))
            .px(px(10.))
            .gap(px(9.))
            .rounded(px(ui::RADIUS))
            .cursor_pointer()
            .text_sm()
            .when(on, |row| row.bg(selected))
            .when(!on, |row| row.hover(|s| s.bg(hover)))
            .child(ui::icon(icon).flex_none().text_color(muted))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .children(count.map(|n| {
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(muted)
                    .child(n.to_string())
            }))
    }

    /// 左边：顶上是这台主机，下面是仓库、连接、常驻进程、目录映射；经它连的别的主机列在后面；
    /// 最下面「移除主机…」。别的主机不在这一页出现（在标题栏的主机菜单里）。
    fn render_side(
        &self,
        selected: &str,
        width: f32,
        colors: Colors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (panel, border) = (theme.sidebar, theme.sidebar_border);
        let host = self.host_key(cx);
        let local = host == LOCAL;
        let on_host = selected == host;
        let app = self.app.read(cx);
        let name = app.machine_name(&host);
        let summary: SharedString = match local {
            true => tr("这台电脑").into(),
            false => crate::workspace::machine_status(app, &host, cx).0,
        };
        let repo_count = app.repos_on(&host).map(|repos| repos.len());
        let server = app.server(&host).cloned();
        let map_count = server.as_ref().map(|server| server.mappings.len());
        let relays = self.relay_keys(cx);
        let item = |section: Section, icon: IconName, label: &'static str, count: Option<usize>| {
            Self::nav_row(
                label,
                icon,
                label.into(),
                count,
                on_host && self.section == section,
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.show_section(section, None, cx);
                this.want_scan(cx);
            }))
        };
        let mut rows: Vec<AnyElement> = vec![
            item(
                Section::Repos,
                IconName::FolderGit2,
                trc("列表", "仓库"),
                repo_count,
            )
            .into_any_element(),
        ];
        if !local {
            rows.push(item(Section::Conn, IconName::Plug, tr("连接"), None).into_any_element());
        }
        rows.push(item(Section::Daemon, IconName::Cpu, tr("常驻进程"), None).into_any_element());
        if server.is_some() {
            rows.push(
                item(
                    Section::Maps,
                    IconName::Link,
                    tr("目录映射"),
                    map_count.filter(|n| *n > 0),
                )
                .into_any_element(),
            );
        }
        if !relays.is_empty() {
            rows.push(
                div()
                    .px(px(16.))
                    .pt(px(12.))
                    .pb(px(4.))
                    .text_size(px(11.))
                    .text_color(colors.muted)
                    .child(tr("经此主机连接"))
                    .into_any_element(),
            );
            for (ix, key) in relays.iter().enumerate() {
                let (to, label) = (key.clone(), app.machine_name(key));
                rows.push(
                    Self::nav_row(
                        ("relay-host", ix),
                        IconName::CornerDownRight,
                        label,
                        None,
                        selected == key,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(to.clone());
                        this.want_scan(cx);
                        cx.notify();
                    }))
                    .into_any_element(),
                );
            }
        }
        let remove = server.is_some().then(|| {
            div()
                .flex_none()
                .p(px(8.))
                .border_t_1()
                .border_color(border)
                .child(
                    Button::new("remove-host")
                        .small()
                        .ghost()
                        .w_full()
                        .label(tr("移除主机…"))
                        .text_color(colors.danger)
                        .on_click(cx.listener(|this, _, window, cx| this.remove_host(window, cx))),
                )
        });
        v_flex()
            .w(px(width))
            .flex_none()
            .relative()
            .h_full()
            .bg(panel)
            .border_r_1()
            .border_color(border)
            .child(
                h_flex()
                    .h(px(HEAD_HEIGHT))
                    .flex_none()
                    .px(px(12.))
                    .gap(px(10.))
                    .border_b_1()
                    .border_color(border)
                    .child(
                        div()
                            .flex_none()
                            .size(px(28.))
                            .rounded(px(7.))
                            .bg(colors.accent.opacity(0.14))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                ui::icon(match local {
                                    true => IconName::Monitor,
                                    false => IconName::Server,
                                })
                                .text_color(colors.accent),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                ui::clipped("servers-title", name)
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(
                                ui::clipped("servers-summary", summary)
                                    .text_size(px(11.))
                                    .text_color(colors.muted),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .id("server-rows")
                    .flex_1()
                    .min_h_0()
                    .pt(px(8.))
                    .pb(px(10.))
                    .gap(px(2.))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .children(remove)
            .child(crate::side_split::handle("servers-side-split", &self.app))
            .into_any_element()
    }

    /// 本机配置的服务器名字后面的小标签：是不是别的服务器的跳板机、经由哪几台连接、映射到本机的
    /// 目录。另外返回移除它时要多说的一句（有别的服务器经它连接）。
    fn server_tags(
        &self,
        key: &str,
        colors: Colors,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, String) {
        let app = self.app.read(cx);
        let mut tags: Vec<AnyElement> = Vec::new();
        let route: Vec<String> = app
            .settings
            .route(key)
            .iter()
            .map(|jump| jump.name.clone())
            .collect();
        let users: Vec<String> = app
            .settings
            .jump_users(key)
            .iter()
            .map(|user| user.name.clone())
            .collect();
        let mut removal_note = String::new();
        if !users.is_empty() {
            tags.push(name_tag(
                format!("tag-jump:{key}"),
                None,
                tr("跳板机").into(),
                tf!("经此主机连接：{names}", names = users.join(tr("、"))).into(),
                false,
                colors,
            ));
            removal_note = tf!(
                "{names} 经此主机连接，移除后改为直接连接，需重新选择跳板机。\n",
                names = users.join(tr("、"))
            );
        }
        if !route.is_empty() {
            // 悬停看全文（标签窄时会截断）
            let via: SharedString = tf!("经由 {path}", path = route.join(" → ")).into();
            tags.push(name_tag(
                format!("tag-via:{key}"),
                Some(IconName::CornerDownRight),
                via.clone(),
                via,
                true,
                colors,
            ));
        }
        if let Some(server) = app.server(key).cloned() {
            for mapping in &server.mappings {
                tags.push(crate::mapping::chip(&self.app, &server, mapping, cx));
            }
        }
        (tags, removal_note)
    }

    /// 右边顶上：图标、名字和小标签，下面是状态（点「N 个工作区」到工作区页看那台的）、登录信息；
    /// 右边「连接」「编辑…」「⋯」。另外返回连不上的原因（单放一块，整段显示）。
    fn render_head(
        &self,
        key: &str,
        colors: Colors,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<Notice>) {
        let local = key == LOCAL;
        let relay = crate::machines::split_relay(key).map(|(via, _)| via.to_string());
        let (dot, text, retry, failure) = match local {
            true => {
                // 本机：电脑名，本机的终端开在本机的 kuaid 里，连上了写上它的版本
                let mut parts: Vec<String> = std::env::var("COMPUTERNAME").into_iter().collect();
                if let ConnStatus::Ready(conn) = self.app.read(cx).status(LOCAL) {
                    parts.push(format!("kuaid {}", conn.hello.version));
                }
                (None, SharedString::from(parts.join(" · ")), false, None)
            }
            false => {
                let (dot, text, retry, failure) = self.conn_state(key, colors, cx);
                (Some(dot), text, retry, failure)
            }
        };
        let (name, login, via_name) = {
            let app = self.app.read(cx);
            let login: Option<SharedString> = match &relay {
                Some(_) => app
                    .relayed_server(key)
                    .map(|server| server.destination.clone().into()),
                None => app.server(key).map(|server| {
                    let auto = match server.manual_connect {
                        true => tr("手动连接"),
                        false => tr("启动时自动连接"),
                    };
                    format!("{} · {auto}", server.destination).into()
                }),
            };
            let via_name = relay.as_deref().map(|via| app.machine_name(via));
            (app.machine_name(key), login, via_name)
        };
        let status = h_flex()
            .gap(px(6.))
            .min_w_0()
            .text_xs()
            .text_color(colors.muted)
            .children(dot.map(|dot| div().flex_none().size(px(7.)).rounded_full().bg(dot)))
            .child(ui::clipped("server-status", text).flex_shrink(1.));
        let (tags, removal_note) = match (&via_name, local) {
            (Some(via), _) => {
                let tip = tf!("由 {via} 连接，连接设置需在 {via} 上修改。", via = via);
                (
                    vec![relay_tag(key, via.clone(), tip.into(), colors)],
                    String::new(),
                )
            }
            (None, true) => (Vec::new(), String::new()),
            (None, false) => self.server_tags(key, colors, cx),
        };
        let mut actions: Vec<AnyElement> = Vec::new();
        if retry {
            let id = key.to_string();
            actions.push(
                Button::new("server-connect")
                    .small()
                    .primary()
                    .icon(ui::icon(IconName::Plug))
                    .label(tr("连接"))
                    .on_click(cx.listener(move |this, _, _, cx| this.connect(&id, cx)))
                    .into_any_element(),
            );
        }
        // 本机配置的服务器才能在这里编辑、移除；经由别的服务器连的，设置保存在那台上
        if let Some(server) = self.app.read(cx).server(key).cloned() {
            if server.disabled {
                let (app, id) = (self.app.clone(), server.id.clone());
                actions.push(
                    Button::new("server-enable")
                        .small()
                        .primary()
                        .label(tr("启用"))
                        .on_click(move |_, _, cx| {
                            app.update(cx, |app, cx| app.set_server_disabled(&id, false, cx))
                        })
                        .into_any_element(),
                );
            }
            let edit = server.clone();
            actions.push(
                Button::new("server-edit")
                    .small()
                    .label(tr("编辑…"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.server_dialog(Some(edit.clone()), window, cx)
                    }))
                    .into_any_element(),
            );
            let repo_count = self.app.read(cx).repos_on(key).map(|repos| repos.len());
            actions.push(self.server_menu(server, repo_count, removal_note));
        }
        let icon = if local {
            IconName::Monitor
        } else {
            IconName::Server
        };
        let head = h_flex()
            .items_start()
            .gap(px(12.))
            .child(
                div()
                    .flex_none()
                    .size(px(40.))
                    .rounded(px(9.))
                    .bg(colors.accent.opacity(0.14))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::new(icon).size_4().text_color(colors.accent)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(4.))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .min_w_0()
                            .child(
                                ui::clipped("server-title", name)
                                    .flex_shrink(1.)
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .children(tags),
                    )
                    .child(status)
                    .children(login.map(|login| {
                        ui::clipped("server-login", login)
                            .text_xs()
                            .text_color(colors.muted)
                    })),
            )
            .child(h_flex().flex_none().gap(px(6.)).children(actions))
            .into_any_element();
        (head, failure)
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
            let hues = state.workspace_hues();
            let writable = state.writable(&machine);
            let list = state.workspaces_on(&machine).unwrap_or_default();
            menu = menu.min_w(px(200.)).label(tr("放在哪些工作区"));
            for (key, name, _) in list {
                let held = holds(state, &key, &entry);
                let hue = hues
                    .get(&key)
                    .map_or(cx.theme().muted_foreground, |slot| ui::hue(*slot, cx));
                let (app, entry) = (app.clone(), entry.clone());
                menu = menu.item(
                    PopupMenuItem::element(move |_, _| {
                        h_flex()
                            .gap(px(8.))
                            .child(ui::hue_mark(hue, 8.))
                            .child(name.clone())
                    })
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

    /// 仓库那一行名字后面的小标签：它在哪些工作区里（点开改，没有的是「+ 工作区」），映射到本机的
    /// 目录。
    fn repo_chips(&self, entry: &RepoEntry, colors: Colors, cx: &App) -> Vec<AnyElement> {
        let app = self.app.read(cx);
        let secondary = cx.theme().secondary;
        let hues = app.workspace_hues();
        let mut chips: Vec<AnyElement> = Vec::new();
        // 标记在行里，行本身点了是打开仓库：按下的事件到这里为止
        let stop = |chip: AnyElement| {
            div()
                .flex_none()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(chip)
                .into_any_element()
        };
        let mut machines: Vec<&String> = app.machines.keys().collect();
        machines.sort_by_key(|key| (key.as_str() != LOCAL, key.as_str()));
        for machine in machines {
            for (key, name, _) in app.workspaces_on(machine).unwrap_or_default() {
                if !app.members(&key).contains(entry) {
                    continue;
                }
                let tip: SharedString = match key.is_local() {
                    true => tf!("工作区「{name}」，保存在本机。点击更改", name = &name).into(),
                    false => tf!(
                        "工作区「{name}」，保存在 {machine}。点击更改",
                        name = &name,
                        machine = app.machine_name(&key.machine)
                    )
                    .into(),
                };
                let id = format!("ws-chip:{}:{}:{}", key.machine, key.id, entry.path);
                let hue = hues
                    .get(&key)
                    .map_or(colors.muted, |slot| ui::hue(*slot, cx));
                chips.push(stop(
                    Button::new(ElementId::Name(id.into()))
                        .ghost()
                        .xsmall()
                        .child(
                            h_flex()
                                .max_w(px(140.))
                                .h(px(20.))
                                .px(px(7.))
                                .gap(px(4.))
                                .rounded(px(10.))
                                .bg(secondary)
                                .text_size(px(11.))
                                .text_color(colors.muted)
                                // 工作区的色块：和会话页同一个颜色
                                .child(ui::hue_mark(hue, 6.))
                                .child(div().min_w_0().truncate().child(name)),
                        )
                        .tooltip(tip)
                        .dropdown_menu(self.ws_menu(entry))
                        .into_any_element(),
                ));
            }
        }
        if chips.is_empty() {
            let id = format!("ws-chip-add:{}", entry.path);
            chips.push(stop(
                Button::new(ElementId::Name(id.into()))
                    .ghost()
                    .xsmall()
                    .child(
                        h_flex()
                            .h(px(20.))
                            .px(px(7.))
                            .gap(px(3.))
                            .rounded(px(10.))
                            .border_1()
                            .border_dashed()
                            .border_color(colors.border)
                            .text_size(px(11.))
                            .text_color(colors.muted)
                            .child(ui::icon_small(IconName::Plus))
                            .child(tr("工作区")),
                    )
                    .tooltip(tr("放进工作区"))
                    .dropdown_menu(self.ws_menu(entry))
                    .into_any_element(),
            ));
        }
        // 服务器上的仓库：有映射包含它的话，写出它在本机的路径
        if let Some(local) = entry
            .server
            .as_deref()
            .and_then(|server| app.local_path(server, &entry.path))
        {
            chips.push(local_badge(local, colors).into_any_element());
        }
        chips
    }

    /// 一个仓库都没有时：「下一步」三张卡片（打开仓库…、克隆…、新建项目…），主机上的下面再列出主目录
    /// 下找到的仓库，一个个打开或全部打开。
    fn render_next_steps(&self, key: &str, colors: Colors, cx: &mut Context<Self>) -> AnyElement {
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
        let theme = cx.theme();
        let (primary, fg, secondary, list_hover) = (
            theme.primary,
            theme.foreground,
            theme.secondary,
            theme.list_hover,
        );
        let card = |id: &'static str,
                    icon: IconName,
                    title: &'static str,
                    desc: &'static str,
                    main: bool| {
            div()
                .id(id)
                .flex_1()
                .min_w(px(190.))
                .p(px(16.))
                .rounded(px(12.))
                .border_1()
                .border_color(if main {
                    primary.opacity(0.55)
                } else {
                    colors.border
                })
                .bg(if main {
                    primary.opacity(0.07)
                } else {
                    colors.panel
                })
                .cursor_pointer()
                .hover(|s| s.border_color(primary))
                .child(
                    div()
                        .size(px(38.))
                        .mb(px(12.))
                        .rounded(px(10.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(if main { primary } else { secondary })
                        .text_color(if main { gpui_kit::white() } else { fg })
                        .child(Icon::new(icon).size(px(20.))),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .mb(px(4.))
                        .child(title),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(colors.muted)
                        .whitespace_normal()
                        .child(desc),
                )
        };
        let (open_key, clone_key, new_key) = (key.to_string(), key.to_string(), key.to_string());
        let open = match local {
            true => card(
                "next-add-local",
                IconName::FolderGit2,
                tr("添加本机仓库…"),
                tr("可一次选择多个仓库。"),
                true,
            )
            .on_click(cx.listener(|this, _, window, cx| this.add_local(window, cx))),
            false => card(
                "next-open",
                IconName::FolderGit2,
                tr("打开仓库…"),
                tr("选择主机上的仓库。"),
                true,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_remote_dialog(open_key.clone(), window, cx)
            })),
        };
        let clone = card(
            "next-clone",
            IconName::Download,
            if local {
                tr("克隆到本机…")
            } else {
                tr("克隆到此主机…")
            },
            tr("从网址克隆仓库。"),
            false,
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            let server = (clone_key != LOCAL).then(|| clone_key.clone());
            this.clone_dialog(server, window, cx)
        }));
        let new = card(
            "next-new",
            IconName::FolderPlus,
            tr("新建项目…"),
            tr("新建文件夹并初始化为 Git 仓库。"),
            false,
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            let server = (new_key != LOCAL).then(|| new_key.clone());
            this.new_project_dialog(server, window, cx)
        }));
        let cards = v_flex()
            .gap(px(8.))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(colors.muted)
                    .child(tr("下一步")),
            )
            // 不用 h_flex（它把孩子竖着居中）：三张卡片一样高
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(12.))
                    .child(open)
                    .child(clone)
                    .child(new),
            );
        // 主目录下找到的仓库
        let found = self.discovered.get(key).map(|found| {
            let head = |text: SharedString| {
                h_flex()
                    .gap(px(8.))
                    .px(px(14.))
                    .py(px(10.))
                    .bg(colors.panel)
                    .border_b_1()
                    .border_color(colors.border)
                    .child(ui::icon_small(IconName::Search).text_color(colors.muted))
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(text),
                    )
            };
            let box_ = v_flex()
                .rounded(px(10.))
                .border_1()
                .border_color(colors.border)
                .overflow_hidden();
            match &found.repos {
                None => box_
                    .child(head(tr("正在查找主目录下的仓库…").into()))
                    .into_any_element(),
                Some(repos) if repos.is_empty() => div()
                    .px(px(4.))
                    .text_xs()
                    .text_color(colors.muted)
                    .child(match found.failed {
                        true => tr("无法查找主目录中的仓库。请使用「打开仓库…」。"),
                        false => tr("主目录中未找到仓库。"),
                    })
                    .into_any_element(),
                Some(repos) => {
                    let shown: Vec<String> = repos.iter().take(8).cloned().collect();
                    let more = repos.len() - shown.len();
                    let server = key.to_string();
                    let all: Vec<RepoEntry> = repos
                        .iter()
                        .map(|path| RepoEntry {
                            server: Some(server.clone()),
                            path: path.clone(),
                        })
                        .collect();
                    let title: SharedString = match found.truncated {
                        true => tf!("主目录：{n}+ 个仓库", n = repos.len()).into(),
                        false => tf!("主目录：{n} 个仓库", n = repos.len()).into(),
                    };
                    let mut list = box_.child(
                        head(title).child(
                            Button::new("discovered-all")
                                .small()
                                .label(tr("全部打开"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.add_and_open(all.clone(), cx)
                                })),
                        ),
                    );
                    for (ix, path) in shown.into_iter().enumerate() {
                        let entry = RepoEntry {
                            server: Some(server.clone()),
                            path: path.clone(),
                        };
                        list =
                            list.child(
                                h_flex()
                                    .id(("discovered", ix))
                                    .gap(px(12.))
                                    .px(px(14.))
                                    .py(px(8.))
                                    .border_t_1()
                                    .border_color(colors.border.opacity(0.5))
                                    .hover(|s| s.bg(list_hover))
                                    .child(ui::icon(IconName::FolderGit2).text_color(colors.muted))
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .child(div().text_sm().child(
                                                crate::settings::base_name(&path).to_string(),
                                            ))
                                            .child(
                                                ui::clipped(("discovered-path", ix), path.clone())
                                                    .text_xs()
                                                    .text_color(colors.muted),
                                            ),
                                    )
                                    .child(
                                        Button::new(("discovered-open", ix))
                                            .small()
                                            .label(tr("打开"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.add_and_open(vec![entry.clone()], cx)
                                            })),
                                    ),
                            );
                    }
                    list.when(more > 0, |list| {
                        list.child(
                            div()
                                .px(px(14.))
                                .py(px(9.))
                                .border_t_1()
                                .border_color(colors.border)
                                .text_xs()
                                .text_color(colors.muted)
                                .child(tf!("{n} 个仓库未列出", n = more)),
                        )
                    })
                    .into_any_element()
                }
            }
        });
        v_flex()
            .gap(px(14.))
            .child(cards)
            .children(found)
            .into_any_element()
    }

    /// 「仓库」那一行：个数、一句说明，右边克隆、打开（本机是添加本机仓库）。
    fn render_repos_bar(
        &self,
        key: &str,
        count: usize,
        live: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let local = key == LOCAL;
        let muted = cx.theme().muted_foreground;
        let (clone_id, open_id, new_id) = (key.to_string(), key.to_string(), key.to_string());
        let add = match local {
            true => Button::new("server-add-local")
                .small()
                .icon(ui::icon(IconName::FolderPlus))
                .label(tr("添加本机仓库…"))
                .on_click(cx.listener(|this, _, window, cx| this.add_local(window, cx))),
            false => Button::new("server-open-repo")
                .small()
                .primary()
                .disabled(!live)
                .icon(ui::icon(IconName::FolderSearch))
                .label(tr("打开仓库…"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_remote_dialog(open_id.clone(), window, cx)
                })),
        };
        h_flex()
            .gap(px(8.))
            .child(
                div()
                    .flex_none()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(trc("列表", "仓库")),
            )
            // 没连上时不知道有几个仓库：不写个数和说明（写 0 像是真的没有）
            .when(live, |bar| {
                bar.child(ui::count_pill(count, false, cx)).child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(muted)
                        .child(tr("点击仓库打开")),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new("server-new-project")
                    .small()
                    .disabled(!live)
                    .icon(ui::icon(IconName::FolderPlus))
                    .label(tr("新建项目…"))
                    .tooltip(tr("新建文件夹并初始化为 Git 仓库"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let server = (new_id != LOCAL).then(|| new_id.clone());
                        this.new_project_dialog(server, window, cx)
                    })),
            )
            .child(
                Button::new("server-clone")
                    .small()
                    .disabled(!live)
                    .icon(ui::icon(IconName::Download))
                    .label(tr("克隆…"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let server = (clone_id != LOCAL).then(|| clone_id.clone());
                        this.clone_dialog(server, window, cx)
                    })),
            )
            .child(add)
            .into_any_element()
    }

    /// 这次还没连上的服务器：不知道上面有什么（不做缓存，见 2.26 节），给一个「连接」。
    fn render_offline(
        &self,
        key: &str,
        connecting: bool,
        colors: Colors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fg = cx.theme().foreground;
        let id = key.to_string();
        v_flex()
            .items_center()
            .gap(px(8.))
            .py(px(44.))
            .text_color(colors.muted)
            .child(Icon::new(IconName::Plug).size_6())
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg)
                    .child(tr("主机未连接")),
            )
            .child(div().text_xs().child(tr("连接后显示仓库和工作区。")))
            .child(
                Button::new("server-connect-blank")
                    .small()
                    .primary()
                    .icon(ui::icon(IconName::Plug))
                    .label(tr("连接"))
                    .loading(connecting)
                    .disabled(connecting)
                    .on_click(cx.listener(move |this, _, _, cx| this.connect(&id, cx))),
            )
            .into_any_element()
    }

    /// 筛选那一排：全部、各个工作区、未加入，最后「+」新建工作区；选着一个工作区时下面多一条
    /// （重命名、删除）。工作区只是标签：删了它仓库还在。
    fn render_filters(
        &self,
        key: &str,
        filter: &str,
        counts: (usize, usize),
        colors: Colors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let app = self.app.read(cx);
        let hues = app.workspace_hues();
        let workspaces = app.workspaces_on(key).unwrap_or_default();
        let theme = cx.theme();
        let (primary, hover) = (theme.primary, theme.secondary);
        let chip =
            |id: SharedString, mark: Option<Hsla>, label: SharedString, n: usize, to: String| {
                let on = filter == to;
                h_flex()
                    .id(ElementId::Name(id))
                    .flex_none()
                    .h(px(26.))
                    .px(px(10.))
                    .gap(px(6.))
                    .rounded_full()
                    .border_1()
                    .border_color(if on { primary } else { colors.border })
                    .when(on, |chip| {
                        chip.bg(primary.opacity(0.10)).text_color(primary)
                    })
                    .when(!on, |chip| chip.hover(|s| s.bg(hover)))
                    .cursor_pointer()
                    .text_sm()
                    .children(mark.map(|color| ui::hue_mark(color, 8.)))
                    .child(label)
                    .child(
                        div()
                            .text_xs()
                            .text_color(colors.muted)
                            .child(n.to_string()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.filter = to.clone();
                        cx.notify();
                    }))
            };
        let mut row = h_flex().flex_wrap().gap(px(6.)).child(chip(
            "ws-filter-all".into(),
            None,
            tr("全部").into(),
            counts.0,
            String::new(),
        ));
        let mut chosen = None;
        for (ws, name, n) in &workspaces {
            let hue = hues.get(ws).map_or(colors.muted, |slot| ui::hue(*slot, cx));
            if ws.id == filter {
                chosen = Some((ws.clone(), name.clone(), hue));
            }
            row = row.child(chip(
                format!("ws-filter:{}", ws.id).into(),
                Some(hue),
                name.clone().into(),
                *n,
                ws.id.clone(),
            ));
        }
        if !workspaces.is_empty() {
            row = row.child(chip(
                "ws-filter-none".into(),
                None,
                tr("未加入").into(),
                counts.1,
                UNBOUND.to_string(),
            ));
        }
        let machine = key.to_string();
        row = row.child(
            Button::new("ws-filter-new")
                .ghost()
                .small()
                .icon(ui::icon(IconName::Plus))
                .tooltip(tr("新建工作区"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.new_workspace(machine.clone(), None, window, cx)
                })),
        );
        let bar = chosen.map(|(ws, name, hue)| {
            let (rename, delete) = (ws.clone(), ws);
            h_flex()
                .h(px(34.))
                .px(px(12.))
                .gap(px(10.))
                .rounded(px(7.))
                .bg(hover.opacity(0.6))
                .text_sm()
                .child(ui::hue_mark(hue, 8.))
                .child(
                    div()
                        .flex_none()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(colors.muted)
                        .child(tr("工作区只是标签，删除后仓库仍在列表中。")),
                )
                .child(
                    Button::new("ws-rename")
                        .ghost()
                        .xsmall()
                        .label(tr("重命名…"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.rename_workspace(rename.clone(), window, cx)
                        })),
                )
                .child(
                    Button::new("ws-delete")
                        .ghost()
                        .xsmall()
                        .label(tr("删除工作区…"))
                        .text_color(colors.danger)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.delete_workspace(delete.clone(), window, cx)
                        })),
                )
        });
        v_flex()
            .gap(px(8.))
            .child(row)
            .children(bar)
            .into_any_element()
    }

    /// 选中那台上的仓库：上面一行是「仓库」和按钮，下面是仓库和它们的子仓库（默认收着）。`filtered`：
    /// 这台主机自己的列表可以按工作区筛（经它连的别的主机的不筛）。
    fn render_repos(
        &self,
        key: &str,
        colors: Colors,
        compact: bool,
        filtered: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let local = key == LOCAL;
        let (repos, live, writable, jump_only, connecting, open) = {
            let app = self.app.read(cx);
            (
                app.repos_on(key),
                local || app.machine(key).is_some_and(|m| m.live),
                app.writable(key),
                !local && !app.settings.jump_users(key).is_empty(),
                matches!(app.status(key), ConnStatus::Connecting),
                Rc::new(app.tabs().repos.clone()),
            )
        };
        let count = repos.as_ref().map_or(0, Vec::len);
        let bar = self.render_repos_bar(key, count, live, cx);
        let card = v_flex()
            .p(px(4.))
            .border_1()
            .border_color(colors.border)
            .rounded(px(10.))
            .bg(colors.panel);
        let Some(repos) = repos else {
            let blank = self.render_offline(key, connecting, colors, cx);
            return v_flex()
                .gap(px(8.))
                .child(bar)
                .child(card.child(blank))
                .into_any_element();
        };
        // 按工作区筛：全部、某个工作区里的、哪个工作区都不在的
        let filter = match filtered {
            true => self.filter_now(key, cx),
            false => String::new(),
        };
        let (repos, filters, total) = {
            let app = self.app.read(cx);
            let workspaces = app.workspaces_on(key).unwrap_or_default();
            let bound = |entry: &RepoEntry| workspaces.iter().any(|(ws, ..)| holds(app, ws, entry));
            let total = repos.len();
            let unbound = repos.iter().filter(|entry| !bound(entry)).count();
            let chosen = crate::machines::WorkspaceKey::new(key, &filter);
            let repos: Vec<RepoEntry> = repos
                .into_iter()
                .filter(|entry| match filter.as_str() {
                    "" => true,
                    UNBOUND => !bound(entry),
                    _ => holds(app, &chosen, entry),
                })
                .collect();
            (repos, (total, unbound), total)
        };
        let filters = (filtered && live && total > 0)
            .then(|| self.render_filters(key, &filter, filters, colors, cx));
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
                let on_start: crate::presets::OnStart = Rc::new(move |start, _, cx| {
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
                    crate::presets::menu_builder(place, on_start),
                );
                // 不在任何工作区里是「添加到工作区 ▸」；在的话是「打开工作区」，后面跟「添加到其他工作区 ▸」
                let add = crate::ws_links::plain_add(&menu_app);
                let menu = crate::ws_links::context_items(
                    menu, &menu_app, &entry, None, true, &add, window, cx,
                );
                let menu = menu
                    .separator()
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
                    Some(server) if crate::machines::split_relay(server).is_none() => {
                        let path = entry.path.clone();
                        crate::mapping::menu_items(menu, &menu_app, server, &path, true, &path, cx)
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
            terms: Some(Rc::new(|_, entry, _, cx| {
                cx.emit(ManagerEvent::Terminals(entry))
            })),
            menu: Some(menu),
        };
        let mut blocks: Vec<(Block, Vec<AnyElement>)> = Vec::new();
        for (ix, entry) in repos.iter().enumerate() {
            let block = {
                let (app, scan, board) =
                    (self.app.read(cx), self.scan.read(cx), self.board.read(cx));
                let scanned = scan.get(entry).cloned();
                Block {
                    entry: entry.clone(),
                    name: app.repo_name(entry),
                    aside: None,
                    sub_names: crate::repo_rows::sub_names(app, entry, scanned.as_ref()),
                    scanned,
                    loading: scan.pending(entry),
                    offline: !live,
                    folded: !app.settings.unfolded_subs.contains(entry),
                    open: open.clone(),
                    terms: terminal_summary(board, entry),
                    chips: self.repo_chips(entry, colors, cx),
                    hit: None,
                    hit_at: None,
                }
            };
            let (rename, remove) = (entry.clone(), entry.clone());
            let mut actions = vec![
                Button::new(("repo-rename", ix))
                    .ghost()
                    .xsmall()
                    .disabled(!writable)
                    .icon(ui::icon(IconName::Pencil))
                    .tooltip(tr("改显示名称"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.emit(ManagerEvent::Rename(rename.clone()));
                    }))
                    .into_any_element(),
            ];
            if let Some(server) = entry
                .server
                .clone()
                .filter(|server| crate::machines::split_relay(server).is_none())
            {
                let (map_app, path) = (self.app.clone(), entry.path.clone());
                actions.push(
                    Button::new(("repo-map", ix))
                        .ghost()
                        .xsmall()
                        .icon(ui::icon(IconName::Link))
                        .tooltip(tr("映射到本机…"))
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            crate::mapping::map_dialog(
                                map_app.clone(),
                                server.clone(),
                                path.clone(),
                                None,
                                window,
                                cx,
                            )
                        })
                        .into_any_element(),
                );
            }
            actions.push(
                Button::new(("repo-remove", ix))
                    .ghost()
                    .xsmall()
                    .disabled(!writable)
                    .icon(ui::icon(IconName::X))
                    .tooltip(tr("从列表中移除"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.confirm_remove(remove.clone(), window, cx);
                    }))
                    .into_any_element(),
            );
            blocks.push((block, actions));
        }
        let columns = Columns::for_blocks(&blocks, compact);
        let blocks: Vec<AnyElement> = blocks
            .into_iter()
            .enumerate()
            .map(|(ix, (block, actions))| render_block(ix, block, actions, columns, &handlers, cx))
            .collect();
        // 一个仓库都没有（刚连上的主机、刚装好的 Kuai）：下一步的三张卡片，主机上的再列出主目录下
        // 找到的仓库。只用作跳板机的照旧一句话
        if total == 0 && !jump_only {
            return v_flex()
                .gap(px(10.))
                .child(bar)
                .child(self.render_next_steps(key, colors, cx))
                .into_any_element();
        }
        let empty = blocks.is_empty().then(|| {
            div()
                .px(px(10.))
                .py(px(14.))
                .text_sm()
                .text_color(colors.muted)
                .child(match total {
                    0 => tr("仅用作跳板机，暂无仓库。"),
                    _ => tr("没有符合筛选的仓库。"),
                })
        });
        v_flex()
            .gap(px(10.))
            .child(bar)
            .children(filters)
            .child(card.children(empty).children(blocks))
            .into_any_element()
    }

    /// 本机配置的服务器右上角的 ⋯：映射目录到本机、移除。
    fn server_menu(
        &self,
        server: Server,
        repo_count: Option<usize>,
        removal_note: String,
    ) -> AnyElement {
        let menu_app = self.app.clone();
        Button::new(SharedString::from(format!("more-{}", server.id)))
            .small()
            .ghost()
            .icon(ui::icon(IconName::Ellipsis))
            .tooltip(tr("更多"))
            .dropdown_menu(move |menu, _, cx| {
                let (app, remove) = (menu_app.clone(), server.clone());
                let removal_note = removal_note.clone();
                let (map_app, map_server) = (menu_app.clone(), server.clone());
                let mut menu = menu.item(PopupMenuItem::new(tr("映射目录到本机…")).on_click(
                    move |_, window, cx| {
                        crate::mapping::map_dialog(
                            map_app.clone(),
                            map_server.id.clone(),
                            map_server.start_dir.clone().unwrap_or_default(),
                            None,
                            window,
                            cx,
                        )
                    },
                ));
                // 正在转发的端口（终端里点了主机上的 localhost 网址转过来的）：列出来，可以停掉
                let forwards = crate::port_forward::active(&server.id, cx);
                if !forwards.is_empty() {
                    menu = menu.separator();
                    for (port, local) in forwards {
                        let id = server.id.clone();
                        menu = menu.item(
                            PopupMenuItem::new(tf!(
                                "停止转发 {port}（localhost:{local}）",
                                port,
                                local
                            ))
                            .on_click(move |_, _, cx| crate::port_forward::stop(&id, port, cx)),
                        );
                    }
                }
                // 停用：配置留着、不再连它；主机上的终端和定时任务照常
                let (toggle_app, toggle_id, off) =
                    (menu_app.clone(), server.id.clone(), server.disabled);
                menu.separator()
                    .item(
                        PopupMenuItem::new(match off {
                            true => tr("启用主机"),
                            false => tr("停用主机"),
                        })
                        .on_click(move |_, _, cx| {
                            toggle_app
                                .update(cx, |app, cx| app.set_server_disabled(&toggle_id, !off, cx))
                        }),
                    )
                    .item(
                        PopupMenuItem::new(tr("移除…")).on_click(move |_, window, cx| {
                            let (app, id) = (app.clone(), remove.id.clone());
                            // 仓库列表保存在服务器上，不跟着没；这里只是不再连它
                            let repos = match repo_count {
                                Some(n) if n > 0 => {
                                    tf!("{n} 个仓库将从列表移除。", n = n)
                                }
                                _ => String::new(),
                            };
                            confirm(
                                tf!("移除主机 {name}？", name = remove.name),
                                tf!(
                                    "{destination}\n{jump}{repos}主机上的内容不受影响。",
                                    destination = remove.destination,
                                    jump = &removal_note,
                                    repos = repos
                                ),
                                tr("移除主机"),
                                true,
                                window,
                                cx,
                                move |cx| app.update(cx, |app, cx| app.remove_server(&id, cx)),
                            );
                        }),
                    )
            })
            .into_any_element()
    }
}

impl Render for ManagerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(page) = &self.adding {
            return page.clone().into_any_element();
        }
        let theme = cx.theme();
        let colors = Colors {
            muted: theme.muted_foreground,
            border: theme.border,
            danger: theme.danger,
            warning: theme.warning,
            success: theme.success,
            accent: theme.primary,
            panel: theme.sidebar,
        };
        let background = theme.background;
        let viewport = window.viewport_size().width.as_f32();
        let width = crate::repo::sidebar_open(&self.app.read(cx).settings.layout, viewport);
        let selected = self.selected(cx);
        let side = self.render_side(&selected, width, colors, cx);
        let compact = viewport < crate::repo_rows::COMPACT_BELOW;
        // 经这台连的别的主机：一页看完（连接情况、常驻进程、仓库）；这台自己按左边选的那一项
        let relay = selected != self.host_key(cx);
        let mut parts: Vec<AnyElement> = Vec::new();
        if relay || self.section == Section::Conn {
            let (head, failure) = self.render_head(&selected, colors, cx);
            parts.push(head);
            parts.extend(failure.map(|notice| self.render_notice(&selected, notice, colors, cx)));
        }
        if relay || self.section == Section::Daemon {
            // 在运行多久、开机时启动、重启（定时任务要它在）
            match crate::tasks::daemon::render(&self.app, &selected, window, cx) {
                Some(daemon) => parts.push(daemon),
                None if !relay => parts.push(
                    div()
                        .text_sm()
                        .text_color(colors.muted)
                        .child(tr("主机未连接"))
                        .into_any_element(),
                ),
                None => {}
            }
        }
        if relay || self.section == Section::Repos {
            parts.push(self.render_repos(&selected, colors, compact, !relay, cx));
        }
        // 目录映射那一栏自己带标题
        if !relay && self.section == Section::Maps {
            if let Some(server) = self.app.read(cx).server(&selected).cloned() {
                parts.push(crate::mapping::section(&self.app, &server, cx));
            }
        }
        h_flex()
            .size_full()
            .bg(background)
            // 拖左边那一栏的分隔条，见 side_split
            .on_drag_move(cx.listener(
                |this, event: &DragMoveEvent<crate::side_split::DragSide>, window, cx| {
                    crate::side_split::drag(&this.app, event, window, cx);
                    cx.notify();
                },
            ))
            .child(side)
            .child(
                div()
                    .id("server-main")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .child(
                        // 窗口宽的时候内容居中，不然右边空一大块
                        v_flex()
                            .w_full()
                            .max_w(px(960.))
                            .mx_auto()
                            .px(px(28.))
                            .py(px(24.))
                            .gap(px(16.))
                            .children(parts),
                    ),
            )
            .into_any_element()
    }
}
