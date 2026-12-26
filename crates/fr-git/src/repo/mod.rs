//! 仓库标签页。
//!
//! 分 Git、文件两页（标题栏上的切换、Ctrl+Shift+E），每个标签页各记各的：
//! - Git 页：左边是侧栏（仓库的名字、本地修改、所有提交、分支、远程分支、标签、贮藏），
//!   从上到下占满；右边上面是工具栏（当前分支、获取、拉取、推送、贮藏……），下面按侧栏选中的项
//!   显示本地修改（按文件、按块、按行暂存，提交）或提交历史（提交图、详情、改动）。
//! - 文件页：侧栏里是仓库目录的树，右边是打开的文件，能看、能小改、能上传下载，见 [`files`]。
//!
//! 工作区和它的仓库在窗口标题栏下面那一行标签上（`workspace/repo_tabs.rs`），侧栏里只有这个仓库的
//! 内容。收起就整个藏起（标题栏左上角的按钮、Ctrl+Shift+B，或者把分隔条往左拖到头），两页都一样，
//! 见 [`layout`]。
//!
//! 本机仓库和服务器上的仓库共用这一套，经 [`Channel`] 执行 git。
//!
//! 工作区状态、引用、贮藏这些由 kuaid 读好，订阅主题 `repo` 推过来（看得见的标签页才订阅）：仓库
//! 有变化（在编辑器里存了文件、在终端里提交了）就推新的。切回这个窗口、每次写操作之后再请它马上
//! 重读一遍。提交历史的版本（引用、HEAD）变了才重读提交历史。

mod activity;
mod auto_fetch;
mod blame;
mod changes;
mod commit_tree;
mod commit_writer;
mod compare;
mod curate;
mod custom;
mod detached;
mod details;
mod dialogs;
mod diff_grid;
mod diff_search;
mod diff_tools;
mod discard;
mod ext_compare;
mod fetch_state;
mod file_picker;
mod file_tree;
mod files;
mod files_ops;
mod files_view;
mod forges;
mod head;
mod history;
mod hooks;
mod html;
mod image_diff;
mod impact;
mod inline_diff;
mod layout;
mod markdown;
mod menus;
mod merge;
mod multi_commit;
mod ops;
mod output;
mod palette;
mod patch_io;
mod preview;
mod preview_diff;
mod recover;
mod request_new;
mod requests;
mod restore;
mod sheet_grid;
mod sidebar;
mod stage_diff;
mod subs;
mod sweep;
mod terminals;
mod undo;
mod web;
mod worktrees;

pub(crate) use fr_ui::ui::more_tools;
pub use layout::side_hidden;
pub use palette::{
    FILES_MAX, FileAction, PaletteRef, RefAction, RefKind, commands as palette_commands,
};
pub use subs::{PARALLEL, Summary, summarize};

use fr_channel::Channel;
use fr_core::i18n::tr;
use fr_core::refs::Refs;
use fr_core::repo::Snapshot;
use fr_core::state::InProgress;
use fr_core::status::{self, Status};
use fr_core::tf;
use fr_ui::app_state::{AppState, HostConnected};
use fr_ui::settings::RepoEntry;
use fr_ui::ui;
use futures::StreamExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use head::HEAD_HEIGHT;
/// 仓库的订阅断了（仓库目录一度没了、换了，读不了）以后，第一次隔这么久重新订阅；还是订不上就加倍
/// 等，最多等 [`WATCH_RETRY_MAX`]
const WATCH_RETRY_MIN: std::time::Duration = std::time::Duration::from_secs(2);
const WATCH_RETRY_MAX: std::time::Duration = std::time::Duration::from_secs(60);
/// 订阅保持了这么久才断，算是好好用了一阵，下次重订又从最短的等起
const WATCH_STABLE: std::time::Duration = std::time::Duration::from_secs(60);

/// 右边显示什么
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Changes,
    History,
    /// 逐行追溯，盖在上面两个视图之上
    Blame,
    /// 合并编辑器：解决一个文件里的冲突，也是盖在上面
    Merge,
    /// 子仓库总览（仓库目录里面还有别的仓库时才有），见 [`subs`]
    Subs,
    /// 工作树总览，见 [`worktrees`]
    Worktrees,
    /// 比较两端，见 [`compare`]
    Compare,
    /// 合并请求，见 [`requests`]
    Requests,
    /// 找回提交，见 [`recover`]；下半部分的详情和改动和提交历史共用
    Recover,
    /// 整理提交（交互式变基），见 [`curate`]；右边选中提交的改动和提交历史共用
    Curate,
}

/// 显示哪一页（侧栏里的切换，Ctrl+` 来回切）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    /// 侧栏、提交历史、本地修改
    Git,
    /// 仓库目录里的文件
    Files,
}

/// 仓库页发给工作区的事件。
pub enum RepoEvent {
    /// 在新标签页里打开另一个仓库（子模块）
    Open(RepoEntry),
    /// 给这个仓库改名（对话框由主窗口开）
    Rename(RepoEntry),
    /// 到会话页看这个仓库的会话
    Sessions(RepoEntry),
    /// 到会话页的「新建会话」，仓库先填上这个
    NewSession(RepoEntry),
    /// 在这个仓库里新开终端（到会话页开）：开在仓库里的 `dir` 目录，输入 `start`
    NewTerminal {
        entry: RepoEntry,
        dir: String,
        start: Option<fr_ui::presets::Start>,
    },
    /// 在新窗口打开这个仓库
    Window(RepoEntry),
    /// 到会话页看这个会话（详情面板里点的）
    Terminal(fr_term::term_board::TermId),
    /// 批注整理成的话填进会话 `id`（见 [`fr_ui::notes`]）：`notes` 是这个仓库的哪几条，交出去以后删掉
    Fill {
        entry: RepoEntry,
        id: fr_term::term_board::TermId,
        text: String,
        notes: Vec<u64>,
    },
    /// 换了一页（Git、终端、文件）：主窗口记下显示着的是哪一页
    Page,
    /// 按普通目录打开的成了仓库（点了「初始化仓库」、在终端里 `git init`）：主窗口登记进列表
    Inited(RepoEntry),
}

impl EventEmitter<RepoEvent> for RepoView {}

/// 仓库的订阅断了以后的重订（见 [`RepoView::subscription_ended`]）：刷新时马上重订，没有刷新就隔
/// 一会儿自己刷新一次（越订不上隔得越久）。
#[derive(Default)]
struct WatchRetry {
    /// 订阅结束了，还没重新订上
    lost: bool,
    /// 这一次订阅是什么时候开始的
    since: Option<std::time::Instant>,
    /// 这一次自己刷新前等了多久
    delay: std::time::Duration,
    /// 等着自己刷新的任务
    task: Option<Task<()>>,
}

pub struct RepoView {
    entry: RepoEntry,
    app: Entity<AppState>,
    channel: Option<Channel>,
    connecting: bool,
    connect_task: Option<Task<()>>,
    /// 连接失败或读不了仓库的原因
    error: Option<SharedString>,
    /// 不是仓库，按普通目录打开（会话里点到的）：文件页照用，Git 页给「初始化仓库」
    plain: bool,
    /// 正在初始化
    init_task: Option<Task<()>>,
    mode: Mode,
    /// 是不是当前显示的标签页
    visible: bool,
    status: Option<Status>,
    /// 停在一半的合并、变基、挑拣或还原
    in_progress: Option<InProgress>,
    /// 变基停在哪（第几步、是不是停下修改、要不要拆分），见 [`curate`]
    rebase: Option<fr_core::rebase::Paused>,
    /// 拆分停下时，要拆的那个提交改了哪些文件
    split: Option<curate::Split>,
    /// 已经替哪个要拆分的提交把改动放回工作区了：同一个提交只做一次
    split_started: Option<String>,
    /// 拆分的 reset 没做成、已经重试了几次
    split_tries: u8,
    /// 整理提交的视图（开着时 `mode` 是 [`Mode::Curate`]）
    curate: Option<curate::Curate>,
    /// 停在一半时，解决过冲突、还能恢复成冲突状态的文件（见 [`undo`]）
    resolved: std::collections::HashSet<String>,
    resolved_task: Option<Task<()>>,
    refs: Refs,
    /// 配置里的远程（`git remote`）。刚添加、还没获取到分支的远程，远程分支里看不到，这里有
    remote_names: Vec<String>,
    /// 各远程的地址（`remote.<名>.url`）：推出托管平台的网页，见 [`web`]
    remote_urls: Vec<(String, String)>,
    /// 各远程推送用的地址（单独配了 `pushurl` 是它，不然同获取的）
    remote_push_urls: Vec<(String, String)>,
    /// 子模块的路径（相对仓库根）
    submodules: Vec<String>,
    /// 还没读到过状态：第一次读到时有未提交的改动就停在「本地修改」（见 `refresh`）
    first_status: bool,
    blame: Option<blame::BlameView>,
    merge: Option<merge::MergeView>,
    /// 关掉时还没保存的合并编辑（按文件路径）：重新打开同一个文件时接着编辑；文件不再有冲突时丢掉
    merge_drafts: Vec<merge::MergeView>,
    /// 上次读历史时提交历史的版本（[`fr_core::repo::Head::history`]，画着贮藏时加上贮藏），变了才
    /// 重读历史
    history_key: Option<String>,
    /// 仓库的订阅；流结束（仓库目录没了或换了、连接断了）后任务也结束。看不见时不订阅
    repo_task: Option<Task<()>>,
    watch_retry: WatchRetry,
    /// 推来了、还没用上的一份：切走了、正在做写操作时先留着
    parked: Option<Snapshot>,
    /// 改动的文件太多，「本地修改」只列了前面的（[`fr_core::repo::Head::files_truncated`]）
    pub(super) files_truncated: bool,
    /// 请 kuaid 马上重读（[`Self::refresh`]）
    reread_task: Option<Task<()>>,
    /// 从哪个工作区打开的（工作区页上打开的、会话页里列在哪个工作区下面）：侧栏顶上的工作区按钮
    /// 先写它，在几个工作区里时菜单里它排第一
    home_hint: Option<fr_ui::machines::WorkspaceKey>,
    history: history::History,
    changes: changes::Changes,
    sidebar: sidebar::Sidebar,
    /// 正在执行的写操作；同一时间只做一个
    op: Option<SharedString>,
    /// 它什么时候开始的（见 [`head::BUSY_AFTER`]）
    op_since: Option<std::time::Instant>,
    /// 写操作期间占着这个仓库的「正在写」（见 [`ops::Writing`]）：别的页面同时写同一个仓库会被挡住
    op_writing: Option<ops::Writing>,
    op_task: Option<Task<()>>,
    /// 获取、拉取、推送的进度（git 标准错误的最后一行）；有它说明正在做的这一步可以取消
    op_progress: Option<SharedString>,
    /// 提交时钩子说的最后一行：只是显示，这一步不能取消
    op_live: Option<SharedString>,
    /// 往这里发一下，正在做的联网操作就停下
    op_cancel: Option<futures::channel::oneshot::Sender<()>>,
    /// 还没开始做：等自动获取让路
    op_queued: bool,
    /// 执行过的 git 命令和它们的结果
    activity: activity::Log,
    auto_fetch: auto_fetch::AutoFetch,
    /// 上次获取：工具栏上分支名下面那一行
    fetch: fetch_state::FetchState,
    /// 底部的「输出」：联网操作的完整输出
    output: output::Output,
    /// 上一次丢弃：撤销用（见 `discard.rs`）
    discarded: Option<discard::Discarded>,
    /// 写做了一半没成时 kuaid 给的结果（已改文件的撤销记录），只在交给 `on_done` 时有
    partial: Option<serde_json::Value>,
    /// 窗口内容区的大小，每帧更新；各块的大小按它收
    viewport: Size<Pixels>,
    /// 显示的是 Git 页还是文件页
    page: Page,
    /// 主窗口的实时终端列表（这个仓库的会话从这里读）
    terminals: terminals::Terminals,
    /// 文件页：目录树和打开的文件
    files: files::Files,
    /// 这是哪个根仓库的子仓库；平常打开的仓库没有
    sub_of: Option<subs::SubOf>,
    /// 详情面板开着（顶栏右边的按钮；浮在内容上，不记）
    details_open: bool,

    /// 仓库目录里面的仓库，和进过的那些（子仓库、工作树）的页面
    subs: subs::Subs,
    /// 这个仓库的工作树
    worktrees: worktrees::Worktrees,
    /// 比较：两端、文件清单、选中文件的改动
    compare: compare::Compare,
    /// 自动写提交说明
    writer: commit_writer::Writer,
    /// 合并请求和检查：读到的、各处的小牌
    forges: forges::Forges,
    /// 「合并请求」页
    requests: requests::Requests,
    /// 找回提交：HEAD 和各分支移动过的记录
    recover: recover::Recover,
    /// 看改动时忽略空白（这个标签页里三处共用，不存盘），见 [`diff_tools`]
    ignore_ws: bool,
    /// 并排对比时改动区不够宽、暂以上下排显示，用户点了「仍然并排」（这个标签页里三处共用，不存盘；
    /// 再点一次「并排」按钮就清掉），见 [`diff_tools`]
    split_forced: bool,
    /// 改动视图上一次画出来多宽（本地修改、提交详情、比较各记各的，见
    /// [`RepoView::width_guard`]）
    diff_seen: [diff_tools::Drawn; 3],
    /// 在改动中搜索：三处各一个搜索条，见 [`diff_search`]
    diff_search: diff_search::DiffSearches,
    _subscriptions: Vec<Subscription>,
}

impl RepoView {
    pub fn new(
        entry: RepoEntry,
        app: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (changes, mut subscriptions) = changes::Changes::new(window, cx);
        // 切回这个窗口时刷新：用户多半刚在编辑器或终端里改过文件
        subscriptions.push(cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() && this.visible {
                this.refresh(cx);
            }
        }));
        // 所在的电脑断开以后在后台连回来了：跟着接上
        subscriptions.push(cx.subscribe(&app, |this, _, event: &HostConnected, cx| {
            this.host_connected(&event.0, cx)
        }));
        // 还在连：连不上要重试时「正在连接」那句话跟着写第几次
        subscriptions.push(cx.observe(&app, |this, _, cx| {
            if this.channel.is_none() && this.error.is_none() {
                cx.notify();
            }
            this.openers_changed(cx);
            this.previews_changed(cx);
            // 连上了、在主机上指定了平台
            this.sync_forges(cx);
        }));
        let (history, history_subscriptions) = history::History::new(window, cx);
        subscriptions.extend(history_subscriptions);
        let (sidebar, sidebar_subscription) = sidebar::Sidebar::new(window, cx);
        subscriptions.push(sidebar_subscription);
        let (files, files_subscription) = files::Files::new(window, cx);
        subscriptions.push(files_subscription);
        let (subs, subs_subscription) = subs::Subs::new(window, cx);
        subscriptions.push(subs_subscription);
        let (compare, compare_subscription) = compare::Compare::new(window, cx);
        subscriptions.push(compare_subscription);
        let writer = commit_writer::Writer::new(window, cx);
        let (requests, requests_subscription) = requests::Requests::new(window, cx);
        subscriptions.push(requests_subscription);
        let picked = app
            .read(cx)
            .settings
            .memo(&entry)
            .map(|memo| memo.forge_remote.clone());
        let forges = forges::Forges::new(&entry.path, &picked.unwrap_or_default(), cx);
        let (recover, recover_subscription) = recover::Recover::new(window, cx);
        subscriptions.push(recover_subscription);
        let (diff_search, search_subscriptions) = diff_search::DiffSearches::new(window, cx);
        subscriptions.extend(search_subscriptions);
        let mut this = Self {
            entry,
            app,
            channel: None,
            connecting: false,
            connect_task: None,
            error: None,
            plain: false,
            init_task: None,
            mode: Mode::History,
            visible: false,
            status: None,
            in_progress: None,
            rebase: None,
            split: None,
            split_started: None,
            split_tries: 0,
            curate: None,
            resolved: Default::default(),
            resolved_task: None,
            refs: Refs::default(),
            remote_names: Vec::new(),
            remote_urls: Vec::new(),
            remote_push_urls: Vec::new(),
            submodules: Vec::new(),
            first_status: true,
            blame: None,
            merge: None,
            merge_drafts: Vec::new(),
            history_key: None,
            repo_task: None,
            watch_retry: WatchRetry::default(),
            parked: None,
            files_truncated: false,
            reread_task: None,
            home_hint: None,
            history,
            changes,
            sidebar,
            op: None,
            op_writing: None,
            op_since: None,
            op_task: None,
            op_progress: None,
            op_live: None,
            op_cancel: None,
            op_queued: false,
            activity: activity::Log::default(),
            auto_fetch: auto_fetch::AutoFetch::new(cx),
            fetch: fetch_state::FetchState::default(),
            output: output::Output::default(),
            discarded: None,
            partial: None,
            viewport: window.viewport_size(),
            page: Page::Git,
            terminals: terminals::Terminals::default(),
            files,
            sub_of: None,
            details_open: false,
            subs,
            worktrees: worktrees::Worktrees::default(),
            compare,
            writer,
            forges,
            requests,
            recover,
            ignore_ws: false,
            split_forced: false,
            diff_seen: Default::default(),
            diff_search,
            _subscriptions: subscriptions,
        };
        // 失败的命令记进诊断的「最近的错误」时写上是哪个仓库
        this.activity.name = this
            .entry
            .path
            .rsplit(['/', '\\'])
            .find(|part| !part.is_empty())
            .unwrap_or_default()
            .to_string();
        // 测试开关：FR_TEST_VIEW=changes 打开仓库时直接显示本地修改
        if std::env::var("FR_TEST_VIEW").is_ok_and(|v| v == "changes") {
            this.show_changes(cx);
        }
        this.follow_board(cx);
        this.connect(cx);
        this
    }

    /// 根仓库里的一个子仓库的页面（见 [`subs`]）：和平常的仓库页一样，侧栏里多一个返回按钮。
    fn new_sub(
        entry: RepoEntry,
        app: Entity<AppState>,
        of: subs::SubOf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::new(entry, app, window, cx);
        this.sub_of = Some(of);
        this
    }

    /// 取通道：本机仓库马上就有，服务器上的仓库要等连接。连上后读状态和历史。
    fn connect(&mut self, cx: &mut Context<Self>) {
        let channel = self.app.update(cx, |app, cx| {
            app.channel_for(self.entry.server.as_deref(), cx)
        });
        self.connecting = true;
        self.error = None;
        self.connect_task = Some(cx.spawn(async move |this, cx| {
            let result = channel.await;
            this.update(cx, |this, cx| {
                this.connecting = false;
                match result {
                    Ok(channel) => {
                        this.channel = Some(channel.clone());
                        this.renew_views(channel, cx);
                        this.refresh(cx);
                        this.scan_subs(cx);
                    }
                    Err(err) => this.error = Some(err),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// 换了连接：正看着的图片、预览对比建的时候存着旧的，给它们换上。
    fn renew_views(&mut self, channel: Channel, cx: &mut Context<Self>) {
        let single = self.history.single_preview();
        let previews = [&self.changes.preview, &self.compare.preview, &single];
        for view in previews.into_iter().flatten() {
            view.update(cx, |view, cx| view.set_channel(channel.clone(), cx));
        }
        let shown = self.history.image.as_ref().map(|(_, view)| view.clone());
        let images = [&self.changes.image, &self.compare.image, &shown];
        for view in images.into_iter().flatten() {
            view.update(cx, |view, cx| view.set_channel(channel.clone(), cx));
        }
    }

    /// 所在的电脑（重新）连上了（断网、睡眠以后在后台连回来，见 `AppState::schedule_reconnect`）：
    /// 连接断了、连不上停着的重新连，看不见的切过来时再连（见 [`Self::refresh`]）；断开时停下的终端
    /// （程序还在那台的 kuaid 里跑）接回去，不用按 Enter。
    fn host_connected(&mut self, key: &str, cx: &mut Context<Self>) {
        if self
            .entry
            .server
            .as_deref()
            .unwrap_or(fr_ui::machines::LOCAL)
            != key
        {
            return;
        }
        let dead = match &self.channel {
            Some(Channel::Remote(conn)) => !conn.is_alive(),
            Some(_) => false,
            None => true,
        };
        if self.entry.server.is_some() && dead && !self.connecting && self.visible {
            self.connect(cx);
        }
    }

    /// 订阅仓库（kuaid 读好的工作区状态、引用、贮藏……）：先来整份，之后有变化来新的整份，见
    /// [`Self::on_snapshot`]。只在看得见时订阅，见 [`Self::apply_visibility`]。
    fn subscribe_repo(&mut self, channel: &Channel, cx: &mut Context<Self>) {
        let mut stream = channel.repo_watch(&self.entry.path, false);
        let (channel, path) = (channel.clone(), self.entry.path.clone());
        self.parked = None;
        self.watch_retry.lost = false;
        self.watch_retry.since = Some(std::time::Instant::now());
        self.watch_retry.task = None;
        self.repo_task = Some(cx.spawn(async move |this, cx| {
            let mut failure = None;
            while let Some(item) = stream.next().await {
                match item {
                    Ok(snapshot) => {
                        let applied = this.update(cx, |this, cx| this.on_snapshot(snapshot, cx));
                        if applied.is_err() {
                            return;
                        }
                    }
                    Err(err) => failure = Some(err),
                }
            }
            let mut plain = false;
            if let Some(err) = &failure {
                log::info!("仓库订阅结束：{err:#}");
                plain = (channel.repo_locate(&path).await).is_ok_and(|found| found.root.is_none());
            }
            this.update(cx, |this, cx| this.subscription_ended(failure, plain, cx))
                .ok();
        }));
    }

    /// 切走了：不再订阅，切回来时重新订阅（那时读到的就是最新的）。
    pub(crate) fn unsubscribe_repo(&mut self) {
        self.repo_task = None;
        self.parked = None;
        self.watch_retry.task = None;
    }

    /// 订阅结束了。主机的连接断了就按现在的设置重连（改了主机设置时也会主动断开）。读不了（仓库目录
    /// 没了、换了，kuaid 太旧、起不来）的说出原因；连接断了的不带错误（见 [`fr_channel::RepoStream`]），
    /// 不说；不是仓库的（`plain`）按普通目录显示。都是隔一会儿重新订阅，越订不上隔得越久。
    fn subscription_ended(
        &mut self,
        failure: Option<anyhow::Error>,
        plain: bool,
        cx: &mut Context<Self>,
    ) {
        if matches!(&self.channel, Some(Channel::Remote(conn)) if !conn.is_alive()) {
            self.watch_retry.lost = true;
            self.refresh(cx);
            return;
        }
        if plain {
            self.become_plain(cx);
        } else if let Some(err) = failure {
            self.error = Some(format!("{err:#}").into());
        }
        let retry = &mut self.watch_retry;
        retry.lost = true;
        let stable = retry
            .since
            .is_some_and(|since| since.elapsed() >= WATCH_STABLE);
        retry.delay = if stable || retry.delay.is_zero() {
            WATCH_RETRY_MIN
        } else {
            (retry.delay * 2).min(WATCH_RETRY_MAX)
        };
        let delay = retry.delay;
        retry.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |this, cx| {
                if this.visible && this.watch_retry.lost {
                    this.refresh(cx);
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// 不是仓库（会话里点到的目录、`.git` 删了的）：原来读到的都不算了。打开时就知道的由外面先说，
    /// 不等订阅失败。
    pub fn become_plain(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        if self.plain {
            return;
        }
        self.plain = true;
        self.status = None;
        self.in_progress = None;
        self.refs = Refs::default();
        self.forges.reset(&self.entry.path);
        self.history_key = None;
        self.first_status = true;
        self.files_status_changed(cx);
    }

    /// 是不是按普通目录打开的（不是仓库）。
    pub fn is_plain(&self) -> bool {
        self.plain
    }

    /// Git 页的「初始化仓库」：在这个目录里 `git init`，成了接着订阅，读到了就是平常的仓库页。
    fn init_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let dir = self.entry.path.clone();
        self.init_task = Some(cx.spawn_in(window, async move |this, cx| {
            let made = fr_ui::open_dir::init(&channel, &dir).await;
            this.update_in(cx, |this, window, cx| {
                this.init_task = None;
                match made {
                    Ok(_) => this.refresh(cx),
                    Err(err) => fr_ui::shell::report(Err(err), window, cx),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// 推来了一份。切走了、正在做写操作时先留着（做完、切回来时 [`Self::refresh`] 用上）。
    fn on_snapshot(&mut self, snapshot: Snapshot, cx: &mut Context<Self>) {
        if !self.visible || self.op.is_some() {
            self.parked = Some(snapshot);
            return;
        }
        self.apply_snapshot(snapshot, cx);
    }

    /// 切换标签页时由工作区调用；切到这个标签页时刷新。
    /// 进到了子仓库里时，可见的是那个子仓库的页面，根仓库自己不算。
    /// 这一页是哪个仓库。
    pub fn entry(&self) -> &RepoEntry {
        &self.entry
    }

    /// 显示着的是文件页（不是 Git 页）。
    pub fn on_files(&self) -> bool {
        self.page == Page::Files
    }

    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.subs.tab_visible = visible;
        self.apply_visibility(cx);
    }

    /// 要看最新的：没连上的连，没订阅的订（第一份就是最新的），留着的那份用上，再请 kuaid 马上重读
    /// 一遍（写完以后、切回窗口时；`.git/config` 这类监听不到的也读得到），变了的推过来。看不见的
    /// 标签页不订阅，切过来时再说。
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_with(true, cx);
    }

    /// 同 [`Self::refresh`]；`reread` 为假时订阅着就不再请 kuaid 重读（写完：kuaid 回话前已经重读、
    /// 推过来了）。
    fn refresh_with(&mut self, reread: bool, cx: &mut Context<Self>) {
        // 服务器连接断了：重新连，连上后会再刷新
        if let Some(Channel::Remote(conn)) = &self.channel
            && !conn.is_alive()
        {
            self.channel = None;
        }
        let Some(channel) = self.channel.clone() else {
            if !self.connecting {
                self.connect(cx);
            }
            return;
        };
        // git 太旧，提交详情这些用不了：直接说清楚，不让它们一样样地报 git 的错
        if let Some(have) = fr_core::git::too_old(channel.git_version()) {
            let (major, minor, _) = fr_core::git::MIN_VERSION;
            let need = format!("{major}.{minor}");
            let place = self.place(cx);
            let text = tf!(
                "{place} · Git {have}（最低 {need}）。请升级 Git 后重启 Kuai。",
                place,
                have,
                need
            );
            self.error = Some(text.into());
            cx.notify();
            return;
        }
        if !self.visible {
            return;
        }
        if self.repo_task.is_none() || self.watch_retry.lost {
            self.subscribe_repo(&channel, cx);
            return;
        }
        if let Some(snapshot) = self.parked.take() {
            self.apply_snapshot(snapshot, cx);
        }
        if !reread {
            return;
        }
        let reread = channel.repo_refresh(&self.entry.path);
        self.reread_task = Some(cx.spawn(async move |_, _| {
            if let Err(err) = reread.await {
                log::warn!("重读仓库失败：{err:#}");
            }
        }));
    }

    /// 用上推来的一份：工作区状态、引用和贮藏、工作树、子模块、远程；提交历史的版本变了重读历史。
    fn apply_snapshot(&mut self, snapshot: Snapshot, cx: &mut Context<Self>) {
        let Snapshot {
            head,
            status: parsed,
            refs,
            worktrees,
            submodules,
            remotes,
        } = snapshot;
        self.error = None;
        if std::mem::take(&mut self.plain) {
            cx.emit(RepoEvent::Inited(self.entry.clone()));
        }
        self.in_progress = head.op;
        self.files_truncated = head.files_truncated;
        self.submodules = submodules;
        self.remote_urls = (remotes.iter())
            .filter_map(|(name, remote)| Some((name.clone(), remote.url.clone()?)))
            .collect();
        self.remote_push_urls = (remotes.iter())
            .filter_map(|(name, remote)| Some((name.clone(), remote.push_url.clone()?)))
            .collect();
        self.remote_names = remotes.iter().map(|(name, _)| name.clone()).collect();
        self.forges.remotes = remotes;
        self.forges.version = head.history.clone();
        self.forges.ticks += 1;
        self.set_worktrees(worktrees, cx);
        // 刚打开的仓库有未提交的改动：停在「本地修改」，不用再去找。用户已经点到别处（侧栏
        // 选了别的、换了视图）就不动；藏起来的未跟踪文件不算
        let hide = self.app.read(cx).settings.hide_untracked;
        let changed = parsed.entries.iter().any(|e| {
            e.staged.is_some()
                || (e.unstaged.is_some() && !(hide && e.unstaged == Some(status::Kind::Untracked)))
        });
        let untouched =
            self.mode == Mode::History && self.sidebar.selected == sidebar::SideItem::History;
        // 还没有提交的新仓库：提交列表是空的，停在「本地修改」，下一步就是在那里提交
        let unborn = parsed.head.is_none();
        let first = std::mem::take(&mut self.first_status);
        self.apply_status(parsed, cx);
        if first && (changed || unborn) && untouched {
            self.show_changes(cx);
        }
        self.set_rebase_state(head.rebase.clone(), cx);
        self.read_resolved(cx);
        self.files_status_changed(cx);
        let old_refs = std::mem::replace(&mut self.refs, refs);
        self.remap_sidebar_selection(&old_refs, cx);
        self.compare_refreshed(cx);
        // 提交历史只含分支、远程分支、标签和 HEAD，这些都没变（`history`）就不用重读；提交图里画着
        // 贮藏时贮藏变了（改了说明也算）也要重读
        let mut key = head.history;
        if self.graph_options(cx).0 {
            key.push('\n');
            key.push_str(&fr_core::refs::stash_key(&self.refs.stashes));
        }
        if self.history_key.as_ref() != Some(&key) {
            self.history_key = Some(key);
            self.reload_history(cx);
            self.recover_refs_changed(cx);
        }
        self.saw_fetch_head(head.fetched);
        self.sync_forges(cx);
        cx.notify();
    }

    /// 设置里的 Tab 宽度变了：看着的改动（本地修改、提交详情）重新读，照新的宽度排。
    pub fn tab_width_changed(&mut self, cx: &mut Context<Self>) {
        self.changes.mark_stale();
        self.load_file_diff(cx);
        self.reload_details(cx);
    }

    /// 重读状态和提交历史（F5 和「刷新」按钮）。
    pub fn refresh_now(&mut self, cx: &mut Context<Self>) {
        self.refresh(cx);
        if self.status.is_some() {
            self.reload_history(cx);
        }
        match self.mode {
            Mode::Subs => self.load_sub_summaries(cx),
            Mode::Worktrees => self.load_worktree_summaries(cx),
            Mode::Recover => self.load_recover(cx),
            Mode::Requests => self.refresh_requests(cx),
            _ => {}
        }
    }

    /// 换了界面语言时由主窗口调用。大部分文字每次重画都重新取，自己会变；
    /// 输入框里的提示文字、存在状态里的几句话是建的时候定的，这里重新设一遍。
    pub fn language_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.retranslate_sidebar(window, cx);
        self.retranslate_history(window, cx);
        self.retranslate_changes(window, cx);
        self.retranslate_subs(window, cx);
        self.retranslate_compare(window, cx);
        self.retranslate_files(window, cx);
        self.retranslate_recover(window, cx);
        self.writer.retranslate(window, cx);
        self.diff_search.retranslate(window, cx);
        cx.notify();
    }

    /// 比上游多几个、少几个提交（左栏仓库列表用）；还没读到、没有上游是 0。
    pub fn ahead_behind(&self) -> (u32, u32) {
        match (&self.error, &self.status) {
            (None, Some(status)) => (status.ahead, status.behind),
            _ => (0, 0),
        }
    }

    /// 工作区里有几个文件有没提交的改动（标签页上的小点、侧栏「本地修改」后面的数字用）。
    /// 状态读失败时不知道有几个，算 0：不留着上一次的数字。
    pub fn change_count(&self) -> usize {
        match self.error {
            Some(_) => 0,
            None => self.status.as_ref().map_or(0, |s| s.entries.len()),
        }
    }

    /// 有没解决的冲突。
    pub fn conflicted(&self) -> bool {
        self.error.is_none()
            && (self.status.iter().flat_map(|status| &status.entries))
                .any(|entry| entry.unstaged == Some(fr_core::status::Kind::Conflicted))
    }

    /// Ctrl+F：在正看着的东西里找，不为了找东西换到别的页面、别的视图。
    ///
    /// - 文件页：在打开着的文件里查找（编辑器自带的查找条）；没有打开文本文件时把焦点放到
    ///   按名称过滤文件的框里。
    /// - Git 页：合并编辑器里手工编辑时在编辑器里查找；逐行追溯里没有查找，不动（原来会被
    ///   换到提交历史，正解着的冲突、看着的追溯就不见了）；子仓库总览是它的过滤框；正在看改动
    ///   （本地修改里选了文件、比较，或者焦点在提交的改动里）就在改动里搜；其余的是提交历史的
    ///   搜索框。
    ///
    /// 1.16.1 以前不管在哪一页都切到 Git 页去搜提交：文件页上写着「Ctrl+F 在文件中查找」，按了
    /// 却跳走。
    pub fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.page {
            Page::Files => self.find_in_file(window, cx),
            Page::Git => match self.mode {
                Mode::Merge => self.find_in_merge(window, cx),
                Mode::Blame | Mode::Curate => {}
                Mode::Subs => self.focus_subs_filter(window, cx),
                Mode::Requests => self.requests.filter().focus_handle(cx).focus(window, cx),
                _ => {
                    if !self.find_in_diff(window, cx) {
                        self.focus_search(window, cx);
                    }
                }
            },
        }
    }

    /// 仓库在哪：本机或服务器名（经别的服务器连的是它在那台服务器上的名字）。
    fn place(&self, cx: &App) -> String {
        let machine = fr_ui::machines::machine_of(&self.entry);
        self.app.read(cx).machine_name(machine).to_string()
    }

    /// 写给人看的位置：经别的服务器连的写明经由哪台（「B · 经由 A」）。
    fn place_label(&self, cx: &App) -> String {
        let place = self.place(cx);
        match self
            .entry
            .server
            .as_deref()
            .and_then(fr_ui::machines::split_relay)
        {
            Some((via, _)) => tf!(
                "{place} · 经由 {via}",
                place,
                via = self.app.read(cx).machine_name(via)
            ),
            None => place,
        }
    }

    /// 快捷键做的 Git 操作（设置 → 快捷键 → Git），和点工具栏上的按钮一样：仓库还没读好、读状态
    /// 出错时不做；没有改动不能贮藏、没有贮藏不能弹出，说明原因。
    pub fn git_shortcut(&mut self, op: GitShortcut, window: &mut Window, cx: &mut Context<Self>) {
        let ready = self.channel.is_some() && self.status.is_some() && self.error.is_none();
        if !ready {
            return;
        }
        match op {
            GitShortcut::Fetch => self.fetch(window, cx),
            GitShortcut::Pull => self.pull(ops::PullMode::Default, window, cx),
            GitShortcut::Push => self.push(window, cx),
            GitShortcut::Stash => {
                let has_changes = self
                    .status
                    .as_ref()
                    .is_some_and(|st| !st.entries.is_empty());
                // 没有改动、没有贮藏时按了不动
                if has_changes {
                    self.stash_dialog(window, cx);
                }
            }
            GitShortcut::Pop => {
                if !self.refs.stashes.is_empty() {
                    self.stash_pop_latest(window, cx);
                }
            }
            GitShortcut::Branch => self.new_branch_dialog(window, cx),
        }
    }
}

/// 「打开」菜单的前一半：把仓库交给外面的终端、VS Code、资源管理器（后一半是托管平台的网页）。
pub fn open_in_items(
    menu: gpui_kit::component::menu::PopupMenu,
    dir: &str,
    via: &Option<SharedString>,
    server: &Option<fr_ui::settings::Server>,
    app: &Entity<AppState>,
    cx: &mut Context<gpui_kit::component::menu::PopupMenu>,
) -> gpui_kit::component::menu::PopupMenu {
    let dir = dir.to_string();
    {
        {
            let (a, b, c) = (dir.clone(), dir.clone(), dir.clone());
            if let Some(via) = &via {
                return menu
                    .item(PopupMenuItem::new(tr("在外部终端中打开（ssh）")).disabled(true))
                    .item(PopupMenuItem::new(tr("在 VS Code 中打开（Remote-SSH）")).disabled(true))
                    .label(tf!("经由 {via} 连接的仓库不支持以上两项。", via = via));
            }
            match server.clone() {
                // 服务器上的仓库：终端经 ssh 登录，VS Code 走 Remote-SSH
                Some(server) => {
                    let dest2 = server.destination.clone();
                    let server_id = server.id.clone();
                    let menu = menu
                        .item(PopupMenuItem::new(tr("在外部终端中打开（ssh）")).on_click(
                            move |_, window, cx| {
                                let result = fr_ui::shell::open_terminal_ssh(&server, &a);
                                fr_ui::shell::report(result, window, cx);
                            },
                        ))
                        .item(
                            PopupMenuItem::new(tr("在 VS Code 中打开（Remote-SSH）")).on_click(
                                move |_, window, cx| {
                                    let result = fr_ui::shell::open_vscode_remote(&dest2, &b);
                                    fr_ui::shell::report(result, window, cx);
                                },
                            ),
                        )
                        .separator();
                    // 映射到本机了：可以直接交给本机的资源管理器、VS Code；没有就给映射的入口
                    match app.read(cx).local_path(&server_id, &c) {
                        Some(local) => {
                            let code = local.clone();
                            menu.item(
                                PopupMenuItem::new(fr_ui::shell::open_folder_label()).on_click(
                                    move |_, window, cx| {
                                        let result = fr_ui::shell::open_folder(&local);
                                        fr_ui::shell::report(result, window, cx)
                                    },
                                ),
                            )
                            .item(
                                PopupMenuItem::new(tr("用本机 VS Code 打开")).on_click(
                                    move |_, window, cx| {
                                        let result = fr_ui::shell::open_vscode(&code);
                                        fr_ui::shell::report(result, window, cx)
                                    },
                                ),
                            )
                        }
                        None => fr_ui::mapping::menu_items(menu, app, &server_id, &c, true, &c, cx),
                    }
                }
                None => menu
                    .item(PopupMenuItem::new(tr("在外部终端中打开")).on_click(
                        move |_, window, cx| {
                            fr_ui::shell::report(fr_ui::shell::open_terminal(&a), window, cx)
                        },
                    ))
                    .item(PopupMenuItem::new(tr("在 VS Code 中打开")).on_click(
                        move |_, window, cx| {
                            fr_ui::shell::report(fr_ui::shell::open_vscode(&b), window, cx)
                        },
                    ))
                    .item(
                        PopupMenuItem::new(fr_ui::shell::open_folder_label()).on_click(
                            move |_, window, cx| {
                                fr_ui::shell::report(fr_ui::shell::open_folder(&c), window, cx)
                            },
                        ),
                    ),
            }
        }
    }
}

impl RepoView {
    /// 合并、变基、挑拣、还原停在一半时的横幅：说明状态，给出继续、跳过、中止。
    ///
    /// 变基不只因为冲突停下：整理提交里的「停下修改」「拆分」、清单里的 `break` 也停，这时没有冲突、
    /// 也没有暂存的改动，原来一律说成「此提交没有改动，请跳过」并且点不了「继续」。按变基目录里记的
    /// 分开说（见 [`curate`]）。
    fn render_in_progress(&self, state: InProgress, cx: &mut Context<Self>) -> impl IntoElement {
        #[derive(Clone, Copy, PartialEq)]
        enum Stop {
            Conflict,
            /// 要拆分的提交，改动还没放回工作区
            SplitPending,
            Split,
            Edit,
            /// 清单里的 `break`，或者清单里的命令没通过
            Listed,
            Empty,
            Resolved,
        }
        let theme = cx.theme();
        let (warning, muted, hover) = (theme.warning, theme.muted_foreground, theme.list_hover);
        let entries = self
            .status
            .as_ref()
            .map(|s| s.entries.as_slice())
            .unwrap_or(&[]);
        let conflicts = entries
            .iter()
            .filter(|e| e.unstaged == Some(status::Kind::Conflicted))
            .count();
        let idle = self.op.is_none();
        let staged = entries.iter().any(|e| e.staged.is_some());
        // 已跟踪文件里没暂存的改动：停下修改、拆分时有它，`rebase --continue` 不肯往下走
        let unstaged = entries
            .iter()
            .filter(|e| {
                e.unstaged.is_some_and(|kind| {
                    kind != status::Kind::Untracked && kind != status::Kind::Conflicted
                })
            })
            .count();
        let paused = self.rebase.as_ref().filter(|_| state == InProgress::Rebase);
        let stop = if conflicts > 0 {
            Stop::Conflict
        } else if paused.is_some_and(|p| p.split_pending()) {
            Stop::SplitPending
        } else if paused.is_some_and(|p| p.splitting()) {
            Stop::Split
        } else if paused.is_some_and(|p| p.amend.is_some()) {
            Stop::Edit
        } else if paused.is_some_and(|p| p.stopped.is_none()) {
            Stop::Listed
        } else if !staged && state != InProgress::Merge {
            // 没有冲突、也没有暂存的改动：这个提交在当前分支上不带来任何改动（内容已经有了）
            Stop::Empty
        } else {
            Stop::Resolved
        };
        let go = if state == InProgress::Merge {
            tr("提交合并")
        } else {
            tr("继续")
        };
        let stopped: String = paused
            .and_then(|p| p.stopped.as_deref())
            .map(|id| id.chars().take(8).collect())
            .unwrap_or_default();
        // 「整理提交」起的变基叫「整理」
        let name = self.op_name(state);
        let left = self.split_left();
        // 第二句（灰字）：还差什么才能继续
        let mut more: Option<String> = None;
        let text: String = match stop {
            Stop::Conflict => tf!(
                "{name}已暂停：{conflicts} 个文件有冲突。请在「本地修改」中解决后点击「{go}」。",
                name,
                conflicts,
                go
            ),
            // 还没读到变基目录：认不出是不是整理，不写操作名
            Stop::SplitPending => tf!("整理已暂停：正在恢复 {id} 的改动…", id = stopped),
            Stop::Split => {
                more = Some(match (left, unstaged > 0 || staged) {
                    (0, false) => tr("改动已全部提交。").into(),
                    (0, true) => tr("还有改动未提交。").into(),
                    (left, _) => tf!("{left} 个文件有未提交改动。", left),
                });
                tf!(
                    "整理已暂停：{id} 的改动已恢复至「本地修改」。请分批提交后继续。",
                    id = stopped
                )
            }
            Stop::Edit => {
                if unstaged > 0 {
                    more = Some(tf!(
                        "{unstaged} 个文件有未暂存改动。请暂存或丢弃。",
                        unstaged
                    ));
                }
                tf!(
                    "{name}已暂停于 {id}。暂存改动后点击「继续」，即可并入该提交。",
                    name,
                    id = stopped
                )
            }
            Stop::Listed => {
                if unstaged > 0 {
                    more = Some(tf!(
                        "{unstaged} 个文件有未暂存改动。请暂存或丢弃。",
                        unstaged
                    ));
                }
                // 改说明那行被提交钩子拒绝：git 不会重跑，继续就保留旧说明
                if paused.is_some_and(|p| p.reword_failed) {
                    more = Some(tr("钩子拒绝新说明。继续将保留原说明。").into());
                }
                tf!("{name}已按清单暂停。", name)
            }
            Stop::Empty => tf!("{name}已暂停：提交内容已存在。", name),
            Stop::Resolved if state == InProgress::Merge => {
                tr("冲突已全部解决。说明留空时使用默认说明。").into()
            }
            Stop::Resolved => tf!("{name}已暂停：冲突已全部解决。", name),
        };
        let can_go = idle
            && match stop {
                Stop::Conflict | Stop::SplitPending | Stop::Empty => false,
                Stop::Split => left == 0 && unstaged == 0 && !staged,
                Stop::Edit | Stop::Listed => unstaged == 0,
                Stop::Resolved => true,
            };
        // 停下修改、拆分、清单里的暂停没有「正在重放的提交」可跳：跳过会把已经放上去的提交丢掉
        let can_skip = state != InProgress::Merge
            && matches!(stop, Stop::Conflict | Stop::Empty | Stop::Resolved);
        let step = paused.and_then(|p| p.step).filter(|(_, total)| *total > 1);
        h_flex()
            .min_h(px(38.))
            .flex_none()
            .ml(px(8.))
            .mr(px(14.))
            .mb(px(8.))
            .pl(px(12.))
            .pr(px(8.))
            .py(px(4.))
            .gap(px(9.))
            .rounded(px(12.))
            .bg(hover)
            .text_size(ui::text_px(13.))
            .child(
                Icon::new(IconName::GitMerge)
                    .size(px(16.))
                    .flex_none()
                    .text_color(warning),
            )
            .when_some(step, |bar, (done, total)| {
                bar.child(div().flex_none().text_color(muted).child(tf!(
                    "步骤 {done}/{total}",
                    done,
                    total
                )))
            })
            // 窗口窄的时候折成几行：这里写的是下一步该做什么，不能用省略号截掉
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .child(text)
                    .when_some(more, |d, more| {
                        d.child(div().text_xs().text_color(muted).child(more))
                    }),
            )
            .child(
                ui::note_button(Button::new("op-continue").primary(), go)
                    .disabled(!can_go)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.continue_in_progress(state, window, cx)
                    })),
            )
            .when(can_skip, |bar| {
                bar.child(
                    ui::note_button(Button::new("op-skip").ghost(), tr("跳过此提交"))
                        .disabled(!idle)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.skip_in_progress(state, window, cx)
                        })),
                )
            })
            .child(
                ui::note_button(Button::new("op-abort").ghost(), tr("中止"))
                    .disabled(!idle)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.abort_in_progress(state, window, cx)
                    })),
            )
    }

    fn render_placeholder(
        &self,
        text: SharedString,
        error: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let color = if error {
            theme.danger
        } else {
            theme.muted_foreground
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                div()
                    .max_w(px(640.))
                    .text_sm()
                    .text_color(color)
                    .child(text),
            )
            .when(error, |d| {
                // 连不上主机：旁边多一个「诊断…」，逐步查是哪一步出的问题
                let server = self.entry.server.clone().filter(|_| self.channel.is_none());
                d.child(
                    h_flex()
                        .gap_2()
                        .child(Button::new("retry").small().label(tr("重试")).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.error = None;
                                this.history_key = None;
                                this.refresh(cx);
                            }),
                        ))
                        .when_some(server, |row, server| {
                            row.child(
                                Button::new("diagnose")
                                    .small()
                                    .icon(ui::icon(IconName::Stethoscope))
                                    .label(tr("诊断…"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        // 诊断连上了：这一页借这个连接重新读取
                                        let view = cx.entity().downgrade();
                                        let retry: fr_ui::diagnose::Connected =
                                            std::rc::Rc::new(move |cx: &mut App| {
                                                view.update(cx, |this, cx| {
                                                    if this.channel.is_none() {
                                                        this.error = None;
                                                        this.history_key = None;
                                                        this.refresh(cx);
                                                    }
                                                })
                                                .ok();
                                            });
                                        fr_ui::diagnose::Diagnose::open(
                                            this.app.clone(),
                                            &server,
                                            Some(retry),
                                            window,
                                            cx,
                                        )
                                    })),
                            )
                        }),
                )
            })
            .into_any_element()
    }

    /// 不是仓库的目录的 Git 页：说一声，带「初始化仓库」。主目录不给初始化（多半是点错了，整个主目录
    /// 变成仓库很难收拾）。
    fn render_not_repo(&self, channel: &Channel, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let home = fr_ui::open_dir::is_home(channel, &self.entry.path);
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .px(px(24.))
            .child(
                Icon::new(IconName::Folder)
                    .size(px(28.))
                    .text_color(muted)
                    .mb(px(4.)),
            )
            .child(div().text_color(fg).child(tr("此目录不是 Git 仓库")))
            .child(
                div()
                    .max_w(px(640.))
                    .text_sm()
                    .text_color(muted)
                    .child(self.entry.path.clone()),
            )
            .when(!home, |body| {
                body.child(
                    div().mt(px(10.)).child(
                        Button::new("repo-init")
                            .small()
                            .primary()
                            .label(tr("初始化仓库"))
                            .tooltip(tr("初始化不影响现有文件"))
                            .loading(self.init_task.is_some())
                            .disabled(self.init_task.is_some())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.init_here(window, cx)),
                            ),
                    ),
                )
            })
            .into_any_element()
    }

    /// Git 页的右边：工具栏，停在一半的操作的横幅，下面是本地修改或提交历史。
    fn render_git_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.mode != Mode::Requests {
            self.forget_request(window, cx);
        }
        let main = if let Some(channel) = self.channel.clone().filter(|_| self.plain) {
            self.render_not_repo(&channel, cx)
        } else if self.channel.is_none() {
            match self.error.clone() {
                Some(err) => self.render_placeholder(err, true, cx),
                None => {
                    let machine = fr_ui::machines::machine_of(&self.entry);
                    let text = match self.app.read(cx).retrying(machine) {
                        Some(retry) => tf!(
                            "正在重试连接 {cx}（{retry}/{total}）…",
                            cx = self.place(cx),
                            retry,
                            total = fr_ui::app_state::CONNECT_RETRIES
                        ),
                        None => tf!("正在连接 {cx}…", cx = self.place(cx)),
                    };
                    self.render_placeholder(text.into(), false, cx)
                }
            }
        } else if let Some(err) = self.error.clone() {
            // 读状态失败：手上的是上一次的状态，接着显示的话看着正常、还能对它暂存丢弃。换成带
            // 「重试」的说明（原来只有从没读到过时才这样，之后的失败只在工具栏上截着显示）
            self.render_placeholder(err, true, cx)
        } else if self.status.is_none() {
            self.render_placeholder(tr("正在读取仓库状态…").into(), false, cx)
        } else {
            match self.mode {
                Mode::Changes => self.render_changes(cx),
                Mode::History => self.render_history(cx),
                Mode::Blame => self.render_blame(cx),
                Mode::Merge => self.render_merge(cx),
                Mode::Subs => self.render_subs(cx),
                Mode::Worktrees => self.render_worktrees(cx),
                Mode::Compare => self.render_compare(cx),
                Mode::Requests => self.render_requests(window, cx),
                Mode::Recover => self.render_history(cx),
                Mode::Curate => self.render_curate(cx),
            }
        };
        let banner = self
            .in_progress
            .map(|state| self.render_in_progress(state, cx).into_any_element());
        let output = self.render_output(cx);
        let details = self.details_open.then(|| self.render_details(cx));
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(self.render_head(cx))
            .children(banner)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(main)
                    .children(details),
            )
            .children(output)
            .into_any_element()
    }
}

/// 右边看内容的那一块圆角的面（改动、提交详情……）：比底色高一点，里面竖着排。外面右边、下面让开
/// [`SHEET_GAP`]。
pub(super) fn sheet(cx: &App) -> Div {
    v_flex()
        .size_full()
        .rounded(px(14.))
        .bg(ui::tones(cx).sheet)
        .overflow_hidden()
}

/// 见 [`sheet`]
pub(super) const SHEET_GAP: f32 = 10.;

/// 快捷键直接做的几个 Git 操作（见 [`RepoView::git_shortcut`]）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitShortcut {
    Fetch,
    Pull,
    Push,
    Stash,
    Pop,
    Branch,
}

thread_local! {
    /// 窗口窄于 [`COMPACT_TOOLBAR_BELOW`]：工具栏只留图标。主窗口每次画之前记下
    static COMPACT_TOOLBAR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 窗口窄于这么多时工具栏只留图标，名字写在悬停提示里
const COMPACT_TOOLBAR_BELOW: f32 = 1000.;

/// 工具栏现在是不是只留图标。
pub(crate) fn compact_toolbar() -> bool {
    COMPACT_TOOLBAR.with(|compact| compact.get())
}

/// 按窗口的宽度记下工具栏要不要只留图标（画之前调）。
pub(crate) fn note_window_width(width: f32) {
    COMPACT_TOOLBAR.with(|compact| compact.set(width < COMPACT_TOOLBAR_BELOW));
}

impl Render for RepoView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 进到了子仓库、别的工作树里：整个页面是它的
        if let Some(sub) = self.active_sub() {
            return div().size_full().child(sub).into_any_element();
        }
        self.tick_bench(window, cx);
        self.viewport = window.viewport_size();
        note_window_width(f32::from(self.viewport.width));
        self.forget_narrow_open(cx);
        self.drop_stale_curate();
        self.sync_split(window, cx);
        let sizes = self.sizes(cx);
        self.history.set_layout(self.content_viewport(), sizes);
        self.focus_blame_if_new(window, cx);
        self.sync_files(window, cx);
        self.sync_commit_placeholder(window, cx);
        self.forges.begin_frame();
        let right = match self.page {
            Page::Git => self.render_git_page(window, cx),
            Page::Files => self.render_files_page(window, cx),
        };
        h_flex()
            .size_full()
            // 拖分隔条：不管鼠标拖到哪一块上面，都由这里按位置算大小
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<layout::DragSplit>, _, cx| {
                    this.drag_split(event, cx)
                }),
            )
            .children(self.render_sidebar(cx))
            .child(right)
            .children(self.render_forge_card(cx))
            .into_any_element()
    }
}
