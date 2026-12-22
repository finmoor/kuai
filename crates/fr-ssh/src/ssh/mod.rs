//! SSH 页（标题栏第四格）：窗口的那台主机上保存的主机，和从它连出去的终端。设计见
//! `docs/design/ssh/`（第五版）。
//!
//! 左栏：顶上「新建连接」「快捷命令」「密钥」，下面是这台主机上开着的 SSH 终端，按连的主机归拢；
//! 主机那一行悬停出「+」（再开一个终端）。右边：主机页（[`hosts`]：搜索、分组筛选、卡片、详情）、
//! 添加和编辑主机的表单（[`form`]）、快捷命令页（[`snippets`]）、密钥页（[`keys`]）、终端。主机页和
//! 表单时左栏缩一半，分组栏滑出叠在上面（[`SshPage::render_left`]）。
//!
//! 终端是发起连接的那台电脑的 kuaid 里的一个会话，里面跑 ssh（见 kuaid 的 `sshx`），所以关掉
//! Kuai、换一台电脑连上来它都还在。画面用 [`TerminalView`]；连接中、连不上、断开三种样子由这一页
//! 盖在画面上画（[`TerminalView::ssh_state`]）。远程的 shell 正常结束的终端自己从左栏去掉；连不上、
//! 断开的留着，可以重新连接。终端顶栏的「终端 / 文件」换成这台主机的文件（[`files`]，一台主机一份，
//! 它的终端都没了就不留）。
//!
//! 数据（主机表在哪、密码存哪）见 [`data`]。

use std::collections::{HashMap, HashSet};

use fr_core::i18n::{tr, trc};
use fr_core::protocol::Leg;
use fr_core::tf;
use fr_term::term_board::{Row, TermBoard, TermId, free_number};
use fr_term::terminal::{self, Launch, SshLaunch, SshState, TerminalView};
use fr_ui::app_state::{AppState, HostConnected};
use fr_ui::machines::LOCAL;
use fr_ui::settings::{Target, TermSlot};
use fr_ui::side_row::{self, FOLDER_HEIGHT, INDENT, ROW_HEIGHT, ROW_RADIUS};
use fr_ui::ui;
use futures::FutureExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

pub(crate) mod data;
mod detail;
mod export;
mod files;
mod form;
mod forwards;
mod hosts;
mod import;
mod keys;
mod nav;
mod route;
mod snippets;
mod split;
mod sync;
mod table;
mod transfer;
mod upload;

use files::{FilesEvent, FilesView};
use fr_core::store::Host;
pub(crate) use keys::{fallback as key_fallback, key_name, key_picker};
pub(crate) use route::{choices as route_choices, picker as route_picker};

/// 顶栏的高度（和会话页一样）
const HEAD_HEIGHT: f32 = 48.;
/// 左栏不拖时的宽度：只放导航和 SSH 终端，比会话页的窄（拖过的单独记在 `Layout::ssh_sidebar`）
const SIDE_DEFAULT: f32 = 200.;
/// 左栏最窄
const SIDE_MIN: f32 = 150.;
/// 分组栏（主机页叠在左栏上的卡片，见 [`SshPage::render_left`]）的宽度
const GROUPS_WIDTH: f32 = 236.;
/// 分组栏压住左栏右边多宽
const GROUPS_OVERLAP: f32 = 14.;
/// 有分组栏时左栏缩到一半，最窄这么宽
const SIDE_HALF_MIN: f32 = 128.;
/// 有分组栏时左栏里终端行的缩进（整宽时是 [`INDENT`]）
const NARROW_INDENT: f32 = 22.;
/// 分组栏滑出、收回的弹簧：临界阻尼，不回弹，约 0.3 秒到位
const GROUPS_SPRING: SpringConfig = SpringConfig::new(400., 40., 1.);
/// 离开主机页后分组树再画这么久，让弹簧把它收完
const GROUPS_LEAVE: std::time::Duration = std::time::Duration::from_millis(600);

/// 右边显示着什么。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Scene {
    Hosts,
    Form,
    Term,
    Forwards,
    Snippets,
    Keys,
}

/// 这一页手里的一个终端画面。
struct Tab {
    slot: TermSlot,
    view: Entity<TerminalView>,
    _watch: Subscription,
}

/// 左栏里终端那一行的状态。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mark {
    Connecting,
    On,
    Failed,
    Lost,
    /// 够不着发起连接的那台电脑
    Offline,
}

impl Mark {
    fn of(state: &SshState) -> Mark {
        match state {
            SshState::Connecting { .. } => Mark::Connecting,
            SshState::Ready => Mark::On,
            SshState::Failed(_) => Mark::Failed,
            SshState::Lost(_) | SshState::Ended(_) => Mark::Lost,
            SshState::Offline => Mark::Offline,
        }
    }

    /// 没有画面接着的终端：照列表里读到的。
    fn of_row(row: &Row) -> Mark {
        let connected = row.ssh.as_ref().is_some_and(|brief| brief.connected);
        match (row.online, row.alive, connected) {
            (false, ..) => Mark::Offline,
            (true, true, true) => Mark::On,
            (true, true, false) => Mark::Connecting,
            (true, false, true) => Mark::Lost,
            (true, false, false) => Mark::Failed,
        }
    }
}

/// 左栏里的一行终端。
#[derive(Clone)]
struct Line {
    slot: TermSlot,
    /// kuaid 里的哪个会话；没连上、已经结束的没有
    id: Option<TermId>,
    name: SharedString,
    mark: Mark,
    /// 「记录输出」开着：记到哪个文件
    record: Option<SharedString>,
}

/// 左栏里一台主机和它的终端。
struct HostLines {
    id: String,
    name: SharedString,
    color: Hsla,
    lines: Vec<Line>,
}

pub struct SshPage {
    app: Entity<AppState>,
    board: Entity<TermBoard>,
    /// 窗口的那台主机：主机表保存在它上面，由它发起连接
    home: String,
    scene: Scene,
    focus: FocusHandle,
    visible: bool,
    search: Entity<InputState>,
    /// 主机页左边分组树选中的一项
    filter: hosts::Filter,
    /// 分组树里收起的分组
    collapsed: HashSet<String>,
    /// 拖着主机卡片停在分组树的哪一项上
    drop_target: Option<hosts::Filter>,
    /// 上一帧有分组栏
    layered: bool,
    /// 离开主机页时分组栏收回的动画放到什么时候（见 [`GROUPS_LEAVE`]）
    groups_leave: Option<std::time::Instant>,
    /// 主机页选中的主机（右边的详情）
    picked: Option<String>,
    /// 主机页按住 Ctrl 多选的主机：两台以上才有，右边是多选的面板（见 [`split`]）
    picks: Vec<String>,
    /// 上一下单击的是哪张卡片（见 [`Self::double_click`]）
    armed: Option<String>,
    group_form: Option<hosts::GroupForm>,
    /// 顶上「已同步」的情况（见 [`sync`]）
    sync: sync::Sync,
    form: Option<Entity<form::FormPage>>,
    /// 快捷命令页里新建、编辑的那一行
    snippet_draft: Option<snippets::Draft>,
    keys: keys::Keys,
    forwards: forwards::Forwards,
    tabs: Vec<Tab>,
    /// 右边显示着的终端
    shown: Option<TermSlot>,
    /// 并排着的终端（2～4 个，从左到右）；空的是没并排（见 [`split`]）
    split: Vec<TermSlot>,
    /// 并排时的「同时输入」
    broadcast: bool,
    /// 终端右边的详情面板开着（见 [`detail`]）
    detail: bool,
    /// 正盯着的那台主机的负载
    load: Option<detail::Load>,
    /// 「负载」里「占用最多的进程」展开着，按什么排
    load_top: bool,
    load_by: crate::load::By,
    screen: crate::load::OnScreen,
    /// 右边显示的是那台主机的文件，不是终端
    filing: bool,
    /// 各台主机的文件（按主机 id），点过「文件」、往终端里拖过文件才有
    files: HashMap<String, Entity<FilesView>>,
    /// 文件正拖在哪个终端上面（见 [`upload`]）
    drop_over: Option<TermSlot>,
    /// 「在终端中打开」开的终端从哪个目录开始
    start_dirs: HashMap<TermSlot, String>,
    /// 请 kuaid 结束了、列表里还没去掉的
    ending: Vec<TermId>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for SshPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// 主机的地址写成 `用户名@地址`，不是 22 的端口跟在后面。
pub(crate) fn where_text(destination: &str) -> String {
    let target = Target::parse(destination);
    let port = match target.port.as_str() {
        "" | "22" => String::new(),
        port => format!(":{port}"),
    };
    match target.user.is_empty() {
        true => format!("{}{port}", target.host),
        false => format!("{}@{}{port}", target.user, target.host),
    }
}

/// 主机的色块：分组的颜色垫底，上面一个主机图标。
fn host_chip(color: Hsla, size: f32) -> Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size * 0.3))
        .bg(color.opacity(0.16))
        .text_color(color)
        .flex()
        .items_center()
        .justify_center()
        .child(Icon::new(IconName::Server).size(px(size * 0.6)))
}

/// `#rrggbb` 读成颜色。
fn hex_color(text: &str) -> Option<Hsla> {
    let hex = text.strip_prefix('#').filter(|hex| hex.len() == 6)?;
    Some(rgb(u32::from_str_radix(hex, 16).ok()?).into())
}

impl SshPage {
    pub fn new(
        app: Entity<AppState>,
        board: Entity<TermBoard>,
        home: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr("搜索主机或输入 用户名@主机地址"))
        });
        let subscriptions = vec![
            cx.observe_in(&app, window, |this, _, window, cx| {
                this.check_near(cx);
                this.drop_removed(window, cx);
                cx.notify()
            }),
            cx.observe_in(&board, window, |this, _, window, cx| {
                this.forget_ended(cx);
                this.prune_files(window, cx);
                cx.notify()
            }),
            // 发起连接的那台电脑连回来了：停着的终端自己接上
            cx.subscribe(&app, |this, _, event: &HostConnected, cx| {
                if event.0 == this.home {
                    for tab in &this.tabs {
                        tab.view.update(cx, |view, cx| view.host_back(cx));
                    }
                }
            }),
            cx.subscribe_in(
                &search,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.search_enter(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
        ];
        Self {
            app,
            board,
            home,
            scene: Scene::Hosts,
            focus: cx.focus_handle(),
            visible: false,
            search,
            filter: hosts::Filter::All,
            collapsed: HashSet::new(),
            drop_target: None,
            layered: false,
            groups_leave: None,
            picked: None,
            picks: Vec::new(),
            armed: None,
            group_form: None,
            sync: Default::default(),
            form: None,
            snippet_draft: None,
            keys: keys::Keys::default(),
            forwards: forwards::Forwards::default(),
            tabs: Vec::new(),
            shown: None,
            split: Vec::new(),
            broadcast: false,
            detail: false,
            load: None,
            load_top: false,
            load_by: Default::default(),
            screen: Default::default(),
            filing: false,
            files: HashMap::new(),
            drop_over: None,
            start_dirs: HashMap::new(),
            ending: Vec::new(),
            _subscriptions: subscriptions,
        }
    }

    /// 窗口换了主机：主机表、终端都换成它的。
    pub fn set_host(&mut self, home: String, cx: &mut Context<Self>) {
        if home == self.home {
            return;
        }
        self.home = home;
        self.scene = Scene::Hosts;
        self.tabs.clear();
        self.shown = None;
        self.filing = false;
        self.files.clear();
        self.start_dirs.clear();
        self.picked = None;
        self.picks.clear();
        self.split.clear();
        self.broadcast = false;
        self.drop_load();
        self.group_form = None;
        self.form = None;
        self.snippet_draft = None;
        self.keys = keys::Keys::default();
        // 监听在这台电脑上的那几条跟着停
        self.forwards = forwards::Forwards::default();
        self.filter = hosts::Filter::All;
        self.collapsed.clear();
        cx.notify();
    }

    /// 换了界面语言：搜索框里的提示文字重新设一遍。
    pub fn language_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |state, cx| {
            let hint = tr("搜索主机或输入 用户名@主机地址");
            state.set_placeholder(hint, window, cx)
        });
    }

    /// 这一页显示出来了。
    pub fn shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.visible = true;
        // 这台主机的主机表要连着才读得到
        let home = self.home.clone();
        self.app
            .update(cx, |app, cx| drop(app.ssh_connect(&home, cx)));
        self.focus_scene(window, cx);
        if self.scene == Scene::Forwards {
            self.watch_forwards(window, cx);
        }
        cx.notify();
    }

    pub fn hidden(&mut self, cx: &mut Context<Self>) {
        self.visible = false;
        self.drop_load();
        cx.notify();
    }

    /// 焦点放到右边显示着的东西上：终端、搜索框。
    fn focus_scene(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.scene {
            Scene::Term => {
                let files = self.shown_files().filter(|_| self.filing);
                let view = (self.shown.as_ref())
                    .and_then(|slot| self.tab(slot))
                    .map(|tab| tab.view.clone());
                match (files, view) {
                    (Some(files), _) => files.focus_handle(cx).focus(window, cx),
                    (None, Some(view)) => view.focus_handle(cx).focus(window, cx),
                    (None, None) => self.focus.focus(window, cx),
                }
            }
            Scene::Hosts => self.search.focus_handle(cx).focus(window, cx),
            Scene::Form => {}
            Scene::Forwards | Scene::Snippets | Scene::Keys => self.focus.focus(window, cx),
        }
    }

    /// 页顶写的「保存在哪台主机」：别的主机的窗口里才写。
    fn kept_note(&self, cx: &App) -> Option<SharedString> {
        (!self.is_local()).then(|| tf!("保存在 {home}", home = self.home_name(cx)).into())
    }

    /// 窗口的那台主机的名字（「本机」，或者主机名）。
    fn home_name(&self, cx: &App) -> SharedString {
        self.app.read(cx).machine_name(&self.home)
    }

    fn is_local(&self) -> bool {
        self.home == LOCAL
    }

    fn tab(&self, slot: &TermSlot) -> Option<&Tab> {
        self.tabs.iter().find(|tab| tab.slot == *slot)
    }

    /// 主机的颜色：它分组的颜色（没设的沿用上级）；没分组是灰的。
    fn host_color(&self, host: Option<&Host>, cx: &App) -> Hsla {
        let muted = cx.theme().muted_foreground;
        let Some(group) = host.and_then(|host| host.group.as_deref()) else {
            return muted;
        };
        let groups = self.app.read(cx).ssh_groups(&self.home);
        let tree = fr_core::store::GroupTree(&groups);
        match tree.get(group) {
            Some(_) => hosts::group_color(tree, group, cx),
            None => muted,
        }
    }

    // ---- 终端 ----

    /// 终端的名字：起过的名字，没起过是「终端 N」。
    fn term_name(row: Option<&Row>, number: u32) -> SharedString {
        match row.filter(|row| row.named) {
            Some(row) => row.label.clone(),
            None => tf!("终端 {n}", n = number.to_string()).into(),
        }
    }

    /// 这台主机上的 SSH 终端（列表里读到的，去掉正在结束的）。
    fn rows(&self, cx: &App) -> Vec<Row> {
        let mut rows = self.board.read(cx).ssh_rows(&self.home);
        rows.retain(|row| !self.ending.contains(&row.id));
        rows
    }

    /// 请 kuaid 结束的那几个从列表里去掉了：不用再记。
    fn forget_ended(&mut self, cx: &App) {
        if self.ending.is_empty() {
            return;
        }
        let listed = self.board.read(cx).ssh_rows(&self.home);
        self.ending
            .retain(|id| listed.iter().any(|row| row.id == *id));
    }

    /// 主机表里已经没有的主机（移除了）：这一页手里它的终端不留。主机表还没读到时不动。
    fn drop_removed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        if app.machine(&self.home).is_none() {
            return;
        }
        let hosts = app.ssh_hosts(&self.home);
        let gone: Vec<TermSlot> = (self.tabs.iter())
            .filter(|tab| {
                data::host_of(&tab.slot.entry)
                    .is_some_and(|id| !hosts.iter().any(|host| host.id == id))
            })
            .map(|tab| tab.slot.clone())
            .collect();
        for slot in gone {
            self.tabs.retain(|tab| tab.slot != slot);
            self.leave(&slot, window, cx);
        }
    }

    /// 左栏列的：列表里读到的终端，加上这一页手里还留着的（正在连、没连上、断开了的）。
    fn lines(&self, cx: &App) -> Vec<HostLines> {
        let rows = self.rows(cx);
        let mut lines: Vec<(String, Line)> = Vec::new();
        for row in &rows {
            let Some(host) = data::host_of(&row.entry) else {
                continue;
            };
            let slot = row.slot();
            let mark = match self.tab(&slot) {
                Some(tab) => Mark::of(&tab.view.read(cx).ssh_state()),
                None => Mark::of_row(row),
            };
            // 记录输出的文件：有画面的看它收到的最新一份，没有的看列表里的
            let brief = (self.tab(&slot)).and_then(|tab| tab.view.read(cx).ssh_brief());
            let record = (brief.or(row.ssh.as_ref()))
                .and_then(|brief| brief.record.clone())
                .map(SharedString::from);
            let line = Line {
                id: Some(row.id.clone()),
                name: Self::term_name(Some(row), row.number),
                slot,
                mark,
                record,
            };
            lines.push((host.to_string(), line));
        }
        for tab in &self.tabs {
            if lines.iter().any(|(_, line)| line.slot == tab.slot) {
                continue;
            }
            let Some(host) = data::host_of(&tab.slot.entry) else {
                continue;
            };
            let line = Line {
                slot: tab.slot.clone(),
                id: None,
                name: Self::term_name(None, tab.slot.number),
                mark: Mark::of(&tab.view.read(cx).ssh_state()),
                record: None,
            };
            lines.push((host.to_string(), line));
        }
        // 按主机表里的先后。表里已经没有的主机（刚移除，终端正在结束）不列；主机表还没读到时
        // 排在后面
        let loaded = self.app.read(cx).machine(&self.home).is_some();
        let hosts = self.app.read(cx).ssh_hosts(&self.home);
        let mut order: Vec<String> = hosts.iter().map(|host| host.id.clone()).collect();
        for (host, _) in &lines {
            if !order.contains(host) {
                order.push(host.clone());
            }
        }
        order
            .into_iter()
            .filter_map(|id| {
                let mut mine: Vec<Line> = lines
                    .iter()
                    .filter(|(host, _)| *host == id)
                    .map(|(_, line)| line.clone())
                    .collect();
                if mine.is_empty() {
                    return None;
                }
                mine.sort_by_key(|line| line.slot.number);
                let host = hosts.iter().find(|host| host.id == id);
                if host.is_none() && loaded {
                    return None;
                }
                Some(HostLines {
                    name: match host {
                        Some(host) => host.name.clone().into(),
                        None => id.clone().into(),
                    },
                    color: self.host_color(host, cx),
                    id,
                    lines: mine,
                })
            })
            .collect()
    }

    /// 主机 `id` 开着的终端（序号）。
    fn numbers(&self, id: &str, cx: &App) -> Vec<u32> {
        let entry = data::entry(&self.home, id);
        let mut numbers: Vec<u32> = (self.rows(cx).iter())
            .filter(|row| row.entry == entry)
            .map(|row| row.number)
            .collect();
        for tab in self.tabs.iter().filter(|tab| tab.slot.entry == entry) {
            if !numbers.contains(&tab.slot.number) {
                numbers.push(tab.slot.number);
            }
        }
        numbers.sort_unstable();
        numbers
    }

    /// 「连接」「打开」：这台主机有开着的终端就显示第一个，没有就开一个。显示的那个没连上、断开了
    /// 就再连一次（多半是刚改完主机的设置回来）。
    pub(crate) fn connect_host(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let number = self.numbers(id, cx).first().copied().unwrap_or(1);
        let slot = TermSlot {
            entry: data::entry(&self.home, id),
            number,
        };
        let stopped = self.tab(&slot).is_some_and(|tab| {
            let state = tab.view.read(cx).ssh_state();
            matches!(state, SshState::Failed(_) | SshState::Lost(_))
        });
        self.select(slot.clone(), window, cx);
        if stopped {
            self.reconnect(&slot, window, cx);
        }
    }

    /// 给主机 `id` 再开一个终端。
    pub(crate) fn open_terminal(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let number = free_number(&self.numbers(id, cx));
        let slot = TermSlot {
            entry: data::entry(&self.home, id),
            number,
        };
        self.select(slot, window, cx);
    }

    /// 「在终端中打开」：给主机 `id` 再开一个终端，登录后先进 `dir`。
    fn open_terminal_in(
        &mut self,
        id: &str,
        dir: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let number = free_number(&self.numbers(id, cx));
        let slot = TermSlot {
            entry: data::entry(&self.home, id),
            number,
        };
        self.start_dirs.insert(slot.clone(), dir);
        self.select(slot, window, cx);
    }

    // ---- 文件 ----

    /// 显示着的终端连的那台主机的文件（点过「文件」才有）。
    fn shown_files(&self) -> Option<Entity<FilesView>> {
        let host = data::host_of(&self.shown.as_ref()?.entry)?;
        self.files.get(host).cloned()
    }

    /// 顶栏的「终端 / 文件」。
    fn set_filing(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let host = (self.shown.as_ref())
            .and_then(|slot| data::host_of(&slot.entry))
            .map(str::to_string);
        let Some(host) = host else {
            return;
        };
        if on {
            self.ensure_files(&host, window, cx);
        }
        self.filing = on;
        self.focus_scene(window, cx);
        cx.notify();
    }

    /// 显示着的终端现在的目录（从标题里认）报给它那台主机的文件：开着「跟随终端目录」的跟着进去。
    fn report_dir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(files) = self.shown_files() else {
            return;
        };
        if !files.read(cx).following() {
            return;
        }
        let title = (self.shown.as_ref())
            .and_then(|slot| self.tab(slot))
            .and_then(|tab| tab.view.read(cx).title());
        let Some(dir) = title.as_deref().and_then(files::title_dir) else {
            return;
        };
        let dir = dir.to_string();
        files.update(cx, |files, cx| files.follow_dir(&dir, window, cx));
    }

    /// 终端都没了的主机，文件不留（正在传的跟着停下）。编辑的副本有改动没传回去的留着，说一声在哪。
    fn prune_files(&mut self, window: &mut Window, cx: &mut App) {
        if self.files.is_empty() {
            return;
        }
        let rows = self.rows(cx);
        let tabs = &self.tabs;
        let mut kept = Vec::new();
        self.files.retain(|host, view| {
            let mine = |entry: &fr_ui::settings::RepoEntry| data::host_of(entry) == Some(host);
            let live = rows.iter().any(|row| mine(&row.entry))
                || tabs.iter().any(|tab| mine(&tab.slot.entry));
            if !live {
                kept.extend(view.read(cx).unsynced_copies());
            }
            live
        });
        for path in kept {
            let text = tf!("修改未传回主机，副本保留在 {path}", path = path.display());
            window.push_notification(Notification::warning(text).autohide(false), cx);
        }
    }

    /// 右边显示这个终端，焦点进去。
    fn select(&mut self, slot: TermSlot, window: &mut Window, cx: &mut Context<Self>) {
        self.show(slot, window, cx);
        self.focus_scene(window, cx);
    }

    /// 右边显示这个终端，焦点不动（左栏上按 ↑↓ 时）：手里没有它的画面就建一个（kuaid 里有同名的
    /// 会话是接上，没有就连过去）。
    fn show(&mut self, slot: TermSlot, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_tab(&slot, window, cx);
        self.shown = Some(slot);
        self.filing = false;
        self.scene = Scene::Term;
        self.form = None;
        self.group_form = None;
        cx.notify();
    }

    fn ensure_tab(&mut self, slot: &TermSlot, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab(slot).is_some() {
            return;
        }
        let Some(host) = data::host_of(&slot.entry).map(str::to_string) else {
            return;
        };
        let (app, home) = (self.app.clone(), self.home.clone());
        let dir = self.start_dirs.get(slot).cloned();
        let key = terminal::session_key(&slot.entry.path, slot.number);
        let view = cx.new(|cx| {
            TerminalView::new(
                move |cx| {
                    let connecting = app.update(cx, |app, cx| app.ssh_connect(&home, cx));
                    Ok(Launch {
                        connect: connecting.boxed_local(),
                        key: key.clone(),
                        cwd: String::new(),
                        shell: Vec::new(),
                        fallback: None,
                        first: None,
                        worktree: None,
                        made: None,
                        archive: None,
                        ssh: Some(SshLaunch {
                            host: host.clone(),
                            secrets: Default::default(),
                            dir: dir.clone(),
                        }),
                    })
                },
                window,
                cx,
            )
        });
        // 程序打印的本地地址在 SSH 主机上：不在本机直接打开
        view.update(cx, |view, _| view.set_ssh_links());
        // 「同时输入」：这个终端里敲的字交给这一页，由它送进并排的其余几个（见 `split`）
        let (page, from) = (cx.entity().downgrade(), slot.clone());
        view.update(cx, |view, _| {
            view.on_typed(std::rc::Rc::new(move |typed, cx| {
                let (page, from, typed) = (page.clone(), from.clone(), typed.clone());
                // 这时终端的画面正被占着：等它放手再送
                cx.defer(move |cx| {
                    page.update(cx, |this, cx| this.typed_in(&from, &typed, cx))
                        .ok();
                });
            }))
        });
        // 拖进来的文件：传到终端所在的目录（见 `upload`）
        let (page, from) = (cx.entity().downgrade(), slot.clone());
        view.update(cx, |view, _| {
            view.on_dropped(std::rc::Rc::new(move |paths, window, cx| {
                let (page, from) = (page.clone(), from.clone());
                // 这时终端的画面正被占着：等它放手再做
                window.defer(cx, move |window, cx| {
                    page.update(cx, |this, cx| this.dropped(&from, paths, window, cx))
                        .ok();
                });
            }))
        });
        let watch = cx.observe_in(&view, window, |this, view, window, cx| {
            this.tab_changed(&view, window, cx)
        });
        self.tabs.push(Tab {
            slot: slot.clone(),
            view,
            _watch: watch,
        });
    }

    /// 终端的状态变了：远程的 shell 正常结束的不留，别的重画。
    fn tab_changed(
        &mut self,
        view: &Entity<TerminalView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let slot = (self.tabs.iter())
            .find(|tab| tab.view == *view)
            .map(|tab| tab.slot.clone());
        if let Some(slot) = slot
            && matches!(view.read(cx).ssh_state(), SshState::Ended(_))
        {
            self.tabs.retain(|tab| tab.slot != slot);
            self.start_dirs.remove(&slot);
            self.leave(&slot, window, cx);
            self.prune_files(window, cx);
        }
        self.report_dir(window, cx);
        cx.notify();
    }

    /// 显示着的终端没了：换到同一台主机的另一个，没有就换到别的，都没有回到主机页。
    fn leave(&mut self, slot: &TermSlot, window: &mut Window, cx: &mut Context<Self>) {
        // 并排着的：换到它旁边的那个
        let beside = self.unsplit(slot);
        if self.shown.as_ref() != Some(slot) {
            return;
        }
        let lines = self.lines(cx);
        let all = || lines.iter().flat_map(|host| &host.lines);
        let listed = |slot: &TermSlot| all().any(|line| line.slot == *slot);
        let next = all()
            .find(|line| line.slot.entry == slot.entry && line.slot != *slot)
            .or_else(|| all().find(|line| line.slot != *slot))
            .map(|line| line.slot.clone());
        let next = beside.filter(listed).or(next);
        match next {
            Some(next) if self.scene == Scene::Term => self.select(next, window, cx),
            Some(next) => self.shown = Some(next),
            None => {
                self.shown = None;
                if self.scene == Scene::Term {
                    self.scene = Scene::Hosts;
                    self.focus_scene(window, cx);
                }
            }
        }
    }

    /// 结束一个终端。连着的先问一句：远程正在跑的程序会跟着结束。
    fn end(&mut self, slot: &TermSlot, window: &mut Window, cx: &mut Context<Self>) {
        let lines = self.lines(cx);
        let found = lines.iter().find_map(|host| {
            let line = host.lines.iter().find(|line| line.slot == *slot)?;
            Some((host.name.clone(), line.clone()))
        });
        let Some((host, line)) = found else {
            return;
        };
        if line.mark != Mark::On {
            self.end_now(slot, window, cx);
            return;
        }
        let (this, slot) = (cx.entity().downgrade(), slot.clone());
        fr_ui::ui::confirm_in(
            tr("结束终端？").to_string(),
            tf!(
                "将断开与 {host} 的 SSH 连接，终止「{name}」中的程序。此操作无法撤销。",
                host = host,
                name = line.name
            ),
            tr("结束"),
            true,
            window,
            cx,
            move |window, cx| {
                this.update(cx, |this, cx| this.end_now(&slot, window, cx))
                    .ok();
            },
        );
    }

    fn end_now(&mut self, slot: &TermSlot, window: &mut Window, cx: &mut Context<Self>) {
        let row = self.rows(cx).into_iter().find(|row| row.slot() == *slot);
        let closing = match self.tabs.iter().position(|tab| tab.slot == *slot) {
            Some(at) => {
                let tab = self.tabs.remove(at);
                tab.view.update(cx, |view, _| view.kill())
            }
            None => None,
        };
        // 画面还没接上（正在连）、没有画面的：按列表里的编号结束
        let closing = closing.or_else(|| {
            let row = row.as_ref()?;
            let conn = self.board.read(cx).conn(&row.id.machine)?;
            Some(conn.term_close(&row.id.term))
        });
        if let Some(row) = row {
            self.ending.push(row.id);
        }
        self.start_dirs.remove(slot);
        if let Some(closing) = closing {
            cx.spawn_in(window, async move |_, cx| {
                if let Err(err) = closing.await {
                    let text = tf!("结束终端失败：{err}", err = format!("{err:#}"));
                    cx.update(|window, cx| {
                        window.push_notification(fr_ui::failure::from_text(&text), cx)
                    })
                    .ok();
                }
            })
            .detach();
        }
        self.leave(slot, window, cx);
        self.prune_files(window, cx);
        cx.notify();
    }

    /// 给终端起名字（列表里读到的才能起）。
    fn rename(&mut self, line: &Line, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = line.id.clone() else {
            return;
        };
        let board = self.board.clone();
        let current = match self.rows(cx).iter().find(|row| row.id == id) {
            Some(row) if row.named => row.label.to_string(),
            _ => String::new(),
        };
        fr_ui::ui::ask_name(
            tr("重命名终端"),
            tr("留空使用默认名称"),
            current,
            tr("重命名"),
            true,
            None,
            window,
            cx,
            move |name, window, cx| {
                board.update(cx, |board, cx| board.rename(&id, &name, window, cx))
            },
        );
    }

    /// 重新连接：连不上、断开了的终端再连一次。
    fn reconnect(&mut self, slot: &TermSlot, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tab(slot) {
            tab.view.update(cx, |view, cx| view.reconnect(cx));
            tab.view.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    // ---- 换右边的内容 ----

    /// 左栏的「新建连接」：主机页。
    pub(crate) fn show_hosts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scene = Scene::Hosts;
        self.form = None;
        self.focus_scene(window, cx);
        cx.notify();
    }

    /// 「添加 SSH 主机」：表单页。主机页左边选着分组时，新主机放进这个分组。
    pub fn add_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let groups = self.app.read(cx).ssh_groups(&self.home);
        let group = match self.current_filter(fr_core::store::GroupTree(&groups)) {
            hosts::Filter::Group(id) => Some(id),
            _ => None,
        };
        self.open_form(crate::host_form::Mode::Add, window, cx);
        if let (Some(group), Some(page)) = (group, &self.form) {
            page.update(cx, |page, cx| page.set_group(group, window, cx));
        }
    }

    /// 「编辑…」。
    fn edit_host(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.app.read(cx).ssh_host(&self.home, id).is_some() {
            self.open_form(crate::host_form::Mode::Edit(id.to_string()), window, cx);
        }
    }

    fn open_form(
        &mut self,
        mode: crate::host_form::Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (app, home) = (self.app.clone(), self.home.clone());
        let page = cx.new(|cx| form::FormPage::new(app, home, mode, window, cx));
        cx.subscribe_in(
            &page,
            window,
            |this, _, event: &form::FormEvent, window, cx| match event {
                form::FormEvent::Close => this.show_hosts(window, cx),
                form::FormEvent::Terminal(id) => this.connect_host(id, window, cx),
            },
        )
        .detach();
        page.update(cx, |page, cx| page.focus_address(window, cx));
        self.form = Some(page);
        self.group_form = None;
        self.scene = Scene::Form;
        cx.notify();
    }

    // ---- 左栏 ----

    fn side_width(&self, viewport: f32, cx: &App) -> f32 {
        let layout = &self.app.read(cx).settings.layout;
        clamp_side(layout.ssh_sidebar.unwrap_or(SIDE_DEFAULT), viewport)
    }

    /// 拖左栏的分隔条：鼠标离页面左边多远，左栏就多宽。先按窗口收一收再存，拖到头以后再往回拖，
    /// 马上就跟手（同 `side_split::drag`）。
    fn drag_side(
        &mut self,
        event: &DragMoveEvent<fr_ui::side_split::DragSide>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let from_left = f32::from(event.event.position.x - event.bounds.left());
        let viewport = f32::from(window.viewport_size().width);
        let width = clamp_side(from_left.max(0.), viewport).round();
        self.app.update(cx, |app, cx| {
            app.edit_layout(cx, |layout| layout.ssh_sidebar = Some(width))
        });
    }

    /// 行尾的状态：连着是绿点，正在连转圈，连不上红点，断开灰点。
    fn mark_badge(mark: Mark, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let dim = ui::tones(cx).dim;
        let dot = |color: Hsla| div().flex_none().size(px(7.)).rounded_full().bg(color);
        match mark {
            Mark::Connecting => Spinner::new().xsmall().into_any_element(),
            Mark::On => dot(theme.success).into_any_element(),
            Mark::Failed => dot(theme.danger).into_any_element(),
            Mark::Lost | Mark::Offline => dot(dim).into_any_element(),
        }
    }

    fn mark_tip(mark: Mark) -> &'static str {
        match mark {
            Mark::Connecting => tr("正在连接"),
            Mark::On => tr("已连接"),
            Mark::Failed => tr("连接失败"),
            Mark::Lost => tr("连接已断开"),
            Mark::Offline => tr("状态未知"),
        }
    }

    /// 左栏里的一个终端。`narrow`：左栏缩着一半（有分组栏）。
    fn render_line(
        &self,
        index: usize,
        host: &HostLines,
        line: &Line,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let on = self.scene == Scene::Term && self.shown.as_ref() == Some(&line.slot);
        let (for_click, for_end) = (line.slot.clone(), line.slot.clone());
        // 左栏窄，名称可能截断：提示里写全
        let tip = format!(
            "{} · {} · {}",
            line.name,
            host.name,
            Self::mark_tip(line.mark)
        );
        let end = side_row::row_button(("ssh-end", index), IconName::X, cx)
            .tooltip(|window, cx| ui::tip(tr("结束终端"), window, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.end(&for_end, window, cx);
            }));
        side_row::row_shell(("ssh-term", index), "ssh-row", on, cx)
            .pl(px(if narrow { NARROW_INDENT } else { INDENT }))
            .pr(px(12.))
            .gap(px(10.))
            .child(
                Icon::new(IconName::SquareTerminal)
                    .size(px(15.))
                    .flex_none()
                    .text_color(muted),
            )
            .child(div().flex_1().min_w_0().truncate().child(line.name.clone()))
            .child(
                div()
                    .flex_none()
                    .group_hover("ssh-row", |s| s.invisible())
                    .child(Self::mark_badge(line.mark, cx)),
            )
            .child(
                h_flex()
                    .absolute()
                    .top_0()
                    .h(px(ROW_HEIGHT))
                    .right(px(6.))
                    .invisible()
                    .group_hover("ssh-row", |s| s.visible())
                    .child(end),
            )
            .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
            .on_click(
                cx.listener(move |this, _, window, cx| this.select(for_click.clone(), window, cx)),
            )
            .context_menu(self.line_menu(line, cx))
            .into_any_element()
    }

    /// 终端那一行的右键菜单，也是顶栏「⋯」里的。
    fn line_menu(
        &self,
        line: &Line,
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let (this, line) = (cx.entity().downgrade(), line.clone());
        move |menu, _, _| {
            let host = data::host_of(&line.slot.entry)
                .unwrap_or_default()
                .to_string();
            let at = || (this.clone(), line.clone());
            let (rename, again, end, record) = (at(), at(), at(), at());
            let (fresh, fresh_host) = (this.clone(), host.clone());
            let stopped = matches!(line.mark, Mark::Failed | Mark::Lost);
            let recording = line.record.is_some();
            menu.item(
                PopupMenuItem::new(tr("重命名…"))
                    .disabled(line.id.is_none())
                    .on_click(move |_, window, cx| {
                        (rename.0)
                            .update(cx, |this, cx| this.rename(&rename.1, window, cx))
                            .ok();
                    }),
            )
            .item(
                PopupMenuItem::new(tr("新建终端")).on_click(move |_, window, cx| {
                    fresh
                        .update(cx, |this, cx| this.open_terminal(&fresh_host, window, cx))
                        .ok();
                }),
            )
            .item(
                PopupMenuItem::new(tr("记录输出"))
                    .checked(recording)
                    .disabled(line.id.is_none() || (line.mark != Mark::On && !recording))
                    .on_click(move |_, window, cx| {
                        (record.0)
                            .update(cx, |this, cx| {
                                this.set_record(&record.1, !recording, window, cx)
                            })
                            .ok();
                    }),
            )
            .separator()
            .item(
                PopupMenuItem::new(tr("重新连接"))
                    .disabled(!stopped)
                    .on_click(move |_, window, cx| {
                        (again.0)
                            .update(cx, |this, cx| {
                                this.select(again.1.slot.clone(), window, cx);
                                this.reconnect(&again.1.slot, window, cx)
                            })
                            .ok();
                    }),
            )
            .item(
                PopupMenuItem::new(tr("结束终端")).on_click(move |_, window, cx| {
                    (end.0)
                        .update(cx, |this, cx| this.end(&end.1.slot, window, cx))
                        .ok();
                }),
            )
        }
    }

    fn render_host_head(
        &self,
        index: usize,
        host: &HostLines,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted, hover, button_hover) = (
            theme.foreground,
            theme.muted_foreground,
            theme.list_hover,
            theme.secondary_hover,
        );
        let row_bg = theme.sidebar.blend(hover);
        let (for_click, for_plus) = (host.id.clone(), host.id.clone());
        // 悬停时盖在行尾，不占名称的地方：底色和悬停的行一样
        let plus = h_flex()
            .absolute()
            .top_0()
            .bottom_0()
            .right(px(10.))
            .pl(px(4.))
            .bg(row_bg)
            .invisible()
            .group_hover("ssh-host", |s| s.visible())
            .child(
                div()
                    .id(("ssh-host-plus", index))
                    .size(px(22.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(muted)
                    .hover(|s| s.bg(button_hover).text_color(fg))
                    .child(Icon::new(IconName::Plus).size(px(14.)))
                    .tooltip(|window, cx| ui::tip(tr("新建终端"), window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.open_terminal(&for_plus, window, cx);
                    })),
            );
        h_flex()
            .id(("ssh-host", index))
            .group("ssh-host")
            .relative()
            .flex_none()
            .w_full()
            .h(px(FOLDER_HEIGHT))
            .mt(px(8.))
            .px(px(10.))
            .gap(px(10.))
            .rounded(px(ROW_RADIUS))
            .cursor_pointer()
            .hover(|s| s.bg(hover))
            .child(host_chip(host.color, 16.))
            .child(
                ui::clipped(("ssh-host-name", index), host.name.clone())
                    .flex_1()
                    .text_size(ui::text_px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg),
            )
            .child(plus)
            .on_click(
                cx.listener(move |this, _, window, cx| this.connect_host(&for_click, window, cx)),
            )
            .into_any_element()
    }

    /// 左栏，宽度跟着外面那一层（见 [`Self::render_left`]）。`narrow`：缩着一半，右边叠着分组栏，
    /// 不出端口转发的个数和拖宽度的分隔条。
    fn render_side(&self, lines: &[HostLines], narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (panel, border) = (theme.sidebar, theme.sidebar_border);
        let mut items: Vec<AnyElement> = Vec::new();
        let mut index = 0;
        for host in lines {
            items.push(self.render_host_head(index, host, cx));
            index += 1;
            for line in &host.lines {
                items.push(self.render_line(index, host, line, narrow, cx));
                index += 1;
            }
        }
        v_flex()
            .size_full()
            .relative()
            .bg(panel)
            .border_r_1()
            .border_color(border)
            .child(
                v_flex()
                    .flex_none()
                    .px(px(8.))
                    .pt(px(8.))
                    .pb(px(2.))
                    .child(
                        side_row::nav_row(
                            "ssh-new",
                            IconName::SquarePen,
                            tr("新建连接"),
                            matches!(self.scene, Scene::Hosts | Scene::Form),
                            cx,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.show_hosts(window, cx))),
                    )
                    .child(
                        side_row::nav_row(
                            "ssh-nav-forwards",
                            IconName::ArrowLeftRight,
                            tr("端口转发"),
                            self.scene == Scene::Forwards,
                            cx,
                        )
                        .children(self.render_forwards_count(cx).filter(|_| !narrow))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.show_forwards(window, cx)),
                        ),
                    )
                    .child(
                        side_row::nav_row(
                            "ssh-nav-snippets",
                            IconName::Zap,
                            tr("快捷命令"),
                            self.scene == Scene::Snippets,
                            cx,
                        )
                        .on_click(
                            cx.listener(|this, _, window, cx| this.show_snippets(window, cx)),
                        ),
                    )
                    .child(
                        side_row::nav_row(
                            "ssh-nav-keys",
                            IconName::KeyRound,
                            trc("列表", "密钥"),
                            self.scene == Scene::Keys,
                            cx,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.show_keys(window, cx))),
                    ),
            )
            .child(
                div().relative().flex_1().min_h_0().child(
                    v_flex()
                        .id("ssh-rows")
                        .size_full()
                        .px(px(8.))
                        .pt(px(2.))
                        .pb(px(10.))
                        .overflow_y_scroll()
                        .children(items),
                ),
            )
            .children((!narrow).then(|| fr_ui::side_split::ssh_handle("ssh-side-split", &self.app)))
            .into_any_element()
    }

    /// 左栏和分组栏。有分组栏时（主机页、添加主机的表单）左栏从整宽 `full` 缩到一半 `half`，分组栏
    /// 从左边滑出、叠在左栏上；离开时反过来。用弹簧：中途换页从当时的位置接着走，系统设了减少动态
    /// 效果时直接到位。分组栏是圆角卡片、往左投影，宽度跟着滑出的多少变，里面的树不跟着挤，从左边
    /// 带进来；左栏收起时（`side` 是 None）贴着窗口左边。
    fn render_left(
        &self,
        side: Option<AnyElement>,
        groups: Option<AnyElement>,
        layered: bool,
        (full, half): (f32, f32),
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let (border, card) = (theme.border, ui::tones(cx).card);
        let shadow = hsla(0., 0., 0., if theme.is_dark() { 0.5 } else { 0.12 });
        let docked = side.is_none();
        let spring = SpringAnimation::new(GROUPS_SPRING).to(if layered { 1. } else { 0. });
        h_flex()
            .flex_none()
            .h_full()
            .with_spring("ssh-groups-slide", spring, move |this, value| {
                let value = value.clamp(0., 1.);
                let this = match side {
                    Some(side) => this.child(
                        div()
                            .flex_none()
                            .h_full()
                            .w(px(full + (half - full) * value))
                            .child(side),
                    ),
                    None => this,
                };
                let Some(groups) = groups.filter(|_| value > 0.01) else {
                    return this;
                };
                let (margin, cast) = match docked {
                    true => (
                        8.,
                        BoxShadow::new(px(0.), px(6.), shadow).blur_radius(px(20.)),
                    ),
                    false => (
                        -GROUPS_OVERLAP,
                        BoxShadow::new(px(-14.), px(0.), shadow).blur_radius(px(30.)),
                    ),
                };
                this.child(
                    div()
                        .flex_none()
                        .h_full()
                        .py(px(8.))
                        .ml(px(margin * value))
                        .w(px(GROUPS_WIDTH * value))
                        .child(
                            div()
                                .size_full()
                                .rounded(px(14.))
                                .border_1()
                                .border_color(border)
                                .bg(card)
                                .shadow(vec![cast])
                                .overflow_hidden()
                                .opacity(value)
                                .child(
                                    div()
                                        .relative()
                                        .left(px(-48. * (1. - value)))
                                        .w(px(GROUPS_WIDTH - 2.))
                                        .h_full()
                                        .child(groups),
                                ),
                        ),
                )
            })
            .into_any_element()
    }

    // ---- 终端区 ----

    /// 顶栏上的「终端 / 文件」。
    fn render_mode_switch(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (fg, muted, track) = (theme.foreground, theme.muted_foreground, theme.list_hover);
        let lift = ui::tones(cx).lift;
        let segment = |id: &'static str, label: &'static str, files: bool| {
            let on = files == self.filing;
            div()
                .id(id)
                .h(px(26.))
                .px(px(12.))
                .flex()
                .items_center()
                .rounded(px(7.))
                .text_size(ui::text_px(13.))
                .text_color(if on { fg } else { muted })
                .when(on, |seg| seg.bg(lift))
                .when(!on, |seg| {
                    seg.cursor_pointer().hover(|s| s.text_color(fg)).on_click(
                        cx.listener(move |this, _, window, cx| this.set_filing(files, window, cx)),
                    )
                })
                .child(label)
        };
        h_flex()
            .flex_none()
            .mr(px(6.))
            .p(px(2.))
            .gap(px(2.))
            .rounded(px(9.))
            .bg(track)
            .child(segment("ssh-mode-term", tr("终端"), false))
            .child(segment("ssh-mode-files", tr("文件"), true))
    }

    /// 顶栏：主机 / 终端名、地址，右边「正在记录」、「终端 / 文件」（`switch`）、并排、快捷命令、
    /// 详情和「⋯」。
    fn render_term_head(
        &self,
        lines: &[HostLines],
        (host, line): (&HostLines, &Line),
        server: Option<&Host>,
        switch: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let switch = switch.then(|| self.render_mode_switch(cx));
        // 看着终端、连着的时候才有「快捷命令」
        let snippets = (!self.filing && line.mark == Mark::On)
            .then(|| self.render_snippet_button(line.id.iter().cloned().collect(), cx));
        let recording = self.render_recording(line, cx);
        // 看着终端的时候才有「并排」「详情」
        let split = (!self.filing).then(|| self.render_split_button(lines, cx));
        let detail = (!self.filing).then(|| {
            ui::head_button("ssh-term-detail", IconName::PanelRight, self.detail, cx)
                .tooltip(|window, cx| ui::tip(tr("详情"), window, cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.detail = !this.detail;
                    cx.notify();
                }))
        });
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let dim = ui::tones(cx).dim;
        let address =
            server.map(|host| where_text(&self.app.read(cx).ssh_destination(&self.home, host)));
        let crumb = h_flex()
            .flex_1()
            .min_w_0()
            .gap(px(8.))
            .text_size(ui::text_px(14.))
            .child(host_chip(host.color, 17.))
            .child(
                ui::clipped("ssh-head-host", host.name.clone())
                    .flex_none()
                    .max_w(px(240.))
                    .text_color(muted),
            )
            .child(div().flex_none().text_color(dim).child("/"))
            .child(
                ui::clipped("ssh-head-name", line.name.clone())
                    .flex_none()
                    .max_w(px(240.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg),
            )
            .children(address.map(|address| {
                ui::clipped("ssh-head-address", address)
                    .min_w_0()
                    .ml(px(6.))
                    .font_family(fr_ui::fonts::mono())
                    .text_size(ui::text_px(12.))
                    .text_color(dim)
            }))
            .children(self.render_path_chip(host, line, cx));
        h_flex()
            .h(px(HEAD_HEIGHT))
            .flex_none()
            .pl(px(20.))
            .pr(px(12.))
            .gap(px(6.))
            .child(crumb)
            .children(recording)
            .children(switch)
            .children(split)
            .children(snippets)
            .children(detail)
            .child(fr_ui::ui::more_tools(
                "ssh-term-more",
                self.line_menu(line, cx),
            ))
            .into_any_element()
    }

    /// 顶栏上的路径：连着的时候，经别的主机、跳板机的写出经过的几台。
    fn render_path_chip(
        &self,
        host: &HostLines,
        line: &Line,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let tab = self.tab(&line.slot)?;
        let view = tab.view.read(cx);
        if view.ssh_state() != SshState::Ready {
            return None;
        }
        let brief = view.ssh_brief()?;
        let via = (brief.route.iter())
            .find(|path| path.tcp == Leg::Ok && !path.via.is_empty())
            .map(|path| SharedString::from(path.name.clone()));
        let mut mid: Vec<SharedString> = via.into_iter().collect();
        mid.extend(self.app.read(cx).ssh_jumps(&self.home, &host.id));
        if mid.is_empty() {
            return None;
        }
        let names: Vec<&str> = mid.iter().map(|name| name.as_ref()).collect();
        let shown = names.join(" › ");
        let mut path = vec![self.home_name(cx).to_string()];
        path.extend(names.iter().map(|name| name.to_string()));
        path.push(host.name.to_string());
        let tip: SharedString = tf!("经由 {path}", path = path.join(" → ")).into();
        let primary = cx.theme().primary;
        Some(
            h_flex()
                .id("ssh-head-path")
                .flex_none()
                .max_w(px(260.))
                .h(px(22.))
                .ml(px(4.))
                .px(px(8.))
                .gap(px(5.))
                .rounded(px(6.))
                .bg(primary.opacity(0.12))
                .text_color(primary)
                .text_size(ui::text_px(12.))
                .child(Icon::new(IconName::Route).size(px(11.)).flex_none())
                .child(div().min_w_0().truncate().child(shown))
                .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx)),
        )
    }

    /// 盖在终端画面上的那一层：正在连、连不上（居中，盖住画面）；断开了（底下一条）。
    fn render_overlay(
        &self,
        host: &HostLines,
        line: &Line,
        server: Option<&Host>,
        state: &SshState,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = cx.theme();
        let (bg, muted, danger, border, bar, primary) = (
            theme.background,
            theme.muted_foreground,
            theme.danger,
            theme.border,
            theme.sidebar,
            theme.primary,
        );
        let dim = ui::tones(cx).dim;
        let cover = |inner: Div| {
            div()
                .absolute()
                .inset_0()
                .bg(bg)
                .flex()
                .items_center()
                .justify_center()
                .px(px(24.))
                .child(inner.w(px(680.)).max_w_full().items_start().gap(px(18.)))
        };
        let slot = line.slot.clone();
        let address = match server {
            Some(host) => where_text(&self.app.read(cx).ssh_destination(&self.home, host)),
            None => host.name.to_string(),
        };
        let brief = self
            .tab(&slot)
            .and_then(|tab| tab.view.read(cx).ssh_brief().cloned());
        // 连接图：发起连接的那台、跳板机、目标主机
        let graph = |failed: bool, cx: &mut Context<Self>| {
            let brief = brief.as_ref()?;
            let mut chain = self.app.read(cx).ssh_jumps(&self.home, &host.id);
            chain.push(host.name.clone());
            let rows = route::rows(
                &brief.route,
                &self.home_name(cx),
                &chain,
                brief.stage,
                failed,
            );
            Some(route::graph(rows, cx))
        };
        match state {
            SshState::Ready | SshState::Ended(_) => None,
            SshState::Connecting { .. } => {
                let cancel = slot.clone();
                let graph = graph(false, cx);
                Some(
                    cover(
                        v_flex()
                            .child(
                                h_flex()
                                    .gap(px(10.))
                                    .child(Spinner::new().small().color(primary))
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(tf!("正在连接 {name}…", name = address)),
                                    ),
                            )
                            .children(graph)
                            .child(Button::new("ssh-cancel").label(tr("取消")).on_click(
                                cx.listener(move |this, _, window, cx| {
                                    this.end_now(&cancel, window, cx)
                                }),
                            )),
                    )
                    .into_any_element(),
                )
            }
            SshState::Failed(reason) => {
                let (retry, edit) = (slot.clone(), host.id.clone());
                let editable = server.is_some();
                let graph = graph(true, cx);
                // 各条都没连通：原因都在图上了；连通了以后出的错（登录等）照写
                let through = brief.as_ref().is_some_and(|brief| {
                    brief.route.is_empty() || (brief.route.iter()).any(|path| path.tcp == Leg::Ok)
                });
                let reason =
                    (!reason.is_empty() && (graph.is_none() || through)).then(|| reason.clone());
                Some(
                    cover(
                        v_flex()
                            .child(
                                h_flex()
                                    .gap(px(10.))
                                    .child(div().size(px(8.)).rounded_full().bg(danger))
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(tf!("无法连接 {host}", host = host.name)),
                                    ),
                            )
                            .children(graph)
                            .children(reason.map(|reason| {
                                div()
                                    .max_w(px(560.))
                                    .font_family(fr_ui::fonts::mono())
                                    .text_size(ui::text_px(12.5))
                                    .text_color(muted)
                                    .whitespace_normal()
                                    .child(reason)
                            }))
                            .child(
                                h_flex()
                                    .gap(px(8.))
                                    .child(
                                        Button::new("ssh-retry")
                                            .primary()
                                            .label(tr("重试"))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.reconnect(&retry, window, cx)
                                            })),
                                    )
                                    .when(editable, |row| {
                                        row.child(
                                            Button::new("ssh-edit").label(tr("编辑…")).on_click(
                                                cx.listener(move |this, _, window, cx| {
                                                    this.edit_host(&edit, window, cx)
                                                }),
                                            ),
                                        )
                                    }),
                            ),
                    )
                    .into_any_element(),
                )
            }
            SshState::Lost(_) | SshState::Offline => {
                let offline = matches!(state, SshState::Offline);
                // 经的那台断开了：写它，不写 ssh 报的
                let lost = brief.as_ref().and_then(|brief| brief.lost.clone());
                // ssh 报的原因用等宽字，自己写的一句不用
                let said = matches!(state, SshState::Lost(_)) && lost.is_none();
                let (title, why): (SharedString, SharedString) = match (state, lost) {
                    (SshState::Lost(_), Some(name)) => {
                        (tr("连接已断开").into(), tf!("{m} 已断开", m = name).into())
                    }
                    (SshState::Lost(reason), None) => (tr("连接已断开").into(), reason.clone()),
                    _ => (
                        tf!("{host} 未连接", host = self.home_name(cx)).into(),
                        tr("终端仍在主机上运行。").into(),
                    ),
                };
                let (again, end) = (slot.clone(), slot.clone());
                let home = self.home.clone();
                Some(
                    h_flex()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .px(px(14.))
                        .py(px(10.))
                        .gap(px(10.))
                        .bg(bar)
                        .border_t_1()
                        .border_color(border)
                        .text_size(ui::text_px(13.))
                        .child(div().flex_none().size(px(8.)).rounded_full().bg(dim))
                        .child(
                            div()
                                .flex_none()
                                .font_weight(FontWeight::MEDIUM)
                                .child(title),
                        )
                        .child(
                            ui::clipped("ssh-lost-why", why)
                                .flex_1()
                                .when(said, |why| {
                                    why.font_family(fr_ui::fonts::mono())
                                        .text_size(ui::text_px(12.))
                                })
                                .text_color(muted),
                        )
                        .child(
                            Button::new("ssh-reconnect")
                                .small()
                                .primary()
                                .label(tr("重新连接"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    match offline {
                                        true => this
                                            .app
                                            .update(cx, |app, cx| drop(app.ssh_connect(&home, cx))),
                                        false => this.reconnect(&again, window, cx),
                                    }
                                })),
                        )
                        .when(!offline, |row| {
                            row.child(
                                Button::new("ssh-end-lost")
                                    .small()
                                    .label(tr("结束终端"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.end_now(&end, window, cx)
                                    })),
                            )
                        })
                        .into_any_element(),
                )
            }
        }
    }

    fn render_term(
        &self,
        lines: &[HostLines],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (bg, border, primary) = (theme.background, theme.border, theme.primary);
        let found = self.shown.as_ref().and_then(|slot| {
            let host = lines
                .iter()
                .find(|host| host.lines.iter().any(|line| line.slot == *slot))?;
            let line = host.lines.iter().find(|line| line.slot == *slot)?;
            let tab = self.tab(slot)?;
            Some((host, line, tab))
        });
        let Some((host, line, tab)) = found else {
            return div().flex_1().min_w_0().h_full().bg(bg).into_any_element();
        };
        if self.splitting() {
            return self.render_split(lines, window, cx);
        }
        let server = self.app.read(cx).ssh_host(&self.home, &host.id);
        let state = tab.view.read(cx).ssh_state();
        let typing = tab.view.focus_handle(cx).contains_focused(window, cx);
        let files = self.files.get(&host.id).filter(|_| self.filing);
        // 没连上的时候不给换到文件（已经在看文件的留着）
        let switch = files.is_some() || matches!(state, SshState::Ready);
        let head = self.render_term_head(lines, (host, line), server.as_ref(), switch, cx);
        if let Some(files) = files {
            return v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .bg(bg)
                .child(head)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .mx(px(12.))
                        .mb(px(12.))
                        .child(files.clone()),
                )
                .into_any_element();
        }
        let overlay = self.render_overlay(host, line, server.as_ref(), &state, cx);
        let dimmed = matches!(state, SshState::Lost(_) | SshState::Offline);
        // 详情面板：连着的时候才有
        let since = tab.view.read(cx).ssh_brief().and_then(|brief| brief.since);
        let detail = (self.detail && matches!(state, SshState::Ready))
            .then(|| self.render_term_detail(host, line, server.as_ref(), since, cx));
        let frame = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .p(px(4.))
            .rounded(px(12.))
            .border_1()
            .border_color(if typing { primary.opacity(0.5) } else { border })
            .bg(bg)
            .overflow_hidden()
            .on_any_mouse_down(cx.listener(|_, _, _, cx| cx.notify()))
            .on_drag_move(Self::drag_watch(line.slot.clone(), cx))
            .child(
                div()
                    .size_full()
                    .when(dimmed, |el| el.opacity(0.55))
                    .child(tab.view.clone()),
            )
            .children(overlay)
            .children(self.render_drop_tip(host, &line.slot, cx));
        let uploads = self.render_uploads(&[host.id.as_str()], cx);
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(bg)
            .child(head)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .mx(px(12.))
                    .mb(px(12.))
                    .gap(px(10.))
                    .child(frame)
                    .children(detail),
            )
            .children(uploads)
            .into_any_element()
    }
}

impl Render for SshPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_refresh(false, cx);
        crate::load::on_screen(window, cx, |this| &mut this.screen, Self::screen_changed);
        let viewport = f32::from(window.viewport_size().width);
        let collapsed = self.app.read(cx).settings.layout.sidebar_collapsed;
        let full = match collapsed {
            true => 0.,
            false => self.side_width(viewport, cx),
        };
        let half = (full / 2.).round().max(SIDE_HALF_MIN).min(full);
        // 主机页、添加主机的表单：左栏缩一半，分组栏叠在上面
        let layered = matches!(self.scene, Scene::Hosts | Scene::Form) && self.has_group_tree(cx);
        let now = std::time::Instant::now();
        if self.layered && !layered {
            self.groups_leave = Some(now + GROUPS_LEAVE);
        }
        self.layered = layered;
        let leaving = !layered && self.groups_leave.is_some_and(|until| now < until);
        // 右边这一块的宽度：按滑到位以后算
        let width = match (layered, collapsed) {
            (false, _) => full,
            (true, true) => GROUPS_WIDTH + 8.,
            (true, false) => half + GROUPS_WIDTH - GROUPS_OVERLAP,
        };
        let lines = self.lines(cx);
        self.sync_load(&lines, cx);
        self.sync_forward_watch(cx);
        let sidebar = (!collapsed).then(|| self.render_side(&lines, layered, cx));
        let groups = (layered || leaving).then(|| self.render_group_tree(cx));
        let left = self.render_left(sidebar, groups, layered, (full, half), cx);
        let main = match (self.scene, &self.form) {
            (Scene::Form, Some(form)) => div()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(form.clone())
                .into_any_element(),
            (Scene::Term, _) => self.render_term(&lines, window, cx),
            (Scene::Forwards, _) => self.render_forwards(cx),
            (Scene::Snippets, _) => self.render_snippets(&lines, cx),
            (Scene::Keys, _) => self.render_keys(cx),
            _ => self.render_hosts(viewport - width, &lines, window, cx),
        };
        h_flex()
            .id("ssh-page")
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_action(
                cx.listener(|this, _: &fr_ui::FocusSwitch, window, cx| {
                    this.switch_focus(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &fr_ui::FocusSwitchBack, window, cx| {
                this.switch_focus(window, cx)
            }))
            .on_action(cx.listener(|this, _: &fr_ui::RenameTerminal, window, cx| {
                this.rename_shown(window, cx)
            }))
            .on_drag_move(cx.listener(
                |this, event: &DragMoveEvent<fr_ui::side_split::DragSide>, window, cx| {
                    this.drag_side(event, window, cx);
                    cx.notify();
                },
            ))
            .child(left)
            .child(main)
    }
}

/// 左栏的宽度收到 [`SIDE_MIN`] 和窗口放得下的之间。
fn clamp_side(width: f32, viewport: f32) -> f32 {
    let max = (viewport - 560.).min(480.);
    width.clamp(SIDE_MIN, max.max(SIDE_MIN))
}

#[cfg(test)]
mod tests {
    use super::{hex_color, where_text};

    #[test]
    fn 地址写成用户名和主机_默认端口不写() {
        assert_eq!(where_text("dev@203.0.113.7"), "dev@203.0.113.7");
        assert_eq!(where_text("dev@203.0.113.7:22"), "dev@203.0.113.7");
        assert_eq!(where_text("dev@203.0.113.7:2222"), "dev@203.0.113.7:2222");
        assert_eq!(where_text("web"), "web");
    }

    #[test]
    fn 分组的颜色只认六位十六进制() {
        assert!(hex_color("#34d399").is_some());
        assert!(hex_color("34d399").is_none());
        assert!(hex_color("#abc").is_none());
        assert!(hex_color("#zzzzzz").is_none());
    }
}
