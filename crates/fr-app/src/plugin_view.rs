//! 开着的一个插件页面、会话详情里的一个面板（`plugin.view.open`）：收一块画一块，按钮、表单交给插件做。画什么由
//! 公用层算好（[`fr_front::view::Open`]），内容的样子在 [`blocks`]；页面外面那一圈（页头、左栏、打不开时）在
//! `plugin_page.rs`，面板的在会话详情里。
//!
//! 关掉就是丢掉这个实体（请求跟着取消）。断线的重连上再开，接着看原来那一项。

mod blocks;
pub mod parts;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fr_channel::Channel;
use fr_core::i18n::tr;
use fr_core::plugins::{Outcome, Target, method};
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::view::{ActionAsk, OpenAsk};
use fr_front::view::{Drawn, Open, ViewBlock, ViewButton, ViewGoes, ViewShape, ViewTab};
use fr_term::terminal::{Launch, TerminalView};
use fr_ui::app_state::AppState;
use fr_ui::machines::LOCAL;
use fr_ui::plugin_form::{Changed, Layout, PluginForm};
use fr_ui::plugin_work::{self, Job};
use fr_ui::ui;
use fr_webview::HostWeb;
use futures::{FutureExt as _, StreamExt as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::json;

/// 最大读多大的图
const IMAGE_LIMIT: u64 = 32 << 20;
/// 换一项、插件重新启动时，内容过这么久才变淡
const FADE: Duration = Duration::from_millis(250);
/// 打开了这么久还没内容才写「正在启动」
const SLOW: Duration = Duration::from_millis(300);
/// 「已复制」留这么久
const COPIED: Duration = Duration::from_millis(1500);

/// 开的是什么。
#[derive(Clone, PartialEq, Eq)]
pub enum At {
    /// 标题栏上的页面
    Page,
    /// 会话详情里的面板：对着哪个会话
    Panel(String),
}

/// 画的变了。
pub struct Moved;

/// 一张表单：他改过的几格留着，内容更新了也不冲掉；交成了清空。
/// 写了一半的表单（左栏哪一项、哪一块）→ 各格的字，不含密码。
pub type Drafts = HashMap<(String, String), BTreeMap<String, String>>;

struct FormUi {
    form: Entity<PluginForm>,
    /// 提交时的动作
    id: String,
    /// 提交按钮上的字
    name: String,
    /// 没交成的原因：写在按钮旁边
    bad: String,
    _changed: Subscription,
}

enum Picture {
    /// 图、读到时文件的大小和修改时间
    Done(Arc<Image>, (u64, u64)),
    Failed(String),
}

pub struct PluginView {
    app: Entity<AppState>,
    /// 哪台主机
    key: String,
    tab: ViewTab,
    at: At,
    open: Open,
    drawn: Option<Drawn>,
    /// 收到过这一次打开的内容、插件也在运行：按钮能点
    ready: bool,
    error: Option<String>,
    /// 断了，等主机重新连上
    lost: bool,
    /// 左栏选着的：重开时接着它
    item: String,
    /// 正在换到哪一项
    moving: Option<String>,
    /// 正在执行的：按钮的编号，表格里的加上行的编号
    busy: BTreeSet<(String, String)>,
    forms: HashMap<String, FormUi>,
    /// 他自己收起、展开过的组
    folds: HashMap<String, bool>,
    /// 写了一半、不在眼前的表单（左栏哪一项、哪一块）：回来时放回去
    drafts: Drafts,
    pictures: HashMap<String, Picture>,
    /// 正在读的图；读着时内容又更新了的读完再读一遍
    reading: HashMap<String, (Task<()>, bool)>,
    /// 点开看大图
    zoom: Option<Arc<Image>>,
    /// 各张表格的列宽：字号 → 宽
    widths: HashMap<String, (Pixels, Vec<Pixels>)>,
    /// 刚复制的那段代码
    copied: Option<String>,
    copying: Task<()>,
    term: Option<(String, Entity<TerminalView>)>,
    web: Option<Entity<HostWeb>>,
    scroll: ScrollHandle,
    /// 从什么时候起该变淡
    faded: Option<(Instant, Task<()>)>,
    /// 打开了有一会儿还没来内容：该写「正在启动」了
    slow: bool,
    _slow: Task<()>,
    _open: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Moved> for PluginView {}

impl PluginView {
    /// 打开主机 `key` 上的 `tab`；`item` 是先选着左栏的哪一项。
    pub fn new(
        app: &Entity<AppState>,
        key: &str,
        tab: ViewTab,
        at: At,
        item: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let watch = cx.observe_in(app, window, |this, app, window, cx| {
            if this.lost && app.read(cx).live_conn(&this.key).is_some() {
                this.start(window, cx);
            }
        });
        let mut this = Self {
            app: app.clone(),
            key: key.to_string(),
            tab,
            at,
            open: Open::default(),
            drawn: None,
            ready: false,
            error: None,
            lost: false,
            item,
            moving: None,
            busy: BTreeSet::new(),
            forms: HashMap::new(),
            folds: HashMap::new(),
            drafts: Drafts::new(),
            pictures: HashMap::new(),
            reading: HashMap::new(),
            zoom: None,
            widths: HashMap::new(),
            copied: None,
            copying: Task::ready(()),
            term: None,
            web: None,
            scroll: ScrollHandle::new(),
            faded: None,
            slow: false,
            _slow: Task::ready(()),
            _open: Task::ready(()),
            _subscriptions: vec![watch],
        };
        this.start(window, cx);
        this
    }

    pub fn drawn(&self) -> Option<&Drawn> {
        self.drawn.as_ref()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn ready(&self) -> bool {
        self.ready
    }

    /// 等第一份内容有一会儿了：快的时候不写「正在启动」，免得闪一下。
    pub fn slow(&self) -> bool {
        self.slow
    }

    /// 正在换一项，或者插件没在运行：内容变淡、点不了。
    pub fn stale(&self) -> bool {
        !self.ready || self.moving.is_some()
    }

    /// 左栏选着哪一项：点了就选上，不等内容来。
    pub fn chosen(&self) -> &str {
        match (&self.moving, &self.drawn) {
            (Some(moving), _) => moving,
            (None, Some(drawn)) => &drawn.item,
            (None, None) => &self.item,
        }
    }

    fn panel(&self) -> bool {
        self.at != At::Page
    }

    /// 打开（没打开成的再试一次、重连上再开）。
    pub fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ready = false;
        self.error = None;
        self.moving = None;
        cx.notify();
        cx.emit(Moved);
        let Some(conn) = self.app.read(cx).live_conn(&self.key) else {
            self.lost = true;
            return;
        };
        self.lost = false;
        self.open = Open::default();
        self.slow = false;
        self._slow = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SLOW).await;
            this.update(cx, |this, cx| {
                this.slow = true;
                cx.emit(Moved);
                cx.notify();
            })
            .ok();
        });
        let mut ask = OpenAsk {
            item: self.item.clone(),
            ..OpenAsk::default()
        };
        match &self.at {
            At::Page => ask.page = self.tab.key.clone(),
            At::Panel(session) => {
                ask.panel = self.tab.key.clone();
                ask.target = Some(Target {
                    kind: "session".to_string(),
                    session: session.clone(),
                    ..Target::default()
                });
            }
        }
        let mut stream = conn.plugin_view(&ask);
        self._open = cx.spawn_in(window, async move |this, cx| {
            while let Some(got) = stream.next().await {
                let left = this.update_in(cx, |this, window, cx| match got {
                    Ok(chunk) => {
                        let drawn = this.open.take(chunk);
                        this.show(drawn, window, cx);
                    }
                    Err(err) => {
                        this.ready = false;
                        this.moving = None;
                        // 连接断了的等重新连上；插件说的原因写出来
                        match ApiError::code_of(&err) {
                            None => this.lost = true,
                            Some(_) => this.error = Some(format!("{err:#}")),
                        }
                        cx.emit(Moved);
                        cx.notify();
                    }
                });
                if left.is_err() {
                    return;
                }
            }
        });
    }

    fn show(&mut self, drawn: Drawn, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.drawn.as_ref().map(|old| old.item.clone());
        if before.is_some_and(|before| before != drawn.item) {
            // 换了一项：表单、开合从头来，滚回顶上
            self.put_aside(cx);
            self.forms.clear();
            self.folds.clear();
            self.scroll.set_offset(Point::default());
        }
        if !drawn.item.is_empty() {
            self.item = drawn.item.clone();
        }
        self.ready = drawn.attempt == 0;
        self.widths.clear();
        let mut seen = Seen {
            item: drawn.item.clone(),
            ..Seen::default()
        };
        self.keep(&drawn.blocks, &mut seen, window, cx);
        self.forms.retain(|key, _| seen.forms.contains(key));
        self.pictures.retain(|path, _| seen.pictures.contains(path));
        self.reading.retain(|path, _| seen.pictures.contains(path));
        self.keep_terminal(&drawn.terminal, window, cx);
        self.keep_web(&drawn, window, cx);
        self.drawn = Some(drawn);
        cx.emit(Moved);
        cx.notify();
    }

    /// 眼前这几张表单写了一半的收起来。
    fn put_aside(&mut self, cx: &App) {
        let item = (self.drawn.as_ref()).map_or("", |drawn| drawn.item.as_str());
        for (key, ui) in &self.forms {
            let typed = ui.form.read(cx).drafts(cx);
            if !typed.is_empty() {
                (self.drafts).insert((item.to_string(), key.clone()), typed);
            }
        }
    }

    /// 写了一半的表单：页面丢掉前拿走，再开时用 [`Self::with_drafts`] 给回来。
    pub fn take_drafts(&mut self, cx: &App) -> Drafts {
        self.put_aside(cx);
        std::mem::take(&mut self.drafts)
    }

    pub fn with_drafts(mut self, drafts: Drafts) -> Self {
        self.drafts = drafts;
        self
    }

    /// 表单留着他写的字，图去读。
    fn keep(
        &mut self,
        blocks: &[ViewBlock],
        seen: &mut Seen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for block in blocks {
            match &block.what {
                ViewShape::Form {
                    id, cells, submit, ..
                } => {
                    seen.forms.insert(block.key.clone());
                    if let Some(ui) = self.forms.get_mut(&block.key) {
                        ui.id = id.clone();
                        ui.name = submit.clone();
                        let form = ui.form.clone();
                        form.update(cx, |form, cx| form.refill(cells.clone(), window, cx));
                        continue;
                    }
                    let (app, key, cells) = (self.app.clone(), self.key.clone(), cells.clone());
                    let layout = match self.panel() {
                        true => Layout::Stack,
                        false => Layout::Beside,
                    };
                    let kept = (self.drafts).remove(&(seen.item.clone(), block.key.clone()));
                    let form = cx.new(|cx| {
                        let mut form = PluginForm::of_cells(cells, layout, window, cx);
                        if let Some(kept) = kept {
                            form.keep(&kept, window, cx);
                        }
                        form.on_host(&app, &key, None, true, cx)
                    });
                    let at = block.key.clone();
                    let changed = cx.subscribe(&form, move |this, _, _: &Changed, cx| {
                        if let Some(ui) = this.forms.get_mut(&at) {
                            ui.bad.clear();
                            cx.notify();
                        }
                    });
                    let ui = FormUi {
                        form,
                        id: id.clone(),
                        name: submit.clone(),
                        bad: String::new(),
                        _changed: changed,
                    };
                    self.forms.insert(block.key.clone(), ui);
                }
                ViewShape::Image { path, .. } => {
                    seen.pictures.insert(path.clone());
                    // 每来一份内容都读：没读到的重读，读到了的看文件变没变
                    match self.reading.get_mut(path) {
                        Some((_, again)) => *again = true,
                        None => {
                            let reading = self.read(path.clone(), cx);
                            self.reading.insert(path.clone(), (reading, false));
                        }
                    }
                }
                ViewShape::Group { blocks, .. } => self.keep(blocks, seen, window, cx),
                _ => {}
            }
        }
    }

    fn read(&self, path: String, cx: &mut Context<Self>) -> Task<()> {
        let channel = match self.key == LOCAL {
            true => Some(Channel::Local),
            false => self.app.read(cx).live_conn(&self.key).map(Channel::Remote),
        };
        cx.spawn(async move |this, cx| {
            let read = async {
                let channel = channel.ok_or_else(|| tr("主机未连接").to_string())?;
                let dir = fr_core::term_link::parent_dir(&path);
                let name = path.rsplit(['/', '\\']).next().unwrap_or(&path);
                let (stat, bytes) = (channel.fs_open(&dir, name, IMAGE_LIMIT).await)
                    .map_err(|err| format!("{err:#}"))?;
                if !stat.exists {
                    return Err(tr("文件不存在。").to_string());
                }
                let format = fr_ui::images::image_format(mime(&path), &bytes);
                let format = format.ok_or_else(|| tr("图片无法显示").to_string())?;
                let image = Arc::new(Image::from_bytes(format, bytes));
                Ok((image, (stat.size, stat.mtime)))
            };
            let got = read.await;
            this.update(cx, |this, cx| {
                if let Some((_, true)) = this.reading.remove(&path) {
                    let reading = this.read(path.clone(), cx);
                    this.reading.insert(path.clone(), (reading, false));
                }
                let got = match (got, this.pictures.get(&path)) {
                    // 没变的不换（换了要重新解码，动图从头放）；再看时没读到的留着原来的
                    (Ok((_, now)), Some(Picture::Done(_, mark))) if *mark == now => return,
                    (Err(_), Some(Picture::Done(..))) => return,
                    (Ok((image, mark)), _) => Picture::Done(image, mark),
                    (Err(err), _) => Picture::Failed(err),
                };
                this.pictures.insert(path, got);
                cx.notify();
            })
            .ok();
        })
    }

    fn keep_terminal(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.term.as_ref().is_some_and(|(now, _)| now == id) {
            return;
        }
        self.term = None;
        if id.is_empty() {
            return;
        }
        let (app, key) = (self.app.downgrade(), self.key.clone());
        let term = id.to_string();
        let view = cx.new(|cx| {
            let launch = move |cx: &mut App| {
                let conn = app
                    .read_with(cx, |app, _| app.live_conn(&key))
                    .ok()
                    .flatten()
                    .ok_or_else(|| tr("主机未连接").to_string())?;
                Ok(Launch {
                    connect: async move { Ok(conn) }.boxed_local(),
                    key: String::new(),
                    cwd: String::new(),
                    shell: Vec::new(),
                    fallback: None,
                    first: None,
                    worktree: None,
                    made: None,
                    archive: None,
                    ssh: None,
                })
            };
            let mut view = TerminalView::new(launch, window, cx);
            view.attach_to(term.clone());
            view.embed();
            view
        });
        // 命令结束了：角上写一句
        cx.observe(&view, |_, _, cx| cx.notify()).detach();
        // 页面里只有它：打开就能打字
        if self.at == At::Page {
            let focus = view.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
        self.term = Some((id.to_string(), view));
    }

    fn keep_web(&mut self, drawn: &Drawn, window: &mut Window, cx: &mut Context<Self>) {
        let Some(web) = &drawn.web else {
            self.web = None;
            return;
        };
        // 插件正在重新启动：留着原来的画面，换了端口再打开
        let same = |now: &Entity<HostWeb>| now.read(cx).same(web.port, &web.path);
        if web.port == 0 || self.web.as_ref().is_some_and(same) {
            return;
        }
        let space = format!("plugin-{}-{}", self.key, self.tab.plugin);
        let at = (web.port, web.path.as_str());
        self.web = Some(
            cx.new(|cx| HostWeb::new(&self.app, &self.key, at, &space, |view| view, window, cx)),
        );
    }

    pub fn has_web(&self) -> bool {
        self.web.is_some()
    }

    pub fn reload_web(&mut self, cx: &mut Context<Self>) {
        if let Some(web) = &self.web {
            web.update(cx, |web, cx| web.reload(cx));
        }
    }

    /// 在系统的浏览器里打开网页。
    pub fn open_outside(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(web) = &self.web {
            web.update(cx, |web, cx| web.open_outside(window, cx));
        }
    }

    /// 选左栏的一项。
    pub fn select(&mut self, item: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.drawn.as_ref().map(|drawn| drawn.view.clone()) else {
            self.item = item.to_string();
            return;
        };
        if self.chosen() == item {
            return;
        }
        self.item = item.to_string();
        let Some(conn) = self.app.read(cx).live_conn(&self.key) else {
            return;
        };
        self.moving = Some(item.to_string());
        let (ask, item) = (conn.plugin_view_select(&view, item), item.to_string());
        cx.spawn_in(window, async move |this, cx| {
            let done = ask.await;
            this.update_in(cx, |this, window, cx| {
                if this.moving.as_ref() == Some(&item) {
                    this.moving = None;
                }
                cx.emit(Moved);
                cx.notify();
                // 又选了别的：上一次的作废；断线的重连上再开
                match done {
                    Err(err)
                        if ApiError::code_of(&err)
                            .is_some_and(|code| code != ErrorCode::Cancelled) =>
                    {
                        let note = fr_ui::failure::from_text(&format!("{err:#}"));
                        window.push_notification(note, cx);
                    }
                    _ => {}
                }
            })
            .ok();
        })
        .detach();
        cx.emit(Moved);
        cx.notify();
    }

    fn is_busy(&self, action: &str, item: &str) -> bool {
        (self.busy).contains(&(action.to_string(), item.to_string()))
    }

    /// 点了按钮：先问的先问，执行中不能再点，做完照插件回的办。`item` 是表格里那一行的编号。
    pub fn press(
        &mut self,
        button: &ViewButton,
        item: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ask) = button.confirm.clone() else {
            return self.act(button.clone(), item.to_string(), window, cx);
        };
        let this = cx.entity().downgrade();
        let (danger, button, item) = (button.style == "danger", button.clone(), item.to_string());
        ui::confirm_in(ask.title, ask.text, ask.button, danger, window, cx, {
            move |window, cx| {
                let (button, item) = (button.clone(), item.clone());
                (this.update(cx, |this, cx| this.act(button, item, window, cx))).ok();
            }
        });
    }

    fn act(
        &mut self,
        button: ViewButton,
        item: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ask = ActionAsk {
            action: button.id,
            item,
            ..ActionAsk::default()
        };
        let (app, key, name) = (self.app.clone(), self.key.clone(), button.text.clone());
        self.work(ask, button.text, window, cx, move |done, window, cx| {
            fr_ui::plugin_commands::finish(&app, &key, &name, done, window, cx)
        });
    }

    /// 交一张表单（那一块的 `at`）：各格的原因写在那一格下面，别的写在按钮旁边。
    pub fn submit(&mut self, at: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ui) = self.forms.get_mut(at) else {
            return;
        };
        if !self.ready || (self.busy).contains(&(ui.id.clone(), String::new())) {
            return;
        }
        let form = ui.form.clone();
        form.update(cx, |form, cx| form.set_errors(BTreeMap::new(), cx));
        let typed = form.read(cx).typed(cx);
        let values = match self.open.submit(&ui.id, &typed) {
            Ok(values) => values,
            Err(err) => {
                ui.bad = err;
                return cx.notify();
            }
        };
        ui.bad.clear();
        let name = ui.name.clone();
        let ask = ActionAsk {
            action: ui.id.clone(),
            values,
            ..ActionAsk::default()
        };
        let (app, key, at) = (self.app.clone(), self.key.clone(), at.to_string());
        let this = cx.entity().downgrade();
        self.work(ask, name.clone(), window, cx, move |done, window, cx| {
            let bad = match &done {
                // 取消了：写着的都留着
                Ok(None) => return,
                Err(err) => Some(err.clone()),
                Ok(Some(done)) if done.errors.is_empty() => {
                    form.update(cx, |form, cx| form.sent(&typed, window, cx));
                    None
                }
                Ok(Some(done)) => {
                    let errors = done.errors.clone();
                    let form = form.read(cx);
                    let stray = errors.iter().find(|(id, _)| !form.has(id));
                    let stray = stray.map(|(_, why)| why.clone());
                    (this
                        .upgrade()
                        .and_then(|this| Some(this.read(cx).forms.get(&at)?.form.clone())))
                    .inspect(|form| form.update(cx, |form, cx| form.set_errors(errors, cx)));
                    stray
                }
            };
            this.update(cx, |this, cx| {
                if let Some(ui) = this.forms.get_mut(&at) {
                    ui.bad = bad.unwrap_or_default();
                    cx.notify();
                }
            })
            .ok();
            if let Ok(Some(done)) = done {
                plugin_work::settle(&app, &key, &name, &done, window, cx);
            }
        });
    }

    /// 交给插件做；`name` 是做什么（卡片、提示的标题）。
    fn work(
        &mut self,
        mut ask: ActionAsk,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(Result<Option<Outcome>, String>, &mut Window, &mut App) + 'static,
    ) {
        let slot = (ask.action.clone(), ask.item.clone());
        if !self.ready || !self.busy.insert(slot.clone()) {
            return;
        }
        cx.notify();
        ask.view = (self.drawn.as_ref()).map_or(String::new(), |now| now.view.clone());
        let job = Job {
            name,
            plugin: self.tab.plugin.clone(),
        };
        let this = cx.entity().downgrade();
        let (app, key) = (self.app.clone(), self.key.clone());
        let ask = (method::VIEW_ACTION, json!(ask));
        plugin_work::run(&app, &key, job, ask, window, cx, move |got, window, cx| {
            this.update(cx, |this, cx| {
                this.busy.remove(&slot);
                cx.notify();
            })
            .ok();
            done(got, window, cx);
        });
    }

    /// 列表里能点的一项：打开网址、跳到会话、打开文件。
    fn go(&self, goes: &ViewGoes, window: &mut Window, cx: &mut App) {
        let open = match goes {
            ViewGoes::Url { url } => {
                return plugin_work::open_url(&self.app, &self.key, url, window, cx);
            }
            ViewGoes::Session { session } => fr_core::plugins::Open {
                session: session.clone(),
                ..Default::default()
            },
            ViewGoes::File { path } => fr_core::plugins::Open {
                file: path.clone(),
                ..Default::default()
            },
        };
        plugin_work::go(&self.key, open, window, cx);
    }

    fn copy(&mut self, at: String, text: SharedString, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
        self.copied = Some(at);
        self.copying = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED).await;
            this.update(cx, |this, cx| {
                this.copied = None;
                cx.notify();
            })
            .ok();
        });
        cx.notify();
    }
}

impl PluginView {
    /// 刚变淡的不马上淡：换得快的不闪。
    fn dim(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.stale() {
            self.faded = None;
            return false;
        }
        if self.faded.is_none() {
            let wait = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(FADE).await;
                this.update(cx, |_, cx| cx.notify()).ok();
            });
            self.faded = Some((Instant::now(), wait));
        }
        (self.faded.as_ref()).is_some_and(|(since, _)| since.elapsed() >= FADE)
    }

    fn render_terminal(&self, cx: &App) -> Option<AnyElement> {
        let (_, term) = self.term.as_ref()?;
        let theme = cx.theme();
        let ended = term.read(cx).has_ended().then(|| {
            div()
                .id("plugin-ended")
                .test_support()
                .absolute()
                .right(px(12.))
                .bottom(px(10.))
                .px(px(10.))
                .py(px(4.))
                .rounded(px(7.))
                .border_1()
                .border_color(theme.border)
                .bg(ui::tones(cx).card)
                .text_size(ui::text_px(12.5))
                .text_color(theme.muted_foreground)
                .child(tr("已结束"))
        });
        let shown = div().relative().size_full().child(term.clone());
        Some(shown.children(ended).into_any_element())
    }

    /// 网页：圆角框里，`radius` 是框里侧的圆角。
    fn render_web(&self, radius: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let web = self.web.as_ref()?;
        let border = cx.theme().border;
        web.update(cx, |web, cx| web.set_corners(Corners::all(px(radius)), cx));
        Some(
            div()
                .size_full()
                .border_1()
                .border_color(border)
                .rounded(px(radius + 1.))
                .overflow_hidden()
                .child(web.clone())
                .into_any_element(),
        )
    }

    /// 页面的内容：终端、网页，别的是一块一块的。
    fn render_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(term) = self.render_terminal(cx) {
            return term;
        }
        if self.web.is_some() {
            let web = self.render_web(11., cx);
            return div()
                .size_full()
                .pt(px(2.))
                .px(px(12.))
                .pb(px(12.))
                .children(web)
                .into_any_element();
        }
        let blocks = (self.drawn.as_ref()).map_or(Vec::new(), |now| now.blocks.clone());
        if blocks.is_empty() {
            return empty(cx).size_full().justify_center().into_any_element();
        }
        let dim = self.dim(cx);
        let stale = self.stale();
        let blocks = self.render_blocks(&blocks, window, cx);
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .id("plugin-doc")
                    .test_support()
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(px(900.))
                            .pt(px(6.))
                            .px(px(20.))
                            .pb(px(28.))
                            .gap(px(14.))
                            .when(dim, |el| el.opacity(0.5))
                            .children(blocks),
                    ),
            )
            .vertical_scrollbar(&self.scroll)
            .when(stale, |el| el.child(cover()))
            .into_any_element()
    }

    /// 面板的内容。
    fn render_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(drawn) = self.drawn.clone() else {
            return div().into_any_element();
        };
        let (dim, stale) = (self.dim(cx), self.stale());
        let mut body = v_flex()
            .relative()
            .w_full()
            .gap(px(8.))
            .pt(px(2.))
            .px(px(10.))
            .pb(px(8.));
        if let Some(web) = &drawn.web {
            let height = if web.height == 0 { 240 } else { web.height };
            body =
                body.child((div().w_full().h(px(height as f32))).children(self.render_web(9., cx)));
        } else if self.term.is_some() {
            body = body.child(
                div()
                    .w_full()
                    .h(px(240.))
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(px(10.))
                    .overflow_hidden()
                    .children(self.render_terminal(cx)),
            );
        } else if drawn.blocks.is_empty() && drawn.buttons.is_empty() {
            body = body.child(empty(cx).h(px(28.)));
        } else {
            body = body.children(self.render_blocks(&drawn.blocks, window, cx));
        }
        let buttons = self.render_buttons(cx);
        body.when(!buttons.is_empty(), |el| {
            el.child(h_flex().flex_wrap().gap(px(8.)).children(buttons))
        })
        .when(dim, |el| el.opacity(0.5))
        .when(stale, |el| el.child(cover()))
        .into_any_element()
    }
}

/// 盖在旧的内容上：看得见，点不了。
fn cover() -> impl IntoElement {
    (div().id("plugin-stale").absolute().inset_0().occlude()).test_support()
}

/// 「暂无内容」。
fn empty(cx: &App) -> Div {
    h_flex()
        .text_size(ui::text_px(13.))
        .text_color(cx.theme().muted_foreground)
        .child(tr("暂无内容"))
}

impl Render for PluginView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.panel() {
            true => self.render_panel(window, cx),
            false => self.render_page(window, cx),
        };
        let big = self.zoom.clone().map(|image| {
            let this = cx.entity().downgrade();
            let close = move |_: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| {
                    this.zoom = None;
                    cx.notify();
                })
                .ok();
            };
            let full = window.viewport_size();
            let picture =
                fr_chat::chat::attach::zoom("plugin-zoom", ImageSource::Image(image), close);
            // 盖住整个窗口，不只是这一块
            deferred(
                anchored()
                    .position(Point::default())
                    .child(div().relative().w(full.width).h(full.height).child(picture)),
            )
            .with_priority(2)
        });
        div()
            .map(|el| match self.panel() {
                true => el.w_full(),
                false => el.size_full(),
            })
            .child(body)
            .children(big)
    }
}

#[derive(Default)]
struct Seen {
    /// 左栏哪一项
    item: String,
    forms: BTreeSet<String>,
    pictures: BTreeSet<String>,
}

/// 照后缀认图的类型。
fn mime(path: &str) -> &'static str {
    let end = path.rsplit('.').next().unwrap_or_default();
    match end.to_ascii_lowercase().as_str() {
        "svg" => "image/svg+xml",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        _ => "",
    }
}
