//! 远程页的「文件」（第五版）：左右两栏，下面是传输队列。
//!
//! 右栏是这个终端连的主机。左栏可选本机、名单里的各台电脑，或远程页的任一台主机（不必开着终端）。
//! 列目录、新建、重命名、删除请管着那一处的 kuaid 做（[`Site`]）；传输由哪台做、怎么写见
//! [`transfer`]，队列每条标「直传」或「经 X」。
//!
//! 「编辑」：下载一份到本机的临时目录，用默认程序打开；副本存盘后自动传回去。
//! 「跟随终端目录」：终端的目录从它的标题里认（[`title_dir`]），变了右栏跟着进去。
//!
//! 键盘管最后点过的那一栏：上下移动（按住 Shift 选一段）、回车进目录或传到另一栏、退格上一级、
//! Delete 删除、F2 重命名、F5 刷新、Ctrl+A 全选。
//!
//! 窗口窄时（[`Fit`]）：先收起修改时间一列、路径另起一行，再窄收起大小一列，名字总有地方。

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::anyhow;
use chrono::Datelike as _;
use fr_core::i18n::{tr, trc};
use fr_core::protocol::method as m;
use fr_core::protocol::{Can, Place, SftpAsk, SftpEntry, SftpListing, SftpProgress, sftp_name_ok};
use fr_core::store::DIRECT;
use fr_core::tf;
use fr_front::remote::HostWay;
use fr_ui::app_state::AppState;
use fr_ui::machines::LOCAL;
use fr_ui::text::human_size;
use fr_ui::ui::{self, Faces as _};
use futures::StreamExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable, Sizable as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::open::{Look, has_look};
use super::transfer::{self, Reach, Relay, Site, Spot, Step, Way, join, pick_relay};

/// 一行的高度
const ROW: f32 = 30.;
/// 一栏顶上那一条的高度
const HEAD: f32 = 44.;
/// 同时传的最多这么多个，别的排着
const RUNNING_MAX: usize = 2;
/// 队列里最多留这么多条传完的
const KEPT_MAX: usize = 30;
/// 「编辑」的副本隔这么久看一次有没有改动
const EDIT_POLL: Duration = Duration::from_millis(1500);
/// 传成的在队列里留这么久
const DONE_KEPT: Duration = Duration::from_secs(15);

/// 一栏按宽度怎么排。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Fit {
    /// 显示修改时间一列；不显示时顶上的路径另起一行
    time: bool,
    /// 显示大小一列
    size: bool,
}

/// 整个文件页宽 `width` 时一栏怎么排。
fn fit(width: f32) -> Fit {
    let pane = width / 2.;
    Fit {
        time: pane >= 400.,
        size: pane >= 250.,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Side {
    Left,
    Right,
}

impl Side {
    fn ix(self) -> usize {
        match self {
            Side::Left => 0,
            Side::Right => 1,
        }
    }

    fn other(self) -> Side {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }
}

/// 要主页面做的事。
pub(crate) enum FilesEvent {
    /// 「在终端中打开」：给这台主机再开一个终端，从这个目录开始
    Terminal(String),
    /// 开了「跟随终端目录」：把终端现在的目录报过来
    Follow,
}

enum Load {
    Loading,
    Ready,
    Failed(SharedString),
}

/// 一栏。
struct Pane {
    site: Site,
    /// 列着的目录（kuaid 规范化后的）；一次也没读到时是空的
    path: String,
    parent: Option<String>,
    entries: Vec<SftpEntry>,
    /// 能做哪几样；没说的（SSH、电脑）都能
    can: Option<Vec<Can>>,
    load: Load,
    /// 最近一次要列的目录（空的是主目录）
    asked: String,
    /// 选中的（名字）
    picked: BTreeSet<String>,
    /// 上一下点的那一行（按住 Shift 选一段从它算起）
    anchor: Option<String>,
    /// 键盘上下移到的那一行
    cursor: Option<String>,
    /// 最近一次列目录的序号：晚到的旧结果不要
    turn: u64,
    scroll: UniformListScrollHandle,
}

impl Pane {
    fn new(site: Site) -> Self {
        Self {
            site,
            path: String::new(),
            parent: None,
            entries: Vec::new(),
            can: None,
            load: Load::Loading,
            asked: String::new(),
            picked: BTreeSet::new(),
            anchor: None,
            cursor: None,
            turn: 0,
            scroll: UniformListScrollHandle::new(),
        }
    }

    fn entry(&self, name: &str) -> Option<&SftpEntry> {
        self.entries.iter().find(|entry| entry.name == name)
    }

    fn full(&self, name: &str) -> String {
        join(&self.path, name)
    }

    /// 目录读到了：能往里传、能在里面新建。
    fn ready(&self) -> bool {
        matches!(self.load, Load::Ready) && !self.path.is_empty()
    }

    /// 这一处让不让做 `what`：插件连的说了少哪几样。
    fn can(&self, what: Can) -> bool {
        (self.can.as_ref()).is_none_or(|can| can.contains(&what))
    }

    /// 能往里传：目录读到了，也让写。
    fn writable(&self) -> bool {
        self.ready() && self.can(Can::Write)
    }
}

enum JobState {
    Waiting,
    Running,
    /// 传了几个文件、多少字节
    Done(u32, u64),
    Failed(SharedString),
    Cancelled,
}

/// 传完以后的事（「编辑」用）。
#[derive(Clone, Copy, PartialEq)]
enum After {
    Nothing,
    /// 副本下载好了：打开它
    Open(u64),
    /// 副本的改动传回去了：记下传的是哪一版
    Saved(u64, (SystemTime, u64)),
}

/// 队列里的一项。
struct Job {
    id: u64,
    name: SharedString,
    from: (Site, String),
    to: (Site, String),
    overwrite: bool,
    /// 是往右栏的主机传
    up: bool,
    /// 「本机 → web-01:/srv/www」
    route: SharedString,
    /// 由哪台传
    way: Way,
    state: JobState,
    step: SftpProgress,
    /// 最近几次进度（时刻、已传字节）：算速度
    marks: VecDeque<(Instant, u64)>,
    after: After,
    /// 丢掉就是取消
    task: Option<Task<()>>,
}

impl Job {
    fn live(&self) -> bool {
        matches!(self.state, JobState::Waiting | JobState::Running)
    }

    /// 最近几秒的速度（字节每秒）。
    fn rate(&self) -> Option<u64> {
        let (first, last) = (self.marks.front()?, self.marks.back()?);
        let span = last.0.duration_since(first.0).as_secs_f64();
        (span >= 0.4).then(|| ((last.1 - first.1) as f64 / span) as u64)
    }
}

/// 正在「编辑」的文件。
struct Edit {
    id: u64,
    /// 本机上的副本，在这次编辑独占的子目录里（见 [`fr_ui::copies::new_copy_dir`]）
    local: PathBuf,
    site: Site,
    path: String,
    /// 副本和主机上一样时的修改时间、大小；还在下载是 None
    seen: Option<(SystemTime, u64)>,
    /// 下载、上次传回以后主机上那份的修改时间、大小：传回前对一遍，变了、删了先问。查不了是 None
    base: Option<(u64, u64)>,
    /// 不自动传回的那一版副本（传回失败、问过没覆盖）：再存一次盘或点「重试」再传
    held: Option<(SystemTime, u64)>,
    /// 改动正在传回去（正在看主机上那份、在队列里）
    saving: bool,
}

impl Edit {
    /// 副本有没传回主机的改动：存过盘，主机上还不是这一版。
    fn unsynced(&self) -> bool {
        self.seen.is_some() && stamp(&self.local).is_some_and(|now| Some(now) != self.seen)
    }

    /// 删掉副本所在的子目录（这次编辑独占的）。
    fn discard(&self) {
        if let Some(dir) = self.local.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// 传输的一头：在哪（本机、哪台主机）、路径。
type End = (Site, String);

/// 排进队列的一批传输：来源、目标在问的时候就定下（见 [`FilesView::transfer`]）。
#[derive(Clone)]
struct Plan {
    /// 是往右栏的主机传
    up: bool,
    route: SharedString,
    /// 名字、来源、目标
    items: Vec<(String, End, End)>,
}

/// 右键点的是什么。
#[derive(Clone)]
struct Target {
    side: Side,
    /// 点的那一行
    name: String,
    /// 连同一起选中的
    names: Vec<String>,
}

/// 右键菜单里一项做的事。
type Act = fn(&mut FilesView, &Target, &mut Window, &mut Context<FilesView>);

pub(crate) struct FilesView {
    app: Entity<AppState>,
    /// 窗口的那台主机
    home: String,
    /// 右栏的 SSH 主机；看着装了 kuaid 的主机自己的文件时没有
    host: Option<String>,
    panes: [Pane; 2],
    /// 键盘管的是哪一栏（最后点过的）
    active: Side,
    /// 整个文件页有多宽（画的时候量的；没量过是无穷大）
    width: Rc<Cell<f32>>,
    follow: bool,
    /// 终端上一次报来的目录
    followed: Option<String>,
    jobs: Vec<Job>,
    serial: u64,
    edits: Vec<Edit>,
    /// 各处的主目录（列过一次才知道）
    homes: HashMap<Site, String>,
    /// 左栏换来换去时各处上次看的目录
    last_dirs: HashMap<Site, String>,
    focus: FocusHandle,
    /// 左栏选一处的弹层里的搜索框
    query: Entity<InputState>,
    _poll: Option<Task<()>>,
    _watch: Subscription,
}

impl EventEmitter<FilesEvent> for FilesView {}

impl Focusable for FilesView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for FilesView {
    fn drop(&mut self) {
        // 有改动没传回去的副本是唯一的一份：留着（关掉时说一声在哪，见 `SshPage::prune_files`）
        for edit in self.edits.iter().filter(|edit| !edit.unsynced()) {
            edit.discard();
        }
    }
}

/// 终端标题里的当前目录。多数发行版 bash 默认的提示符把标题设成 `用户名@主机名: 目录`（Debian、
/// Ubuntu）或 `用户名@主机名:目录`（Fedora、RHEL）；别的写法认不出。
pub(crate) fn title_dir(title: &str) -> Option<&str> {
    let (who, dir) = title.split_once(':')?;
    let dir = dir.trim();
    let named = who.contains('@') && !who.contains(char::is_whitespace);
    (named && (dir == "~" || dir.starts_with("~/") || dir.starts_with('/'))).then_some(dir)
}

/// 修改时间写成「今天 10:12」「昨天 18:40」「11-30 22:10」，不是今年的写日期。
fn when_text(mtime: u64, now: fr_ui::clock::At) -> String {
    let at = match fr_ui::clock::at(mtime as i64) {
        Some(at) if mtime > 0 => at,
        _ => return String::new(),
    };
    let time = at.format("%H:%M").to_string();
    match (now.date_naive() - at.date_naive()).num_days() {
        0 => tf!("今天 {time}", time),
        1 => tf!("昨天 {time}", time),
        _ if at.year() == now.year() => at.format("%m-%d %H:%M").to_string(),
        _ => at.format("%Y-%m-%d").to_string(),
    }
}

/// 文件、文件夹的名字能不能用。
fn valid_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['/', '\\']) && name != "." && name != ".."
}

/// 路径拆成前面一截和最后一段（顶栏里后一段加粗）。
fn split_path(path: &str) -> (&str, &str) {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(at) if at + 1 < trimmed.len() => (&path[..at + 1], &trimmed[at + 1..]),
        _ => ("", path),
    }
}

/// `path` 是 `parent` 里面直接的一项时，它的名字。
fn child_name<'a>(parent: &str, path: &'a str) -> Option<&'a str> {
    let rest = path.strip_prefix(parent)?;
    let name = match parent.ends_with('/') {
        true => rest,
        false => rest.strip_prefix('/')?,
    };
    valid_name(name).then_some(name)
}

impl FilesView {
    pub(crate) fn new(
        app: Entity<AppState>,
        home: String,
        host: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let right = Site {
            via: home.clone(),
            host: Some(host),
        };
        Self::between(app, home, right, String::new(), window, cx)
    }

    /// 右栏是主机 `key` 自己的文件（它装了 kuaid），从目录 `dir` 开始，空的是主目录。
    pub(crate) fn of_machine(
        app: Entity<AppState>,
        key: String,
        dir: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let right = Site {
            via: key,
            host: None,
        };
        Self::between(app, LOCAL.to_string(), right, dir, window, cx)
    }

    /// 右栏现在看着的目录。
    pub(crate) fn dir(&self) -> String {
        self.pane(Side::Right).path.clone()
    }

    fn between(
        app: Entity<AppState>,
        home: String,
        right: Site,
        dir: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let left = Self::local_site();
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索主机")));
        let watch = cx.subscribe(&query, |_, _, _: &InputEvent, cx| cx.notify());
        let mut this = Self {
            app,
            home,
            host: right.host.clone(),
            panes: [Pane::new(left), Pane::new(right)],
            active: Side::Right,
            width: Rc::new(Cell::new(f32::INFINITY)),
            follow: false,
            followed: None,
            jobs: Vec::new(),
            serial: 0,
            edits: Vec::new(),
            homes: HashMap::new(),
            last_dirs: HashMap::new(),
            focus: cx.focus_handle(),
            query,
            _poll: None,
            _watch: watch,
        };
        this.load(Side::Left, String::new(), window, cx);
        this.load(Side::Right, dir, window, cx);
        this._poll = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(EDIT_POLL).await;
                let alive = this.update_in(cx, |this, window, cx| this.check_edits(window, cx));
                if alive.is_err() {
                    return;
                }
            }
        }));
        this
    }

    pub(crate) fn following(&self) -> bool {
        self.follow
    }

    /// 正在传、等着传。
    pub(crate) fn busy(&self) -> bool {
        self.jobs.iter().any(Job::live)
    }

    /// 改动没传回主机的编辑副本（这一页关掉时留着）。
    pub(crate) fn unsynced_copies(&self) -> Vec<PathBuf> {
        (self.edits.iter())
            .filter(|edit| edit.unsynced())
            .map(|edit| edit.local.clone())
            .collect()
    }

    /// 终端的目录（标题里认出来的，`~` 开头的是主目录下的）：开着跟随、和上次报的不一样就进去。
    pub(crate) fn follow_dir(&mut self, dir: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.follow || self.followed.as_deref() == Some(dir) {
            return;
        }
        let pane = &self.panes[Side::Right.ix()];
        let path = match (dir.strip_prefix('~'), self.homes.get(&pane.site)) {
            (None, _) => dir.to_string(),
            (Some(rest), Some(home)) => join(home, rest.trim_start_matches('/')),
            // 主目录在哪还不知道：等列过一次再说
            (Some(_), None) => return,
        };
        self.followed = Some(dir.to_string());
        if path.trim_end_matches('/') != pane.path {
            self.load(Side::Right, path, window, cx);
        }
    }

    // ---- 数据 ----

    fn local_site() -> Site {
        Site {
            via: LOCAL.to_string(),
            host: None,
        }
    }

    fn pane(&self, side: Side) -> &Pane {
        &self.panes[side.ix()]
    }

    /// 右栏的 SSH 主机怎么连；不是 SSH 主机的没有。
    fn host_way(&self, cx: &App) -> Option<HostWay> {
        let app = self.app.read(cx);
        let host = app
            .ssh_host(&self.home, self.host.as_ref()?)
            .unwrap_or_default();
        Some(app.ssh_way(&self.home, &host))
    }

    /// 一处的图标：本机、别的电脑、SSH 主机。
    fn glyph(&self, site: &Site, cx: &App) -> AnyElement {
        match (&site.host, site.via == LOCAL) {
            (Some(id), _) => {
                let app = self.app.read(cx);
                let host = app.ssh_host(&site.via, id).unwrap_or_default();
                let way = app.ssh_way(&site.via, &host);
                super::ways::way_mark(15., &way, cx)
            }
            (None, true) => ui::icon(IconName::Monitor).into_any_element(),
            (None, false) => ui::icon(IconName::Server).into_any_element(),
        }
    }

    fn site_name(&self, site: &Site, cx: &App) -> SharedString {
        let app = self.app.read(cx);
        match &site.host {
            None => app.machine_name(&site.via),
            Some(id) => match app.ssh_host(&site.via, id) {
                Some(host) => host.name.into(),
                None => id.clone().into(),
            },
        }
    }

    fn ask(&self, site: &Site, path: &str) -> SftpAsk {
        SftpAsk {
            place: Place {
                host: site.host.clone(),
                path: path.to_string(),
            },
            ..Default::default()
        }
    }

    fn connect(&self, via: &str, cx: &mut Context<Self>) -> fr_ui::app_state::Connecting {
        self.app.update(cx, |app, cx| app.ssh_connect(via, cx))
    }

    fn fail(text: String, window: &mut Window, cx: &mut App) {
        window.push_notification(fr_ui::failure::from_text(&text), cx);
    }

    /// 列出 `path`（空的是主目录）。
    fn load(&mut self, side: Side, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let pane = &mut self.panes[side.ix()];
        pane.turn += 1;
        pane.load = Load::Loading;
        pane.asked = path.clone();
        let (turn, site) = (pane.turn, pane.site.clone());
        let ask = self.ask(&site, &path);
        let connecting = self.connect(&site.via, cx);
        cx.spawn_in(window, async move |this, cx| {
            let listed = async {
                let conn = connecting.await.map_err(|err| anyhow!(err.to_string()))?;
                conn.sftp_list(ask).await
            }
            .await;
            this.update_in(cx, |this, window, cx| {
                this.loaded(side, turn, listed, window, cx)
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn loaded(
        &mut self,
        side: Side,
        turn: u64,
        listed: anyhow::Result<SftpListing>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Self {
            panes,
            homes,
            last_dirs,
            ..
        } = self;
        let pane = &mut panes[side.ix()];
        if pane.turn != turn {
            return;
        }
        match listed {
            Ok(listing) => {
                if pane.asked.is_empty() {
                    homes.insert(pane.site.clone(), listing.path.clone());
                }
                last_dirs.insert(pane.site.clone(), listing.path.clone());
                if pane.path != listing.path {
                    // 到上一级：停在刚才那个目录上
                    let came = child_name(&listing.path, &pane.path).and_then(|name| {
                        let at = (listing.entries.iter()).position(|entry| entry.name == name)?;
                        Some((at, name.to_string()))
                    });
                    pane.picked.clear();
                    (pane.anchor, pane.cursor) = (None, None);
                    match came {
                        Some((at, name)) => {
                            pane.picked.insert(name.clone());
                            (pane.anchor, pane.cursor) = (Some(name.clone()), Some(name));
                            pane.scroll.scroll_to_item(at, ScrollStrategy::Center);
                        }
                        None => pane.scroll.scroll_to_item(0, ScrollStrategy::Top),
                    }
                }
                pane.path = listing.path;
                pane.parent = listing.parent;
                pane.entries = listing.entries;
                pane.can = listing.can;
                pane.load = Load::Ready;
                let entries = &pane.entries;
                pane.picked
                    .retain(|name| entries.iter().any(|entry| entry.name == *name));
            }
            // 进不去的目录：留在原来的目录，说明原因
            Err(err) if !pane.path.is_empty() && pane.asked != pane.path => {
                pane.load = Load::Ready;
                pane.asked = pane.path.clone();
                let text = tf!("无法打开目录：{err}", err = format!("{err:#}"));
                Self::fail(text, window, cx);
            }
            Err(err) => pane.load = Load::Failed(format!("{err:#}").into()),
        }
        cx.notify();
    }

    fn refresh(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.pane(side);
        let path = match pane.path.is_empty() {
            true => pane.asked.clone(),
            false => pane.path.clone(),
        };
        self.load(side, path, window, cx);
    }

    /// 列着 `dir` 的那几栏重新列一遍（传完、删完以后）。
    fn refresh_dir(&mut self, site: &Site, dir: &str, window: &mut Window, cx: &mut Context<Self>) {
        for side in [Side::Left, Side::Right] {
            let pane = self.pane(side);
            if pane.site == *site && pane.path == dir {
                self.refresh(side, window, cx);
            }
        }
    }

    fn up(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(parent) = self.pane(side).parent.clone() {
            self.load(side, parent, window, cx);
        }
    }

    /// 左栏换一处。
    fn set_source(&mut self, site: Site, window: &mut Window, cx: &mut Context<Self>) {
        if self.pane(Side::Left).site == site {
            return;
        }
        let path = self.last_dirs.get(&site).cloned().unwrap_or_default();
        self.panes[Side::Left.ix()] = Pane::new(site);
        self.load(Side::Left, path, window, cx);
    }

    /// 左栏可选的：本机、名单里的各台电脑，远程页的各台有文件的主机（右栏那台除外）。主机由和右栏那台之间
    /// 传输的那台电脑来列（见 [`Self::way`]），传的时候连接接着用。
    fn sources(&self, cx: &App) -> Vec<Site> {
        let app = self.app.read(cx);
        let right = &self.pane(Side::Right).site;
        let mut sites: Vec<Site> = (app.machine_keys().into_iter())
            .map(|via| Site { via, host: None })
            .filter(|site| site != right)
            .collect();
        for host in app.ssh_every_host(&self.home) {
            let way = app.ssh_way(&self.home, &host);
            if Some(&host.id) == self.host.as_ref() || !has_look(&way, Look::Files) {
                continue;
            }
            let mut site = Site {
                via: self.home.clone(),
                host: Some(host.id),
            };
            if let Some(runner) = self.way(&site, right, cx).runner {
                site.via = runner;
            }
            sites.push(site);
        }
        sites
    }

    // ---- 由哪台传 ----

    /// 电脑 `key` 连 SSH 主机 `id` 走哪条：固定的，没固定的看上次连通的。
    fn reach(&self, key: &str, id: &str, cx: &App) -> Reach {
        let app = self.app.read(cx);
        let store = app.ssh_store(key);
        let me = app.ssh_machine(key);
        let route = match store.resolved(id).and_then(|host| host.route) {
            Some(pin) => Some(pin),
            None => (me.as_deref())
                .and_then(|me| store.last_route(id, me))
                .map(str::to_string),
        };
        match route {
            None => Reach::Unknown,
            Some(route) if route == DIRECT || Some(&route) == me.as_ref() => Reach::Direct,
            Some(route) => Reach::Via(route),
        }
    }

    /// 机器标识是名单里的哪台电脑。
    fn machine_key(&self, machine: &str, cx: &App) -> Option<String> {
        let app = self.app.read(cx);
        (app.machine_keys().into_iter())
            .find(|key| app.ssh_machine(key).as_deref() == Some(machine))
    }

    /// 「经 X」：X 是这台电脑写「经本机」。
    fn via_label(&self, key: &str, cx: &App) -> SharedString {
        match key == LOCAL {
            true => tr("经本机").into(),
            false => tf!("经 {m}", m = self.app.read(cx).machine_name(key)).into(),
        }
    }

    /// 经机器标识 `machine` 那台。
    fn via_machine(&self, machine: &str, cx: &App) -> SharedString {
        match self.machine_key(machine, cx) {
            Some(key) => self.via_label(&key, cx),
            None => {
                let name = self.app.read(cx).ssh_machine_name(&self.home, machine);
                tf!("经 {m}", m = name).into()
            }
        }
    }

    /// 电脑 `key` 够得着主机 `id` 的文件：它的列表里有（关了同步的那台可能没有），插件连的它也装着那个插件。
    fn knows(&self, key: &str, id: &str, cx: &App) -> bool {
        let app = self.app.read(cx);
        (app.ssh_store(key).host(id))
            .is_some_and(|host| has_look(&app.ssh_way(key, host), Look::Files))
    }

    /// `a`、`b` 两处之间由哪台传。
    fn way(&self, a: &Site, b: &Site, cx: &App) -> Way {
        match (&a.host, &b.host) {
            (None, Some(id)) => self.machine_way(&a.via, id, &b.via, cx),
            (Some(id), None) => self.machine_way(&b.via, id, &a.via, cx),
            (Some(from), Some(to)) => self.relay_way(from, to, cx),
            (None, None) if a.via == b.via => Way {
                runner: Some(a.via.clone()),
                label: tr("直传").into(),
                direct: true,
                pair: false,
            },
            (None, None) => Way {
                runner: None,
                label: tr("经本机").into(),
                direct: false,
                pair: false,
            },
        }
    }

    /// 电脑 `machine` 自己的文件和 SSH 主机 `id`（由 `home` 列着）之间：由那台电脑传，它直连那台
    /// 主机是直传。
    fn machine_way(&self, machine: &str, id: &str, home: &str, cx: &App) -> Way {
        if self.knows(machine, id, cx) {
            let (label, direct) = match self.reach(machine, id, cx) {
                Reach::Via(via) => (self.via_machine(&via, cx), false),
                _ => (tr("直传").into(), true),
            };
            return Way {
                runner: Some(machine.to_string()),
                label,
                direct,
                pair: false,
            };
        }
        // 那台的列表里没有这台主机（关了同步）：两边的 kuaid 各管一头，这边在中间传
        let label = match machine == LOCAL {
            true => self.via_label(home, cx),
            false => self.via_label(LOCAL, cx),
        };
        Way {
            runner: None,
            label,
            direct: false,
            pair: false,
        }
    }

    /// 两台 SSH 主机之间：由两边都能直连的那台中转，先看右栏终端走的那台；没有就经本机。同一内网的
    /// 由那台让来源直接传给目标。
    fn relay_way(&self, from: &str, to: &str, cx: &App) -> Way {
        let reach = (self.host.as_ref()).map(|host| self.reach(&self.home, host, cx));
        let first = match reach {
            Some(Reach::Via(via)) => self.machine_key(&via, cx),
            _ => None,
        };
        let first = first.unwrap_or_else(|| self.home.clone());
        let app = self.app.read(cx);
        let mut keys = vec![first];
        for key in app.machine_keys() {
            if !keys.contains(&key) && app.ssh_conn(&key).is_some() {
                keys.push(key);
            }
        }
        let both = |key: &String| self.knows(key, from, cx) && self.knows(key, to, cx);
        let relays: Vec<Relay> = (keys.iter().filter(|key| both(key)))
            .map(|key| Relay {
                key: key.clone(),
                from: self.reach(key, from, cx),
                to: self.reach(key, to, cx),
            })
            .collect();
        let mut runner = pick_relay(&relays).unwrap_or(LOCAL).to_string();
        // 本机的列表里没有这两台（关了同步）：交给窗口那台
        if !both(&runner) {
            runner = self.home.clone();
        }
        if app.ssh_store(&runner).direct_pair(from, to) {
            return Way {
                runner: Some(runner),
                label: tr("直传").into(),
                direct: true,
                pair: true,
            };
        }
        Way {
            label: self.via_label(&runner, cx),
            runner: Some(runner),
            direct: false,
            pair: false,
        }
    }

    fn toggle_follow(&mut self, cx: &mut Context<Self>) {
        self.follow = !self.follow;
        self.followed = None;
        if self.follow {
            cx.emit(FilesEvent::Follow);
        }
        cx.notify();
    }

    // ---- 选择 ----

    fn click_row(
        &mut self,
        side: Side,
        name: &str,
        modifiers: Modifiers,
        count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active = side;
        self.focus.focus(window, cx);
        let pane = &mut self.panes[side.ix()];
        let extend = modifiers.secondary(cx);
        if count >= 2 && !extend && !modifiers.shift {
            match pane.entry(name).map(|entry| entry.dir) {
                Some(true) => {
                    let path = pane.full(name);
                    self.load(side, path, window, cx);
                }
                Some(false) => self.transfer(side, vec![name.to_string()], window, cx),
                None => {}
            }
            return;
        }
        let at = |name: &str| pane.entries.iter().position(|entry| entry.name == name);
        let range = match (
            modifiers.shift,
            pane.anchor.as_deref().and_then(at),
            at(name),
        ) {
            (true, Some(from), Some(to)) => Some(from.min(to)..=from.max(to)),
            _ => None,
        };
        match range {
            Some(range) => {
                pane.picked = (pane.entries[range].iter())
                    .map(|entry| entry.name.clone())
                    .collect();
            }
            None if extend => {
                if !pane.picked.remove(name) {
                    pane.picked.insert(name.to_string());
                }
                pane.anchor = Some(name.to_string());
            }
            None => {
                pane.picked = BTreeSet::from([name.to_string()]);
                pane.anchor = Some(name.to_string());
            }
        }
        pane.cursor = Some(name.to_string());
        cx.notify();
    }

    /// 只选 `name`（新建、改名以后；列表刷新时它不在就不选了）。
    fn pick_only(&mut self, side: Side, name: &str) {
        let pane = &mut self.panes[side.ix()];
        pane.picked = BTreeSet::from([name.to_string()]);
        (pane.anchor, pane.cursor) = (Some(name.to_string()), Some(name.to_string()));
    }

    /// 键盘移到第 `to` 行：只选它；`extend`（按着 Shift）是从上一下点的那一行选到它。
    fn move_cursor(&mut self, side: Side, to: usize, extend: bool, cx: &mut Context<Self>) {
        let pane = &mut self.panes[side.ix()];
        let Some(name) = pane.entries.get(to).map(|entry| entry.name.clone()) else {
            return;
        };
        let from = (pane.anchor.as_deref())
            .filter(|_| extend)
            .and_then(|anchor| pane.entries.iter().position(|entry| entry.name == anchor));
        match from {
            Some(from) => {
                pane.picked = (pane.entries[from.min(to)..=from.max(to)].iter())
                    .map(|entry| entry.name.clone())
                    .collect();
            }
            None => {
                pane.picked = BTreeSet::from([name.clone()]);
                pane.anchor = Some(name.clone());
            }
        }
        pane.cursor = Some(name);
        pane.scroll.scroll_to_item(to, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return;
        }
        let side = self.active;
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let all = key == "a" && modifiers.secondary(cx);
        let pane = self.pane(side);
        let count = pane.entries.len();
        let current = (pane.cursor.as_deref())
            .and_then(|name| pane.entries.iter().position(|entry| entry.name == name));
        const PAGE: usize = 15;
        let to = match key {
            "down" => Some(current.map_or(0, |at| at + 1)),
            "up" => Some(current.map_or(0, |at| at.saturating_sub(1))),
            "pagedown" => Some(current.map_or(0, |at| at + PAGE)),
            "pageup" => Some(current.map_or(0, |at| at.saturating_sub(PAGE))),
            "home" => Some(0),
            "end" => Some(usize::MAX),
            _ => None,
        };
        if let Some(to) = to {
            cx.stop_propagation();
            if count > 0 {
                self.move_cursor(side, to.min(count - 1), modifiers.shift, cx);
            }
            return;
        }
        let picked: Vec<String> = pane.picked.iter().cloned().collect();
        // 只选了一个目录：回车是进去
        let enter_dir = match picked.as_slice() {
            [name] => (pane.entry(name))
                .filter(|entry| entry.dir)
                .map(|_| pane.full(name)),
            _ => None,
        };
        match key {
            "enter" => match enter_dir {
                Some(path) => self.load(side, path, window, cx),
                None if picked.is_empty() => return,
                None => self.transfer(side, picked, window, cx),
            },
            "backspace" => self.up(side, window, cx),
            "delete" if !picked.is_empty() && pane.can(Can::Remove) => {
                self.remove(side, picked, window, cx)
            }
            "f2" if picked.len() == 1 && pane.can(Can::Rename) => {
                self.rename(side, &picked[0], window, cx)
            }
            "f5" => self.refresh(side, window, cx),
            "a" if all => {
                let pane = &mut self.panes[side.ix()];
                pane.picked = (pane.entries.iter())
                    .map(|entry| entry.name.clone())
                    .collect();
                cx.notify();
            }
            "escape" if !picked.is_empty() => {
                let pane = &mut self.panes[side.ix()];
                pane.picked.clear();
                (pane.anchor, pane.cursor) = (None, None);
                cx.notify();
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// 右键点在 `name` 上：它在选中的里面就是对选中的全部，不然只对它。
    fn target(&self, side: Side, name: &str) -> Target {
        let pane = self.pane(side);
        let names = match pane.picked.contains(name) {
            true => pane.picked.iter().cloned().collect(),
            false => vec![name.to_string()],
        };
        Target {
            side,
            name: name.to_string(),
            names,
        }
    }

    // ---- 传输 ----

    /// 把这一栏的 `names` 传到另一栏列着的目录里。目标有同名的先问：来源、目标在问的时候定下（之后
    /// 终端换了目录、跟着进了别处都不影响），只有问过的同名项覆盖。
    fn transfer(
        &mut self,
        side: Side,
        names: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (src, dst) = (self.pane(side), self.pane(side.other()));
        if names.is_empty() || !dst.ready() {
            return;
        }
        if !dst.can(Can::Write) {
            let place = self.site_name(&dst.site, cx);
            return Self::fail(tf!("{place} 不支持写入", place), window, cx);
        }
        if src.site == dst.site && src.path == dst.path {
            let text = tr("两栏为同一目录，未传输").to_string();
            window.push_notification(Notification::warning(text), cx);
            return;
        }
        // 名字要拼到目标目录下面，主机回的不可信：带分隔符、控制字符的拼出来会走出目标目录
        if let Some(name) = names.iter().find(|name| !sftp_name_ok(name)) {
            let text = tf!("无法传输 {name}：名称含有不支持的字符", name);
            return Self::fail(text, window, cx);
        }
        let clashes: Vec<String> = (names.iter())
            .filter(|name| dst.entry(name).is_some())
            .cloned()
            .collect();
        let plan = self.plan(side, &names, cx);
        if clashes.is_empty() {
            self.enqueue(plan, &[], window, cx);
            return;
        }
        // 「仅传新文件」：同名的不传
        let fresh: Vec<String> = (names.iter())
            .filter(|name| !clashes.contains(name))
            .cloned()
            .collect();
        let fresh = (!fresh.is_empty()).then(|| self.plan(side, &fresh, cx));
        let place = format!("{}:{}", self.site_name(&dst.site, cx), dst.path);
        let description = clash_text(&place, &clashes);
        let this = cx.entity().downgrade();
        fr_ui::ui::confirm_clash(
            description,
            tr("跳过同名项"),
            window,
            cx,
            move |overwrite, window, cx| {
                this.update(cx, |this, cx| match (overwrite, &fresh) {
                    (true, _) => this.enqueue(plan.clone(), &clashes, window, cx),
                    (false, Some(fresh)) => this.enqueue(fresh.clone(), &[], window, cx),
                    (false, None) => {}
                })
                .ok();
            },
        );
    }

    /// 把这一栏的 `names` 传到另一栏现在列着的目录：来源、目标照现在的定下。
    fn plan(&self, side: Side, names: &[String], cx: &App) -> Plan {
        let (src, dst) = (self.pane(side), self.pane(side.other()));
        let route = format!(
            "{} → {}:{}",
            self.site_name(&src.site, cx),
            self.site_name(&dst.site, cx),
            dst.path
        );
        let items = (names.iter())
            .filter(|name| src.entry(name).is_some())
            .map(|name| {
                (
                    name.clone(),
                    (src.site.clone(), src.full(name)),
                    (dst.site.clone(), dst.full(name)),
                )
            })
            .collect();
        Plan {
            up: side == Side::Left,
            route: route.into(),
            items,
        }
    }

    /// 排进队列。`overwrite`：问过、可以覆盖的同名项。
    fn enqueue(
        &mut self,
        plan: Plan,
        overwrite: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (name, from, to) in plan.items {
            let replace = overwrite.contains(&name);
            let route = plan.route.clone();
            self.push_job(
                name,
                from,
                to,
                (replace, plan.up),
                route,
                After::Nothing,
                cx,
            );
        }
        self.kick(window, cx);
    }

    // ---- 拖进终端的文件 ----

    /// 把这台电脑上的 `paths` 传到右栏那台主机的 `dir` 里（终端所在的目录：`~` 开头的是主目录下的，
    /// None 是主目录）。先列一遍那个目录：有同名的先问。
    pub(crate) fn upload(
        &mut self,
        paths: Vec<PathBuf>,
        dir: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        let site = self.pane(Side::Right).site.clone();
        let home = self.homes.get(&site).cloned();
        let connecting = self.connect(&site.via, cx);
        cx.spawn_in(window, async move |this, cx| {
            let host = site.host.clone();
            let ask = |path: String| SftpAsk {
                place: Place {
                    host: host.clone(),
                    path,
                },
                ..Default::default()
            };
            let listed = async {
                let conn = connecting.await.map_err(|err| anyhow!(err.to_string()))?;
                let under_home = match dir.as_deref() {
                    None => Some(""),
                    Some(dir) => dir.strip_prefix('~'),
                };
                let (home, target) = match under_home {
                    None => (home, dir.clone().unwrap_or_default()),
                    Some(rest) => {
                        // 主目录在哪还不知道：先问
                        let home = match home {
                            Some(home) => home,
                            None => conn.sftp_list(ask(String::new())).await?.path,
                        };
                        let target = match rest.trim_start_matches('/') {
                            "" => home.clone(),
                            rest => join(&home, rest),
                        };
                        (Some(home), target)
                    }
                };
                let listing = conn.sftp_list(ask(target)).await?;
                anyhow::Ok((home, listing))
            }
            .await;
            this.update_in(cx, |this, window, cx| match listed {
                Ok((home, listing)) => {
                    if let Some(home) = home {
                        this.homes.insert(site, home);
                    }
                    this.upload_into(paths, listing, window, cx);
                }
                Err(err) => {
                    let text = tf!("无法上传：{err}", err = format!("{err:#}"));
                    Self::fail(text, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// 目标目录列出来了：有同名的先问，再排进队列。
    fn upload_into(
        &mut self,
        paths: Vec<PathBuf>,
        listing: SftpListing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items: Vec<(String, String)> = (paths.iter())
            .filter_map(|path| {
                let name = path.file_name()?.to_string_lossy().to_string();
                Some((name, path.to_string_lossy().to_string()))
            })
            .collect();
        let taken = |name: &&String| listing.entries.iter().any(|entry| entry.name == **name);
        let clashes: Vec<String> = (items.iter())
            .map(|item| &item.0)
            .filter(taken)
            .cloned()
            .collect();
        if clashes.is_empty() {
            self.enqueue_upload(&items, &listing.path, &[], window, cx);
            return;
        }
        let site = self.pane(Side::Right).site.clone();
        let place = format!("{}:{}", self.site_name(&site, cx), listing.path);
        let description = clash_text(&place, &clashes);
        let (this, dir) = (cx.entity().downgrade(), listing.path);
        fr_ui::ui::confirm_clash(
            description,
            tr("仅上传新文件"),
            window,
            cx,
            move |overwrite, window, cx| {
                // 「仅上传新文件」：同名的不传
                let picked: Vec<(String, String)> = match overwrite {
                    true => items.clone(),
                    false => (items.iter())
                        .filter(|(name, _)| !clashes.contains(name))
                        .cloned()
                        .collect(),
                };
                if picked.is_empty() {
                    return;
                }
                let overwrite = if overwrite {
                    clashes.clone()
                } else {
                    Vec::new()
                };
                this.update(cx, |this, cx| {
                    this.enqueue_upload(&picked, &dir, &overwrite, window, cx)
                })
                .ok();
            },
        );
    }

    /// `items`：名字和这台电脑上的路径。`overwrite`：问过、可以覆盖的同名项。
    fn enqueue_upload(
        &mut self,
        items: &[(String, String)],
        dir: &str,
        overwrite: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (local, site) = (Self::local_site(), self.pane(Side::Right).site.clone());
        let route: SharedString = format!(
            "{} → {}:{}",
            self.site_name(&local, cx),
            self.site_name(&site, cx),
            dir
        )
        .into();
        for (name, path) in items {
            self.push_job(
                name.clone(),
                (local.clone(), path.clone()),
                (site.clone(), join(dir, name)),
                (overwrite.contains(name), true),
                route.clone(),
                After::Nothing,
                cx,
            );
        }
        self.kick(window, cx);
    }

    fn push_job(
        &mut self,
        name: String,
        from: (Site, String),
        to: (Site, String),
        (overwrite, up): (bool, bool),
        route: SharedString,
        after: After,
        cx: &App,
    ) {
        self.serial += 1;
        let way = self.way(&from.0, &to.0, cx);
        self.jobs.push(Job {
            id: self.serial,
            name: name.into(),
            from,
            to,
            overwrite,
            up,
            route,
            way,
            state: JobState::Waiting,
            step: SftpProgress::default(),
            marks: VecDeque::new(),
            after,
            task: None,
        });
        // 传完的留得太多就去掉最早的
        let kept = self.jobs.iter().filter(|job| !job.live()).count();
        if kept > KEPT_MAX {
            let mut extra = kept - KEPT_MAX;
            self.jobs.retain(|job| {
                let drop = !job.live() && extra > 0;
                extra -= drop as usize;
                !drop
            });
        }
    }

    /// 排着的开始传（同时最多 [`RUNNING_MAX`] 个）。
    fn kick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        loop {
            let running = (self.jobs.iter())
                .filter(|job| matches!(job.state, JobState::Running))
                .count();
            let next = (self.jobs.iter())
                .find(|job| matches!(job.state, JobState::Waiting))
                .map(|job| job.id);
            match next {
                Some(id) if running < RUNNING_MAX => self.start(id, window, cx),
                _ => break,
            }
        }
        cx.notify();
    }

    fn start(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(job) = self.jobs.iter().find(|job| job.id == id) else {
            return;
        };
        let ((from_site, from_path), (to_site, to_path)) = (job.from.clone(), job.to.clone());
        let overwrite = job.overwrite;
        // 有做这次传输的那台：两头都交给它；没有的两头各归各的 kuaid
        let pair = job.way.pair;
        let (one, connecting) = match job.way.runner.clone() {
            Some(runner) => {
                let conn = self.connect(&runner, cx);
                (true, (conn.clone(), conn))
            }
            None => (
                from_site.via == to_site.via,
                (
                    self.connect(&from_site.via, cx),
                    self.connect(&to_site.via, cx),
                ),
            ),
        };
        let executor = cx.background_executor().clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let outcome = async {
                let from = Spot {
                    conn: (connecting.0.await).map_err(|err| anyhow!(err.to_string()))?,
                    host: from_site.host,
                    path: from_path,
                };
                let to = Spot {
                    conn: (connecting.1.await).map_err(|err| anyhow!(err.to_string()))?,
                    host: to_site.host,
                    path: to_path,
                };
                // 这个任务被丢掉（取消）时 `_stopper` 跟着丢掉，后台那边收尾
                let (mut steps, _stopper) =
                    transfer::start(from, to, (one, pair), overwrite, &executor);
                while let Some(step) = steps.next().await {
                    match step {
                        Step::Progress(step) => {
                            this.update(cx, |this, cx| this.progress(id, step, cx))?
                        }
                        Step::Done { files, bytes } => return Ok((files, bytes)),
                        Step::Failed(err) => return Err(anyhow!(err)),
                    }
                }
                Err(anyhow!(tr("连接已断开")))
            }
            .await;
            this.update_in(cx, |this, window, cx| {
                this.finished(id, outcome, window, cx)
            })
            .ok();
        });
        if let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) {
            job.state = JobState::Running;
            job.task = Some(task);
        }
    }

    fn progress(&mut self, id: u64, step: SftpProgress, cx: &mut Context<Self>) {
        // 请了直传、那台改了中转：队列里改写「经 X」
        let fallback = (self.jobs.iter().find(|job| job.id == id))
            .filter(|job| job.way.pair && !step.direct)
            .and_then(|job| job.way.runner.clone())
            .map(|runner| (self.via_label(&runner, cx), runner));
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else {
            return;
        };
        if let Some((label, runner)) = fallback {
            job.way = Way {
                runner: Some(runner),
                label,
                direct: false,
                pair: false,
            };
        }
        let now = Instant::now();
        job.marks.push_back((now, step.done));
        while job.marks.len() > 2
            && (job.marks.front()).is_some_and(|mark| now.duration_since(mark.0).as_secs() >= 3)
        {
            job.marks.pop_front();
        }
        job.step = step;
        cx.notify();
    }

    fn finished(
        &mut self,
        id: u64,
        outcome: anyhow::Result<(u32, u64)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else {
            return;
        };
        let ok = outcome.is_ok();
        job.state = match outcome {
            Ok((files, bytes)) => JobState::Done(files, bytes),
            Err(err) => JobState::Failed(format!("{err:#}").into()),
        };
        job.task = None;
        let (after, (site, path)) = (job.after, job.to.clone());
        if ok {
            // 传成的过一会儿自己从队列里去掉；失败、取消的留着
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(DONE_KEPT).await;
                this.update(cx, |this, cx| {
                    this.jobs.retain(|job| job.id != id);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        self.settle(after, ok, window, cx);
        if let Some(dir) = path.rfind('/').map(|at| &path[..at.max(1)]) {
            // 盘的根目录列出来带着末尾的斜杠
            let dirs = [dir.to_string(), format!("{dir}/")];
            for dir in dirs {
                self.refresh_dir(&site, &dir, window, cx);
            }
        }
        self.kick(window, cx);
    }

    /// 取消正在传的、排着的；传完的从队列里去掉。
    fn close_job(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.jobs.iter().position(|job| job.id == id) else {
            return;
        };
        if !self.jobs[at].live() {
            self.jobs.remove(at);
            cx.notify();
            return;
        }
        let job = &mut self.jobs[at];
        job.task = None;
        job.state = JobState::Cancelled;
        let after = job.after;
        self.settle(after, false, window, cx);
        self.kick(window, cx);
    }

    // ---- 编辑 ----

    /// 「编辑」的传输有了结果。
    fn settle(&mut self, after: After, ok: bool, window: &mut Window, cx: &mut Context<Self>) {
        match after {
            After::Nothing => {}
            After::Open(id) => {
                let Some(at) = self.edits.iter().position(|edit| edit.id == id) else {
                    return;
                };
                let stamp = stamp(&self.edits[at].local).filter(|_| ok);
                match stamp {
                    Some(stamp) => {
                        self.edits[at].seen = Some(stamp);
                        let path = self.edits[at].local.to_string_lossy().into_owned();
                        fr_ui::shell::open_file(&path, window, cx);
                        self.read_base(id, window, cx);
                    }
                    // 没下载成：不留
                    None => self.edits.remove(at).discard(),
                }
            }
            After::Saved(id, stamp) => {
                let Some(edit) = self.edits.iter_mut().find(|edit| edit.id == id) else {
                    return;
                };
                edit.saving = false;
                if !ok {
                    // 没传成：副本留着，这一版不再自动传（队列里写着失败，点「重试」或再存一次盘）
                    edit.held = Some(stamp);
                    return;
                }
                edit.seen = Some(stamp);
                edit.held = None;
                self.read_base(id, window, cx);
            }
        }
    }

    /// 记下主机上那份现在的修改时间、大小（刚下载、刚传回）：下次传回前拿它对。
    fn read_base(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.edits.iter().find(|edit| edit.id == id) else {
            return;
        };
        let ask = self.ask(&edit.site, &edit.path);
        let connecting = self.connect(&edit.site.via, cx);
        cx.spawn_in(window, async move |this, cx| {
            let there = async {
                let conn = connecting.await.map_err(|err| anyhow!(err.to_string()))?;
                conn.sftp_stat(ask).await
            }
            .await;
            this.update(cx, |this, _| {
                if let Some(edit) = this.edits.iter_mut().find(|edit| edit.id == id) {
                    edit.base = there.ok().flatten().map(|entry| (entry.mtime, entry.size));
                }
            })
            .ok();
        })
        .detach();
    }

    /// 「编辑」：下载一份到本机，用默认程序打开。已经有副本的直接打开。
    fn edit(&mut self, side: Side, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.pane(side);
        let (site, path) = (pane.site.clone(), pane.full(name));
        let known = (self.edits.iter()).find(|edit| edit.site == site && edit.path == path);
        if let Some(edit) = known {
            if edit.seen.is_some() {
                let local = edit.local.to_string_lossy().into_owned();
                fr_ui::shell::open_file(&local, window, cx);
            }
            return;
        }
        self.serial += 1;
        let id = self.serial;
        // 同仓库文件页的副本：每次编辑独占一个子目录（别的主机、别的窗口编辑同名文件不会共用一份，
        // 也不会被别处清掉）；主机上的名字换成本机能用的，拼出来的路径不会走出这个子目录
        let local = fr_ui::copies::new_copy_dir().join(fr_ui::copies::local_file_name(name));
        let shown = local.to_string_lossy().replace('\\', "/");
        let route: SharedString = format!(
            "{} → {}",
            self.site_name(&site, cx),
            self.site_name(&Self::local_site(), cx)
        )
        .into();
        self.edits.push(Edit {
            id,
            local,
            site: site.clone(),
            path: path.clone(),
            seen: None,
            base: None,
            held: None,
            saving: false,
        });
        let (from, to) = ((site, path), (Self::local_site(), shown));
        self.push_job(
            name.to_string(),
            from,
            to,
            (true, false),
            route,
            After::Open(id),
            cx,
        );
        self.kick(window, cx);
    }

    /// 副本存过盘的传回去（传回失败、问过没覆盖的那一版不再自动传）。
    fn check_edits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut saves = Vec::new();
        for edit in &mut self.edits {
            let (Some(seen), false) = (edit.seen, edit.saving) else {
                continue;
            };
            let changed = |now: &(SystemTime, u64)| *now != seen && Some(*now) != edit.held;
            let Some(now) = stamp(&edit.local).filter(changed) else {
                continue;
            };
            edit.saving = true;
            saves.push((edit.id, now));
        }
        for (id, now) in saves {
            self.save_back(id, now, window, cx);
        }
    }

    /// 副本的 `now` 这一版传回主机。先看一眼主机上那份：下载、上次传回以后被改过、删了，先问
    /// （同仓库文件页的传回），不悄悄盖掉主机上的新改动、重建删了的文件。
    fn save_back(
        &mut self,
        id: u64,
        now: (SystemTime, u64),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(edit) = self.edits.iter().find(|edit| edit.id == id) else {
            return;
        };
        // 不知道主机上原来是什么样（当时没查成）：照传
        let Some(base) = edit.base else {
            return self.push_save(id, now, window, cx);
        };
        let name = (edit.path.rsplit('/').next())
            .unwrap_or_default()
            .to_string();
        let ask = self.ask(&edit.site, &edit.path);
        let connecting = self.connect(&edit.site.via, cx);
        cx.spawn_in(window, async move |this, cx| {
            let there = async {
                let conn = connecting.await.map_err(|err| anyhow!(err.to_string()))?;
                conn.sftp_stat(ask).await
            }
            .await;
            this.update_in(cx, |this, window, cx| {
                // 查不了（比如断线了）照传，传不上会报错
                let version = |there: Option<SftpEntry>| there.map(|it| (it.mtime, it.size));
                if !there.is_ok_and(|there| version(there) != Some(base)) {
                    return this.push_save(id, now, window, cx);
                }
                // 这一版先不传：覆盖了再传，没覆盖的下次存盘再问
                if let Some(edit) = this.edits.iter_mut().find(|edit| edit.id == id) {
                    edit.saving = false;
                    edit.held = Some(now);
                }
                let weak = cx.entity().downgrade();
                fr_ui::ui::confirm_in(
                    tr("覆盖主机上的文件？").to_string(),
                    tf!(
                        "主机上的 {name} 在下载后已修改或删除。上传将以本机副本覆盖或重建文件。",
                        name
                    ),
                    tr("上传并覆盖"),
                    true,
                    window,
                    cx,
                    move |window, cx| {
                        weak.update(cx, |this, cx| this.resave(id, false, window, cx))
                            .ok();
                    },
                );
            })
            .ok();
        })
        .detach();
    }

    /// 副本现在这一版再传一次：`check` 为真时先看主机上那份（「重试」），假的是问过、照传（覆盖）。
    fn resave(&mut self, id: u64, check: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.edits.iter_mut().find(|edit| edit.id == id) else {
            return;
        };
        let Some(now) = stamp(&edit.local).filter(|_| !edit.saving) else {
            return;
        };
        edit.saving = true;
        edit.held = None;
        match check {
            true => self.save_back(id, now, window, cx),
            false => self.push_save(id, now, window, cx),
        }
    }

    /// 副本的 `now` 这一版排进队列传回去。
    fn push_save(
        &mut self,
        id: u64,
        now: (SystemTime, u64),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(edit) = self.edits.iter().find(|edit| edit.id == id) else {
            return;
        };
        let (local, site, path) = (edit.local.clone(), edit.site.clone(), edit.path.clone());
        let name = (path.rsplit('/').next()).unwrap_or_default().to_string();
        let dir = path.rfind('/').map_or("", |at| &path[..at.max(1)]);
        let route: SharedString = format!(
            "{} → {}:{dir}",
            self.site_name(&Self::local_site(), cx),
            self.site_name(&site, cx)
        )
        .into();
        let from = (
            Self::local_site(),
            local.to_string_lossy().replace('\\', "/"),
        );
        let after = After::Saved(id, now);
        self.push_job(name, from, (site, path), (true, true), route, after, cx);
        self.kick(window, cx);
    }

    // ---- 新建、重命名、权限、删除 ----

    /// 请管着这一栏的 kuaid 依次做几件事，做完重新列一遍；出错的说明原因（`failed` 把原因写成一句）。
    fn run(
        &mut self,
        side: Side,
        method: &'static str,
        asks: Vec<SftpAsk>,
        failed: fn(String) -> String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let connecting = self.connect(&self.pane(side).site.via, cx);
        cx.spawn_in(window, async move |this, cx| {
            let done = async {
                let conn = connecting.await.map_err(|err| anyhow!(err.to_string()))?;
                for ask in asks {
                    conn.sftp_do(method, ask).await?;
                }
                anyhow::Ok(())
            }
            .await;
            this.update_in(cx, |this, window, cx| {
                if let Err(err) = done {
                    Self::fail(failed(format!("{err:#}")), window, cx);
                }
                this.refresh(side, window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn new_folder(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.pane(side);
        if !pane.ready() {
            return;
        }
        let (this, dir) = (cx.entity().downgrade(), pane.path.clone());
        fr_ui::ui::ask_name(
            tr("新建文件夹"),
            tr("文件夹名称"),
            String::new(),
            tr("新建"),
            false,
            Some(dir.clone().into()),
            window,
            cx,
            move |name, window, cx| {
                this.update(cx, |this, cx| {
                    if !valid_name(&name) {
                        let text = tr("名称不能包含斜杠，也不能是 . 或 ..").to_string();
                        return Self::fail(text, window, cx);
                    }
                    let site = this.pane(side).site.clone();
                    let ask = this.ask(&site, &join(&dir, &name));
                    let failed = |err: String| tf!("新建文件夹失败：{err}", err);
                    this.run(side, m::SFTP_MKDIR, vec![ask], failed, window, cx);
                    this.pick_only(side, &name);
                })
                .ok();
            },
        );
    }

    fn rename(&mut self, side: Side, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.pane(side);
        let (this, dir, old) = (cx.entity().downgrade(), pane.path.clone(), name.to_string());
        fr_ui::ui::ask_name(
            tr("重命名"),
            tr("新名称"),
            old.clone(),
            tr("重命名"),
            false,
            Some(pane.full(name).into()),
            window,
            cx,
            move |name, window, cx| {
                this.update(cx, |this, cx| {
                    if name == old {
                        return;
                    }
                    if !valid_name(&name) {
                        let text = tr("名称不能包含斜杠，也不能是 . 或 ..").to_string();
                        return Self::fail(text, window, cx);
                    }
                    let site = this.pane(side).site.clone();
                    let ask = SftpAsk {
                        to: Some(join(&dir, &name)),
                        ..this.ask(&site, &join(&dir, &old))
                    };
                    let failed = |err: String| tf!("重命名失败：{err}", err);
                    this.run(side, m::SFTP_RENAME, vec![ask], failed, window, cx);
                    this.pick_only(side, &name);
                })
                .ok();
            },
        );
    }

    fn chmod(&mut self, side: Side, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.pane(side);
        let Some(entry) = pane.entry(name) else {
            return;
        };
        let (this, path) = (cx.entity().downgrade(), pane.full(name));
        fr_ui::ui::ask_name(
            tr("修改权限"),
            tr("例如 644"),
            format!("{:o}", entry.mode & 0o7777),
            tr("修改"),
            false,
            Some(path.clone().into()),
            window,
            cx,
            move |text, window, cx| {
                this.update(cx, |this, cx| {
                    let mode = u32::from_str_radix(&text, 8).ok();
                    let Some(mode) = mode.filter(|_| (3..=4).contains(&text.len())) else {
                        let text = tr("权限须为 3～4 位八进制数").to_string();
                        return Self::fail(text, window, cx);
                    };
                    let site = this.pane(side).site.clone();
                    let ask = SftpAsk {
                        mode: Some(mode),
                        ..this.ask(&site, &path)
                    };
                    let failed = |err: String| tf!("修改权限失败：{err}", err);
                    this.run(side, m::SFTP_CHMOD, vec![ask], failed, window, cx);
                })
                .ok();
            },
        );
    }

    fn remove(
        &mut self,
        side: Side,
        names: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.pane(side);
        let title = match names.as_slice() {
            [] => return,
            [name] => tf!("删除 {name}？", name),
            many => tf!("删除 {n} 项？", n = many.len()),
        };
        let host = self.site_name(&pane.site, cx);
        let dirs = (names.iter()).any(|name| pane.entry(name).is_some_and(|entry| entry.dir));
        // 这台电脑的移到回收站（同仓库文件页），主机上的永久删除
        let local = pane.site == Self::local_site();
        let description = match (local, dirs) {
            (true, true) => tr("目录及其全部内容将移至回收站。").to_string(),
            (true, false) if names.len() == 1 => tr("此文件将移到回收站。").to_string(),
            (true, false) => tr("所选文件将移到回收站。").to_string(),
            (false, true) => tf!("将从 {host} 永久删除所选项及目录内容，无法撤销。", host),
            (false, false) => tf!("将从 {host} 永久删除，无法撤销。", host),
        };
        let (this, dir) = (cx.entity().downgrade(), pane.path.clone());
        fr_ui::ui::confirm_in(
            title,
            description,
            tr("删除"),
            true,
            window,
            cx,
            move |window, cx| {
                this.update(cx, |this, cx| {
                    if local {
                        return this.trash_local(side, &dir, &names, window, cx);
                    }
                    let site = this.pane(side).site.clone();
                    let asks = (names.iter())
                        .map(|name| this.ask(&site, &join(&dir, name)))
                        .collect();
                    let failed = |err: String| tf!("删除失败：{err}", err);
                    this.run(side, m::SFTP_REMOVE, asks, failed, window, cx);
                })
                .ok();
            },
        );
    }

    /// 这台电脑的 `dir` 里的 `names` 移到回收站，做完重新列一遍。放不进回收站的报错，不改成直接删。
    fn trash_local(
        &mut self,
        side: Side,
        dir: &str,
        names: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (dir, names) = (dir.to_string(), names.to_vec());
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = None;
            for name in &names {
                if let Err(err) = fr_channel::Channel::Local.fs_remove(&dir, name).await {
                    failed = Some(format!("{err:#}"));
                    break;
                }
            }
            this.update_in(cx, |this, window, cx| {
                if let Some(err) = failed {
                    Self::fail(tf!("删除失败：{err}", err), window, cx);
                }
                this.refresh(side, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// 复制路径；选了几个就是几行。
    fn copy_paths(&mut self, side: Side, names: &[String], cx: &mut Context<Self>) {
        let pane = self.pane(side);
        // 本机的路径写成系统自己的样子
        let native = pane.site == Self::local_site() && cfg!(windows);
        let paths: Vec<String> = (names.iter())
            .map(|name| match native {
                true => pane.full(name).replace('/', "\\"),
                false => pane.full(name),
            })
            .collect();
        cx.write_to_clipboard(ClipboardItem::new_string(paths.join("\n")));
    }

    /// 「在终端中打开」：目录就是它，文件是它所在的目录。
    fn open_terminal(&mut self, side: Side, name: &str, cx: &mut Context<Self>) {
        let pane = self.pane(side);
        let dir = match pane.entry(name).map(|entry| entry.dir) {
            Some(true) => pane.full(name),
            _ => pane.path.clone(),
        };
        cx.emit(FilesEvent::Terminal(dir));
    }

    fn go_dialog(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        fr_ui::ui::ask_name(
            tr("前往目录"),
            tr("目录路径"),
            self.pane(side).path.clone(),
            tr("前往"),
            false,
            None,
            window,
            cx,
            move |path, window, cx| {
                this.update(cx, |this, cx| this.load(side, path, window, cx))
                    .ok();
            },
        );
    }

    // ---- 画 ----

    /// 右键菜单里的一项：对 `target` 做 `act`。
    fn menu_item(
        view: &WeakEntity<Self>,
        label: &'static str,
        target: &Target,
        act: Act,
    ) -> PopupMenuItem {
        let (view, target) = (view.clone(), target.clone());
        PopupMenuItem::new(label).on_click(move |_, window, cx| {
            view.update(cx, |this, cx| act(this, &target, window, cx))
                .ok();
        })
    }

    /// 一行的右键菜单。
    fn row_menu(
        view: WeakEntity<Self>,
        side: Side,
        name: String,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        move |menu, _, cx| {
            let Some(this) = view.upgrade() else {
                return menu;
            };
            let this = this.read(cx);
            let pane = this.pane(side);
            let Some(entry) = pane.entry(&name) else {
                return menu;
            };
            let target = this.target(side, &name);
            let one = target.names.len() == 1;
            let remote = pane.site != Self::local_site();
            // 插件连的终端不能从指定的目录开始
            let shell =
                side == Side::Right && this.host_way(cx).is_some_and(|way| way.id.is_empty());
            let item = |label: &'static str, act: Act| Self::menu_item(&view, label, &target, act);
            let send = match side {
                Side::Left => tr("上传"),
                Side::Right => tr("下载"),
            };
            let mut menu = menu.item(
                item(send, |this, target, window, cx| {
                    this.transfer(target.side, target.names.clone(), window, cx)
                })
                .disabled(!this.pane(side.other()).writable()),
            );
            if remote && !entry.dir && pane.can(Can::Write) {
                menu = menu.item(
                    item(tr("编辑"), |this, target, window, cx| {
                        this.edit(target.side, &target.name, window, cx)
                    })
                    .disabled(!one),
                );
            }
            if pane.can(Can::Rename) {
                menu = menu.item(
                    item(tr("重命名…"), |this, target, window, cx| {
                        this.rename(target.side, &target.name, window, cx)
                    })
                    .disabled(!one),
                );
            }
            // Windows 上的文件没有权限位
            if entry.mode != 0 && pane.can(Can::Chmod) {
                menu = menu.item(
                    item(tr("权限…"), |this, target, window, cx| {
                        this.chmod(target.side, &target.name, window, cx)
                    })
                    .disabled(!one),
                );
            }
            menu = menu.item(item(tr("复制路径"), |this, target, _, cx| {
                this.copy_paths(target.side, &target.names, cx)
            }));
            if shell {
                menu = menu.item(
                    item(tr("在终端中打开"), |this, target, _, cx| {
                        this.open_terminal(target.side, &target.name, cx)
                    })
                    .disabled(!one),
                );
            }
            if !pane.can(Can::Remove) {
                return menu;
            }
            menu.separator()
                .item(item(tr("删除…"), |this, target, window, cx| {
                    this.remove(target.side, target.names.clone(), window, cx)
                }))
        }
    }

    /// 空白处的右键菜单。
    fn blank_menu(
        view: WeakEntity<Self>,
        side: Side,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        move |menu, _, cx| {
            let (folder, refresh) = (view.clone(), view.clone());
            let make = view.upgrade().is_some_and(|view| {
                let pane = &view.read(cx).panes[side.ix()];
                pane.can(Can::Mkdir)
            });
            menu.when(make, |menu| {
                menu.item(
                    PopupMenuItem::new(tr("新建文件夹…")).on_click(move |_, window, cx| {
                        folder
                            .update(cx, |this, cx| this.new_folder(side, window, cx))
                            .ok();
                    }),
                )
            })
            .item(
                PopupMenuItem::new(tr("刷新")).on_click(move |_, window, cx| {
                    refresh
                        .update(cx, |this, cx| this.refresh(side, window, cx))
                        .ok();
                }),
            )
        }
    }

    /// 顶上的图标按钮；`ready` 是现在点得动。
    fn tool(
        id: (&'static str, usize),
        icon: IconName,
        tip: &'static str,
        (on, ready): (bool, bool),
        cx: &Context<Self>,
        act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let button =
            ui::head_button(id, icon, on, cx).tooltip(move |window, cx| ui::tip(tip, window, cx));
        match ready {
            true => button.on_click(cx.listener(move |this, _, window, cx| act(this, window, cx))),
            false => button.opacity(0.4).cursor_default(),
        }
    }

    /// 一栏顶上：在哪、几个操作，下面一条是路径。
    fn render_head(&self, side: Side, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted, hover) = (theme.foreground, theme.muted_foreground, theme.list_hover);
        let pane = self.pane(side);
        let name = self.site_name(&pane.site, cx);
        let who = match side {
            Side::Right => ui::clipped(("files-who", side.ix()), name)
                .min_w_0()
                .text_size(ui::text_px(13.5))
                .font_weight(FontWeight::MEDIUM)
                .into_any_element(),
            // 左栏任选一处；旁边写和右栏之间怎么传
            Side::Left => {
                let view = cx.entity().downgrade();
                let query = self.query.clone();
                let chip = SourceChip {
                    content: ui::clipped("files-source-name", name)
                        .max_w(px(180.))
                        .font_weight(FontWeight::MEDIUM)
                        .into_any_element(),
                    open: false,
                };
                let way = self.way(&pane.site, &self.pane(Side::Right).site, cx);
                h_flex()
                    .flex_none()
                    .gap(px(6.))
                    .child(
                        Popover::new("files-source")
                            .anchor(Anchor::TopLeft)
                            .p_0()
                            .track_focus(&self.query.focus_handle(cx))
                            .on_open_change(move |open, window, cx| {
                                if !*open {
                                    query.update(cx, |state, cx| state.set_value("", window, cx));
                                }
                            })
                            .trigger(chip)
                            .content(move |_, _, cx| {
                                let popover = cx.entity();
                                source_list(&view, &popover, cx)
                            }),
                    )
                    .child(way_tag("files-way", &way, cx))
                    .into_any_element()
            }
        };
        // 路径：前面一截淡；点它填路径前往
        let shown = match pane.path.is_empty() {
            true => pane.asked.clone(),
            false => pane.path.clone(),
        };
        let (front, last) = split_path(&shown);
        let ix = side.ix();
        let up = Self::tool(
            ("files-up", ix),
            IconName::ArrowUp,
            tr("上一级"),
            (false, pane.parent.is_some()),
            cx,
            move |this, window, cx| this.up(side, window, cx),
        );
        let path = h_flex()
            .flex_none()
            .mx(px(12.))
            .mb(px(6.))
            .h(px(30.))
            .px(px(1.))
            .rounded(px(8.))
            .card_face(cx)
            .child(up.test_support())
            .child(
                h_flex()
                    .id(("files-path", ix))
                    .flex_1()
                    .min_w_0()
                    .h(px(28.))
                    .px(px(6.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .font_family(fr_ui::fonts::mono())
                    .text_size(ui::text_px(12.5))
                    .child(
                        ui::clipped(("files-path-front", ix), front.to_string())
                            .flex_shrink(4.)
                            .min_w_0()
                            .text_ellipsis_start()
                            .text_color(muted),
                    )
                    .child(
                        ui::clipped(("files-path-last", ix), last.to_string())
                            .min_w_0()
                            .text_color(fg),
                    )
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.go_dialog(side, window, cx)),
                    ),
            );
        let mut tools: Vec<Stateful<Div>> = Vec::new();
        // 有终端的主机才能跟着终端的目录走
        let follows = |way: HostWay| has_look(&way, Look::Term);
        if side == Side::Right && self.host_way(cx).is_some_and(follows) {
            tools.push(Self::tool(
                ("files-follow", ix),
                IconName::Link,
                tr("跟随终端目录"),
                (self.follow, true),
                cx,
                |this, _, cx| this.toggle_follow(cx),
            ));
        }
        if side == Side::Right && pane.can(Can::Mkdir) {
            tools.push(Self::tool(
                ("files-mkdir", ix),
                IconName::FolderPlus,
                tr("新建文件夹"),
                (false, pane.ready()),
                cx,
                move |this, window, cx| this.new_folder(side, window, cx),
            ));
        }
        tools.push(Self::tool(
            ("files-refresh", ix),
            IconName::RotateCw,
            tr("刷新"),
            (false, true),
            cx,
            move |this, window, cx| this.refresh(side, window, cx),
        ));
        // 选了几项才有：「上传 2 项」
        let picked = pane.picked.len();
        let send = (picked > 0).then(|| {
            let (icon, label) = match side {
                Side::Left => (IconName::Upload, tf!("上传 {n} 项", n = picked)),
                Side::Right => (IconName::Download, tf!("下载 {n} 项", n = picked)),
            };
            Button::new(("files-send", ix))
                .secondary()
                .small()
                .flex_none()
                .icon(ui::icon_small(icon))
                .label(label)
                .disabled(!self.pane(side.other()).writable())
                .on_click(cx.listener(move |this, _, window, cx| {
                    let names = this.pane(side).picked.iter().cloned().collect();
                    this.transfer(side, names, window, cx);
                }))
        });
        let tools = tools.into_iter().map(|tool| tool.test_support());
        v_flex()
            .flex_none()
            .child(
                h_flex()
                    .h(px(HEAD))
                    .flex_none()
                    .pl(px(18.))
                    .pr(px(10.))
                    .gap(px(4.))
                    .child(who)
                    .child(div().flex_1())
                    .children(send)
                    .children(tools),
            )
            .child(path)
            .into_any_element()
    }

    fn render_rows(
        &self,
        side: Side,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        // 键盘作用的那一栏，选中用侧栏选中行的颜色；另一栏用淡一半的
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let glyph = ui::tones(cx).icon_file;
        let active = match self.active == side {
            true => theme.sidebar_accent,
            false => theme.list_active.opacity(0.5),
        };
        let fit = fit(self.width.get());
        let pane = self.pane(side);
        let now = fr_ui::clock::now();
        let view = cx.entity().downgrade();
        let ids: [&'static str; 2] = match side {
            Side::Left => ["files-row-l", "files-name-l"],
            Side::Right => ["files-row-r", "files-name-r"],
        };
        range
            .filter_map(|ix| {
                let entry = pane.entries.get(ix)?;
                let picked = pane.picked.contains(&entry.name);
                let icon = match (entry.dir, entry.link) {
                    (true, true) => IconName::FolderSymlink,
                    (true, false) => IconName::Folder,
                    (false, true) => IconName::FileSymlink,
                    (false, false) => IconName::File,
                };
                let size = match entry.dir {
                    true => String::new(),
                    false => human_size(entry.size),
                };
                let (click, press) = (entry.name.clone(), entry.name.clone());
                let side_text = |width: f32, text: String| {
                    div()
                        .flex_none()
                        .w(px(width))
                        .text_right()
                        .text_size(ui::text_px(12.))
                        .text_color(muted)
                        .child(text)
                };
                Some(
                    h_flex()
                        .id((ids[0], ix))
                        .h(px(ROW))
                        .w_full()
                        .px(px(12.))
                        .gap(px(9.))
                        .rounded(px(8.))
                        .text_size(ui::text_px(13.5))
                        .cursor_pointer()
                        .when(picked, |row| row.bg(active))
                        .when(!picked, |row| row.hover(|s| s.bg(hover)))
                        .child(Icon::new(icon).size(px(15.)).flex_none().text_color(glyph))
                        .child(
                            ui::clipped((ids[1], ix), entry.name.clone())
                                .flex_1()
                                .min_w_0(),
                        )
                        .children(fit.size.then(|| side_text(70., size)))
                        .children(
                            fit.time
                                .then(|| side_text(96., when_text(entry.mtime, now))),
                        )
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            let (modifiers, count) = (event.modifiers(), event.click_count());
                            this.click_row(side, &click, modifiers, count, window, cx);
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, _, _, cx| {
                                // 右键点在没选中的行上：改成只选它，菜单是对它的
                                this.active = side;
                                if !this.pane(side).picked.contains(&press) {
                                    this.pick_only(side, &press);
                                    cx.notify();
                                }
                            }),
                        )
                        .context_menu(Self::row_menu(view.clone(), side, entry.name.clone()))
                        .into_any_element(),
                )
            })
            .collect()
    }

    fn render_pane(&self, side: Side, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let pane = self.pane(side);
        let head = self.render_head(side, cx);
        let note = |text: SharedString| {
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .px(px(20.))
                .text_size(ui::text_px(13.))
                .text_color(muted)
                .child(div().whitespace_normal().child(text))
        };
        let count = pane.entries.len();
        let loading = matches!(pane.load, Load::Loading);
        let body = match &pane.load {
            Load::Failed(err) => note(err.clone())
                .child(
                    Button::new(("files-retry", side.ix()))
                        .secondary()
                        .small()
                        .label(tr("重试"))
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.refresh(side, window, cx)),
                        ),
                )
                .into_any_element(),
            Load::Loading if count == 0 => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(fr_ui::marks::sticks(15.))
                .into_any_element(),
            Load::Ready if count == 0 => note(tr("此目录为空").into()).into_any_element(),
            _ => uniform_list(
                ("files-list", side.ix()),
                count,
                cx.processor(move |this, range: Range<usize>, _window, cx| {
                    this.render_rows(side, range, cx)
                }),
            )
            .track_scroll(&pane.scroll)
            .size_full()
            .into_any_element(),
        };
        let view = cx.entity().downgrade();
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            // 两栏之间一条细线
            .when(side == Side::Right, |pane| {
                pane.border_l_1().border_color(border)
            })
            .overflow_hidden()
            .child(head)
            .child(
                div()
                    .id(("files-area", side.ix()))
                    .flex_1()
                    .min_h_0()
                    .px(px(6.))
                    .pb(px(6.))
                    .when(loading && count > 0, |area| area.opacity(0.6))
                    .child(body)
                    // 点空白处：不选了
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.active = side;
                        this.focus.focus(window, cx);
                        let pane = &mut this.panes[side.ix()];
                        pane.picked.clear();
                        (pane.anchor, pane.cursor) = (None, None);
                        cx.notify();
                    }))
                    .context_menu(Self::blank_menu(view, side)),
            )
            .into_any_element()
    }

    /// 队列里一项右边写的：进度和速度、结果。
    fn job_status(job: &Job, cx: &App) -> (SharedString, Hsla) {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        match &job.state {
            JobState::Waiting => (tr("等待中").into(), muted),
            JobState::Running => {
                let step = &job.step;
                let moved = match step.total {
                    0 => human_size(step.done),
                    total => format!("{}%", step.done * 100 / total),
                };
                let text = match job.rate() {
                    Some(rate) => format!("{moved} · {}/s", human_size(rate)),
                    None => moved,
                };
                (text.into(), muted)
            }
            JobState::Done(files, bytes) => {
                let size = human_size(*bytes);
                let text = match *files > 1 {
                    true => tf!("已完成 · {n} 个文件 · {size}", n = files, size),
                    false => tf!("已完成 · {size}", size),
                };
                (text.into(), muted)
            }
            JobState::Failed(err) => (tf!("传输失败：{err}", err).into(), danger),
            JobState::Cancelled => (tr("已取消").into(), muted),
        }
    }

    pub(super) fn render_queue(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.jobs.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let (fg, muted, border, bar, track) = (
            theme.foreground,
            theme.muted_foreground,
            theme.border,
            theme.primary,
            theme.secondary,
        );
        let live = self.jobs.iter().filter(|job| job.live()).count();
        // 正在传的在最上面，接着是排着的，再是有了结果的
        let mut jobs: Vec<&Job> = self.jobs.iter().collect();
        jobs.sort_by_key(|job| match job.state {
            JobState::Running => 0,
            JobState::Waiting => 1,
            _ => 2,
        });
        let rows: Vec<AnyElement> = (jobs.into_iter())
            .map(|job| {
                let id = job.id;
                let ix = id as usize;
                let (status, color) = Self::job_status(job, cx);
                let ratio = match (&job.state, job.step.total) {
                    (JobState::Running, total) if total > 0 => {
                        Some((job.step.done as f32 / total as f32).clamp(0., 1.))
                    }
                    _ => None,
                };
                let act = match job.up {
                    true => tr("上传"),
                    false => tr("下载"),
                };
                let close_tip = match job.live() {
                    true => tr("取消"),
                    false => tr("移除"),
                };
                // 编辑的副本没传回去：可以再传（副本现在这一版，先看主机上那份）
                let retry = match (&job.state, job.after) {
                    (JobState::Failed(_), After::Saved(edit, _)) => Some(edit),
                    _ => None,
                };
                let progress = ratio.map(|ratio| {
                    div()
                        .flex_none()
                        .h(px(4.))
                        .w(px(150.))
                        .rounded_full()
                        .bg(track)
                        .child(
                            div()
                                .h_full()
                                .rounded_full()
                                .bg(bar)
                                .w(relative(ratio.max(0.01))),
                        )
                });
                h_flex()
                    .flex_none()
                    .h(px(30.))
                    .gap(px(12.))
                    .child(
                        ui::clipped(("files-job-name", ix), job.name.clone())
                            .flex_shrink(1.)
                            .max_w(px(240.))
                            .text_size(ui::text_px(13.))
                            .text_color(fg),
                    )
                    .child(
                        ui::clipped_with_tip(
                            ("files-job-route", ix),
                            format!("{act} · {}", job.route),
                            job.route.clone(),
                        )
                        .flex_1()
                        .min_w_0(),
                    )
                    .child(way_tag(("files-job-way", ix), &job.way, cx))
                    .children(progress)
                    .child(
                        ui::clipped_with_tip(("files-job-status", ix), status.clone(), status)
                            .flex_shrink(1.)
                            .max_w(px(420.))
                            .text_color(color),
                    )
                    .children(retry.map(|edit| {
                        Button::new(("files-job-retry", ix))
                            .ghost()
                            .xsmall()
                            .flex_none()
                            .label(tr("重试"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.jobs.retain(|job| job.id != id);
                                this.resave(edit, true, window, cx);
                                cx.notify();
                            }))
                    }))
                    .child(
                        Button::new(("files-job-close", ix))
                            .ghost()
                            .xsmall()
                            .flex_none()
                            .icon(ui::icon_small(IconName::X))
                            .tooltip(close_tip)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.close_job(id, window, cx)
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        let state = match live {
            0 => tr("全部完成").to_string(),
            n => tf!("{n} 项正在传输", n),
        };
        let done = self.jobs.len() > live;
        let head = h_flex()
            .flex_none()
            .h(px(36.))
            .gap(px(10.))
            .text_size(ui::text_px(13.))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg)
                    .child(tr("传输")),
            )
            .child(div().flex_1().text_size(ui::text_px(12.5)).child(state))
            .when(done, |head| {
                head.child(
                    Button::new("files-queue-clear")
                        .ghost()
                        .small()
                        .label(tr("清除已完成"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.jobs.retain(Job::live);
                            cx.notify();
                        })),
                )
            });
        Some(
            v_flex()
                .flex_none()
                .w_full()
                .border_t_1()
                .border_color(border)
                .pl(px(18.))
                .pr(px(10.))
                .pb(px(8.))
                .text_size(ui::text_px(12.))
                .text_color(muted)
                .child(head)
                .child(
                    v_flex()
                        .id("files-queue")
                        .max_h(px(150.))
                        .overflow_y_scroll()
                        .children(rows),
                )
                .into_any_element(),
        )
    }
}

/// 「直传」「经 X」的小标记。
fn way_tag(id: impl Into<ElementId>, way: &Way, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let icon = match way.direct {
        true => IconName::Zap,
        false => IconName::Route,
    };
    h_flex()
        .id(id)
        .flex_none()
        .h(px(18.))
        .px(px(6.))
        .gap(px(4.))
        .rounded(px(5.))
        .bg(theme.list_hover)
        .text_size(ui::text_px(12.))
        .text_color(theme.muted_foreground)
        .whitespace_nowrap()
        .child(Icon::new(icon).size(px(11.)).flex_none())
        .child(way.label.clone())
}

/// 左栏换一处的弹层：本机和名单里的各台电脑，下面是 SSH 主机（多时可搜）；每行右边写和右栏之间
/// 怎么传。
fn source_list(
    view: &WeakEntity<FilesView>,
    popover: &Entity<PopoverState>,
    cx: &mut App,
) -> AnyElement {
    let Some(entity) = view.upgrade() else {
        return div().into_any_element();
    };
    let this = entity.read(cx);
    let sources = this.sources(cx);
    let (current, right) = (
        this.pane(Side::Left).site.clone(),
        this.pane(Side::Right).site.clone(),
    );
    let search = sources.len() > fr_front::pick::SEARCH_FROM;
    let query = match search {
        true => this.query.read(cx).value().trim().to_lowercase(),
        false => String::new(),
    };
    let app = this.app.read(cx);
    let tint = ui::pick_tint(cx);
    let (muted, dim) = (cx.theme().muted_foreground, ui::tones(cx).dim);
    let mut list = v_flex()
        .id("files-sources")
        .p(px(6.))
        .max_h(px(360.))
        .overflow_y_scroll();
    let mut hosts_head = false;
    let mut shown = 0;
    for (at, site) in sources.into_iter().enumerate() {
        let name = this.site_name(&site, cx);
        let address = (site.host.as_deref())
            .and_then(|id| app.ssh_host(&site.via, id))
            .map(|host| match host.connect {
                Some(_) => host.shown_target().to_string(),
                None => app.ssh_destination(&site.via, &host),
            })
            .unwrap_or_default();
        let hit = query.is_empty()
            || name.to_lowercase().contains(&query)
            || address.to_lowercase().contains(&query);
        if !hit {
            continue;
        }
        if site.host.is_some() && !hosts_head {
            hosts_head = true;
            list = list.child(
                div()
                    .px(px(10.))
                    .pt(px(8.))
                    .pb(px(4.))
                    .when(shown > 0, |el| el.mt(px(4.)))
                    .text_size(ui::text_px(12.))
                    .text_color(dim)
                    .child(trc("标签", "远程")),
            );
        }
        shown += 1;
        let on = site == current;
        let way = this.way(&site, &right, cx);
        let (view, popover) = (view.clone(), popover.downgrade());
        list = list.child(
            h_flex()
                .id(("files-source-row", at))
                .w_full()
                .h(px(32.))
                .px(px(10.))
                .gap(px(8.))
                .rounded(px(7.))
                .cursor_pointer()
                .text_size(ui::text_px(13.))
                .when(on, |el| el.bg(tint.picked))
                .hover(move |s| match on {
                    true => s.bg(tint.picked_hover),
                    false => s.bg(tint.hover),
                })
                .child(div().flex_none().child(this.glyph(&site, cx)))
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(
                    div()
                        .flex_none()
                        .text_size(ui::text_px(12.))
                        .text_color(muted)
                        .child(way.label),
                )
                .child(div().flex_none().w(px(14.)).when(on, |el| {
                    el.child(
                        Icon::new(IconName::Check)
                            .size(px(14.))
                            .text_color(tint.mark),
                    )
                }))
                .on_click(move |_, window, cx| {
                    popover
                        .update(cx, |popover, cx| popover.dismiss(window, cx))
                        .ok();
                    let site = site.clone();
                    view.update(cx, |this, cx| this.set_source(site, window, cx))
                        .ok();
                }),
        );
    }
    if shown == 0 {
        list = list.child(
            div()
                .px(px(10.))
                .py(px(7.))
                .text_size(ui::text_px(13.))
                .text_color(dim)
                .child(tr("没有匹配的主机")),
        );
    }
    v_flex()
        .w(px(320.))
        .when(search, |el| {
            el.child(
                div()
                    .px(px(6.))
                    .pt(px(6.))
                    .child(ui::filter_field(&this.query, cx)),
            )
        })
        .child(list)
        .into_any_element()
}

/// 左栏「在哪」的按钮：点开选一处。
#[derive(IntoElement)]
struct SourceChip {
    content: AnyElement,
    open: bool,
}

impl Selectable for SourceChip {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for SourceChip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (hover, muted) = (theme.list_hover, theme.muted_foreground);
        let (active, act) = (theme.list_active, theme.link);
        h_flex()
            .id("files-source-chip")
            .flex_none()
            .ml(px(-8.))
            .h(px(28.))
            .px(px(8.))
            .gap(px(6.))
            .rounded(px(7.))
            .cursor_pointer()
            .text_size(ui::text_px(13.))
            .map(|el| match self.open {
                true => el.bg(active).text_color(act),
                false => el.hover(move |s| s.bg(hover)),
            })
            .child(self.content)
            .child(
                Icon::new(IconName::ChevronDown)
                    .size(px(12.))
                    .text_color(if self.open { act } else { muted }),
            )
    }
}

/// 文件的修改时间和大小（看副本改没改过）。
fn stamp(path: &std::path::Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

impl Render for FilesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let queue = self.render_queue(cx);
        // 量一下有多宽；排法要变就再画一遍
        let (width, view) = (self.width.clone(), cx.entity_id());
        let measure = canvas(
            move |bounds, _, cx| {
                let now = f32::from(bounds.size.width);
                if fit(width.replace(now)) != fit(now) {
                    cx.defer(move |cx| cx.notify(view));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        v_flex()
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .child(measure)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_pane(Side::Left, cx))
                    .child(self.render_pane(Side::Right, cx)),
            )
            .children(queue)
    }
}

/// 同名确认框的正文：在哪、哪几个（多了只列前几个）。同名的目录是合并。
fn clash_text(place: &str, clashes: &[String]) -> String {
    const SHOWN: usize = 8;
    let mut list = (clashes.iter().take(SHOWN))
        .map(|name| format!("  {name}"))
        .collect::<Vec<_>>()
        .join("\n");
    if clashes.len() > SHOWN {
        list.push_str("\n  ");
        list.push_str(&tf!("等 {count} 个文件", count = clashes.len()));
    }
    tf!(
        "{place} 中以下 {count} 个同名项将被替换（同名目录合并）：\n\n{list}",
        place,
        count = clashes.len(),
        list
    )
}

#[cfg(test)]
mod tests {
    use super::{Fit, child_name, fit, split_path, title_dir, valid_name, when_text};

    #[test]
    fn 窄了先收起时间再收起大小() {
        let all = Fit {
            time: true,
            size: true,
        };
        assert_eq!(fit(f32::INFINITY), all);
        assert_eq!(fit(900.), all);
        assert!(!fit(700.).time && fit(700.).size);
        assert!(!fit(480.).time && !fit(480.).size);
    }

    #[test]
    fn 标题里认当前目录() {
        assert_eq!(title_dir("dev@web-01: ~/app"), Some("~/app"));
        assert_eq!(title_dir("dev@web-01:/var/www"), Some("/var/www"));
        assert_eq!(title_dir("root@db: ~"), Some("~"));
        // 别的程序设的标题、没有目录的不认
        assert_eq!(title_dir("vim: notes.txt"), None);
        assert_eq!(title_dir("dev@web-01"), None);
        assert_eq!(title_dir("✳ Claude Code"), None);
        assert_eq!(title_dir("make test: running"), None);
    }

    #[test]
    fn 路径拆成前面一截和最后一段() {
        assert_eq!(split_path("/var/www/releases"), ("/var/www/", "releases"));
        assert_eq!(split_path("/"), ("", "/"));
        assert_eq!(split_path("/srv"), ("/", "srv"));
        assert_eq!(split_path("C:/Users/dev"), ("C:/Users/", "dev"));
        assert_eq!(split_path("C:/"), ("", "C:/"));
        assert_eq!(split_path(""), ("", ""));
    }

    #[test]
    fn 上一级里认出刚才的目录() {
        assert_eq!(child_name("/srv", "/srv/app"), Some("app"));
        assert_eq!(child_name("/", "/srv"), Some("srv"));
        assert_eq!(child_name("C:/", "C:/Users"), Some("Users"));
        // 隔了一层的、只是前缀相同的、同一个目录都不算
        assert_eq!(child_name("/srv", "/srv/app/bin"), None);
        assert_eq!(child_name("/srv", "/srv2"), None);
        assert_eq!(child_name("/srv", "/srv"), None);
        assert_eq!(child_name("/srv/app", "/srv"), None);
    }

    #[test]
    fn 名字不能带斜杠() {
        assert!(valid_name("a.txt"));
        assert!(!valid_name(""));
        assert!(!valid_name("a/b"));
        assert!(!valid_name(r"a\b"));
        assert!(!valid_name(".."));
    }

    #[test]
    fn 修改时间按远近写() {
        let _mine = fr_core::zone::scoped("Asia/Tokyo");
        let at = |day: u32, hour: u32| {
            let wall = fr_core::schedule::Wall::new(2026, 12, day, hour, 5);
            fr_ui::clock::at(fr_core::zone::mine().secs_of(&wall)).unwrap()
        };
        let now = at(5, 12);
        assert_eq!(when_text(at(5, 9).timestamp() as u64, now), "今天 09:05");
        assert_eq!(when_text(at(4, 23).timestamp() as u64, now), "昨天 23:05");
        assert_eq!(when_text(at(1, 8).timestamp() as u64, now), "12-01 08:05");
        let old = fr_core::schedule::Wall::new(2025, 3, 4, 8, 0);
        let old = fr_core::zone::mine().secs_of(&old);
        assert_eq!(when_text(old as u64, now), "2025-03-04");
        assert_eq!(when_text(0, now), "");
    }
}
