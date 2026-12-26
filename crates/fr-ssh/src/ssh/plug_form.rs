//! 插件的连接方式的主机表单（[`super::form`] 的左边那一栏和右边卡片里的内容）：格子由插件声明，下面是名称、分组、
//! 跳板机（连接方式支持才有）、备注。
//!
//! 添加时「连接」先存下再打开头一种视图，连上了就转过去，连不上可以改了再连、「仍然保存」，取消就移除。
//! 「测试连接」照填着的连一次，不存。

use std::collections::BTreeMap;
use std::rc::Rc;

use fr_core::plugins::Connected;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_front::remote::{RemoteForm, RemoteFormView, RemoteStop};
use fr_ui::plugin_form::{Changed, Entered, Layout, PluginForm, Source};
use fr_ui::plugin_host::HostPlugins;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::Button;

use super::form::{Stop, about, chain, dot, head, hint, last_text, title};
use super::*;
use crate::host_form::{
    Carry, FORM_WIDTH, Mode, Probe, field, jump_picker, no_jump, ssh_jump_choices, try_term,
};

pub(super) enum PlugEvent {
    /// 不加了、改完了
    Close,
    /// 存下了但先不连
    Kept(String),
    /// 打开它：连上了、点了「打开」
    Open(String),
    /// 存下了，打开它的文件、网页看连不连得上（结果由 [`PlugForm::heard`] 告诉）
    Try(String, Look),
    /// 密码可能换了：存着哪些重新读一遍
    Saved,
}

/// 连一次到哪了。
#[derive(Clone)]
pub(super) enum Trial {
    Running,
    /// 原因
    Failed(SharedString),
    /// 插件说的一句
    Passed(SharedString),
}

pub(super) struct PlugForm {
    app: Entity<AppState>,
    home: String,
    mode: Mode,
    /// `插件/编号`
    way: String,
    view: RemoteFormView,
    stored: Stored,
    cells: Entity<PluginForm>,
    name: Entity<InputState>,
    note: Entity<InputState>,
    group: Option<String>,
    jump: Option<String>,
    /// 改已有的：载入时各格的样子
    base: Option<RemoteForm>,
    problem: Option<SharedString>,
    /// 正在存
    busy: bool,
    /// 添加时：存下的那台，连得上才算添加
    added: Option<String>,
    trial: Option<Trial>,
    trying: Option<Task<()>>,
    test: Option<Trial>,
    testing: Option<Task<()>>,
    plugins: Entity<HostPlugins>,
    _changed: Vec<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PlugEvent> for PlugForm {}

/// 主机 `mode` 的表单现在该是什么样；插件没了的是 None。
fn view_of(
    app: &AppState,
    home: &str,
    mode: &Mode,
    way: &str,
    stored: &Stored,
) -> Option<RemoteFormView> {
    let store = app.ssh_store(home);
    let host = match mode {
        Mode::Add => None,
        Mode::Edit(id) => Some(store.host(id)?),
    };
    let machine = app.ssh_machine(home).unwrap_or_default();
    remote::open_form(store, &machine, way, host, "", stored)
}

fn some(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_string())
}

impl PlugForm {
    /// 连接方式 `way` 的表单；插件没了的是 None。
    pub(super) fn open(
        app: &Entity<AppState>,
        home: &str,
        mode: Mode,
        way: &str,
        stored: Stored,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Entity<Self>> {
        let view = view_of(app.read(cx), home, &mode, way, &stored)?;
        let plugins = HostPlugins::of(app, home, cx);
        Some(cx.new(|cx| {
            let input = |hint: String, window: &mut Window, cx: &mut Context<Self>| {
                cx.new(|cx| InputState::new(window, cx).placeholder(hint))
            };
            let name = input(view.name_hint.clone(), window, cx);
            let note = input(String::new(), window, cx);
            let mut subscriptions = vec![
                cx.observe_in(app, window, |this, _, window, cx| {
                    this.refresh(window, cx);
                    cx.notify();
                }),
                cx.observe(&plugins, |_, _, cx| cx.notify()),
                // 表单关了：没连上的那台不留（连得上才算添加）
                cx.on_release(|this, cx| this.discard(cx)),
            ];
            for text in [&name, &note] {
                subscriptions.push(cx.subscribe(text, |this, _, event, cx| match event {
                    InputEvent::PressEnter { .. } => this.submit(cx),
                    InputEvent::Change => this.touched(cx),
                    _ => {}
                }));
            }
            let cells = Self::cells(app, home, &mode, way, &view, window, cx);
            let mut this = Self {
                app: app.clone(),
                home: home.to_string(),
                mode,
                way: way.to_string(),
                view,
                stored,
                cells,
                name,
                note,
                group: None,
                jump: None,
                base: None,
                problem: None,
                busy: false,
                added: None,
                trial: None,
                trying: None,
                test: None,
                testing: None,
                plugins,
                _changed: Vec::new(),
                _subscriptions: subscriptions,
            };
            this.load(window, cx);
            this
        }))
    }

    fn cells(
        app: &Entity<AppState>,
        home: &str,
        mode: &Mode,
        way: &str,
        view: &RemoteFormView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<PluginForm> {
        let saved = match mode {
            Mode::Edit(id) => id.as_str(),
            Mode::Add => "",
        };
        let source = Source::of("connect", way, saved);
        let cells = view.cells.clone();
        let (owner, computer, id) = (app.clone(), home.to_string(), saved.to_string());
        cx.new(|cx| {
            let form = PluginForm::of_cells(cells, Layout::Page, window, cx);
            let mut form = form.on_host(app, home, Some(source), true, cx);
            form.reads(Rc::new(move |field, cx| {
                (owner.read(cx)).ssh_secret_show(&computer, &id, field, cx)
            }));
            form
        })
    }

    /// 各格填成 `self.view` 的样子。
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (app, home) = (self.app.clone(), self.home.clone());
        self.cells = Self::cells(&app, &home, &self.mode, &self.way, &self.view, window, cx);
        self._changed = vec![
            cx.subscribe(&self.cells, |this, _, _: &Changed, cx| this.touched(cx)),
            cx.subscribe(&self.cells, |this, _, _: &Entered, cx| this.submit(cx)),
        ];
        let form = self.view.form.clone();
        self.group = some(&form.group);
        self.jump = some(&form.jump);
        for (input, text) in [(&self.name, form.name), (&self.note, form.note)] {
            input.update(cx, |state, cx| state.set_value(text, window, cx));
        }
        self.problem = None;
        self.base = matches!(self.mode, Mode::Edit(_)).then(|| self.form(cx));
        cx.notify();
    }

    /// 存着的在别处（另一个窗口）变了、存好了：没动过的重新载入，动过的留着，保存时只套改过的几样。
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let Some(view) = view_of(app, &self.home, &self.mode, &self.way, &self.stored) else {
            return;
        };
        if self.base.is_some() && view != self.view && !self.dirty(cx) {
            self.view = view;
            self.load(window, cx);
        }
    }

    /// 存着的密码类变了。
    pub(super) fn restock(&mut self, stored: Stored, window: &mut Window, cx: &mut Context<Self>) {
        if self.stored != stored {
            self.stored = stored;
            self.refresh(window, cx);
        }
    }

    /// 各格里写着的。点「显示」读出来、没再改的密码不算填过；别的格子动过的照写着的交（地址改了，存着的那条不再作数）。
    fn typed(&self, cx: &App) -> HashMap<String, String> {
        let cells = self.cells.read(cx);
        let typed: HashMap<String, String> = cells.typed(cx).into_iter().collect();
        let mut kept = typed.clone();
        for (id, text) in &mut kept {
            if cells.is_seen(id, text) {
                text.clear();
            }
        }
        match &self.base {
            Some(base) if base.typed == kept => kept,
            _ => typed,
        }
    }

    /// 现在填的。
    fn form(&self, cx: &App) -> RemoteForm {
        RemoteForm {
            id: match &self.mode {
                Mode::Edit(id) => id.clone(),
                Mode::Add => String::new(),
            },
            way: self.way.clone(),
            typed: self.typed(cx),
            name: self.name.read(cx).value().to_string(),
            group: self.group.clone().unwrap_or_default(),
            jump: self.jump.clone().unwrap_or_default(),
            note: self.note.read(cx).value().to_string(),
        }
    }

    fn machine(&self, cx: &App) -> String {
        self.app
            .read(cx)
            .ssh_machine(&self.home)
            .unwrap_or_default()
    }

    pub(super) fn dirty(&self, cx: &App) -> bool {
        self.base
            .as_ref()
            .is_some_and(|base| *base != self.form(cx))
    }

    pub(super) fn focus_first(&self, window: &mut Window, cx: &mut App) {
        if let Some(focus) = self.cells.read(cx).first_focus(cx) {
            focus.focus(window, cx);
        }
    }

    /// 改了：不对的话、测试的结果不作数了。失败的原因留着，边看边改。
    fn touched(&mut self, cx: &mut Context<Self>) {
        self.problem = None;
        if matches!(self.test, Some(Trial::Running | Trial::Passed(_))) {
            self.stop_test();
        }
        cx.notify();
    }

    fn stop_test(&mut self) {
        (self.test, self.testing) = (None, None);
    }

    /// 改选连接方式时带走的；这种没有地址、用户名的留着 `was` 里的。
    pub(super) fn carry(&self, was: Carry, cx: &App) -> Carry {
        let mut form = self.form(cx);
        Carry {
            host: form.typed.remove("host").unwrap_or(was.host),
            user: form.typed.remove("user").unwrap_or(was.user),
            name: form.name,
            group: self.group.clone(),
            note: form.note,
        }
    }

    pub(super) fn set_carry(&mut self, carry: Carry, window: &mut Window, cx: &mut Context<Self>) {
        let cells = &self.view.cells;
        let text = |id: &str| (cells.iter()).any(|cell| cell.id == id && cell.kind == "text");
        let given = [("host", carry.host), ("user", carry.user)];
        let typed: BTreeMap<String, String> = (given.into_iter())
            .filter(|(id, _)| text(id))
            .map(|(id, value)| (id.to_string(), value))
            .collect();
        (self.cells).update(cx, |cells, cx| cells.fill(&typed, window, cx));
        for (input, text) in [(&self.name, carry.name), (&self.note, carry.note)] {
            input.update(cx, |state, cx| state.set_value(text, window, cx));
        }
        self.group = carry.group;
        cx.notify();
    }

    /// 回车：添加时是「连接」，改已有的是「保存」。
    fn submit(&mut self, cx: &mut Context<Self>) {
        match self.mode {
            Mode::Add if !matches!(self.now(), Some(Trial::Running)) => self.connect(cx),
            Mode::Edit(_) if !self.busy && self.dirty(cx) => self.save(cx),
            _ => {}
        }
    }

    /// 卡片上写的：正测着的、测出来的在先。
    fn now(&self) -> Option<&Trial> {
        self.test.as_ref().or(self.trial.as_ref())
    }

    /// 存下，编号是 `id`；没填对的写在表单上。
    fn put(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        self.stop_test();
        self.problem = None;
        let mut form = self.form(cx);
        if self.added.is_some() {
            // 上一次连的时候存下了密码、现在删空了的：清掉，不用旧的
            form.id = id.to_string();
            for cell in self.view.cells.iter().filter(|cell| cell.kind == "secret") {
                let text = form.typed.entry(cell.id.clone()).or_default();
                if text.is_empty() {
                    *text = fr_front::form::form_cleared();
                }
            }
        }
        let machine = self.machine(cx);
        let store = self.app.read(cx).ssh_store(&self.home);
        let base = self.base.as_ref();
        let host = remote::save_form(store, &machine, &form, base, &self.stored, id);
        cx.notify();
        match host {
            Ok(host) => {
                let home = self.home.clone();
                (self.app).update(cx, |app, cx| app.put_host(&home, host, cx))
            }
            Err(err) => {
                self.problem = Some(err.into());
                false
            }
        }
    }

    /// 等刚存的都交到那台电脑上，再做 `then`。
    fn after(
        &mut self,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let home = self.home.clone();
        let synced = self.app.update(cx, |app, _| app.synced(&home));
        cx.spawn(async move |this, cx| {
            synced.await;
            this.update(cx, |this, cx| {
                cx.emit(PlugEvent::Saved);
                then(this, cx);
                cx.notify();
            })
            .ok();
        })
    }

    /// 「连接」「重新连接」。
    fn connect(&mut self, cx: &mut Context<Self>) {
        let id = match self.added.clone() {
            Some(id) => id,
            None => self.app.read(cx).ssh_new_id(&self.home, 'h'),
        };
        if !self.put(&id, cx) {
            return;
        }
        self.added = Some(id.clone());
        self.trial = Some(Trial::Running);
        let host = (self.app.read(cx).ssh_host(&self.home, &id)).unwrap_or_default();
        let look = open::first_look(&self.app.read(cx).ssh_way(&self.home, &host));
        let going = self.after(
            move |this, cx| match look {
                Look::Term => this.try_terminal(id, cx),
                look => cx.emit(PlugEvent::Try(id, look)),
            },
            cx,
        );
        self.trying = Some(going);
    }

    /// 开头一个终端看连不连得上；连上了的留着，就是它的第一个终端。
    fn try_terminal(&mut self, id: String, cx: &mut Context<Self>) {
        let home = self.home.clone();
        let connecting = self.app.update(cx, |app, cx| app.ssh_connect(&home, cx));
        self.trying = Some(cx.spawn(async move |this, cx| {
            let mut heard = |probe: Probe| {
                let trial = match probe {
                    Probe::Idle | Probe::Running(_) => Trial::Running,
                    Probe::Failed(why) => Trial::Failed(why),
                    Probe::Ready => Trial::Passed(SharedString::default()),
                };
                this.update(cx, |this, cx| this.heard(trial, cx)).is_ok()
            };
            match connecting.await {
                Ok(conn) => try_term(conn, &id, BTreeMap::new(), heard).await,
                Err(err) => {
                    heard(Probe::Failed(err.to_string().into()));
                }
            }
        }));
    }

    /// 正试着的那台。
    pub(super) fn trying(&self) -> Option<&str> {
        self.added.as_deref()
    }

    /// 试得怎么样了；连上了就转过去。
    pub(super) fn heard(&mut self, trial: Trial, cx: &mut Context<Self>) {
        if let (Trial::Passed(_), Some(id)) = (&trial, &self.added) {
            let id = id.clone();
            self.added = None;
            cx.emit(PlugEvent::Open(id));
        }
        self.trial = Some(trial);
        cx.notify();
    }

    /// 「仍然保存」：照现在填的存下，不再连。
    fn keep(&mut self, cx: &mut Context<Self>) {
        let id = match self.added.clone() {
            Some(id) => id,
            None => self.app.read(cx).ssh_new_id(&self.home, 'h'),
        };
        if !self.put(&id, cx) {
            return;
        }
        // 表单马上关掉，不等它
        self.after(move |_, cx| cx.emit(PlugEvent::Kept(id)), cx)
            .detach();
        self.busy = true;
        (self.added, self.trying) = (None, None);
    }

    /// 「保存」。
    fn save(&mut self, cx: &mut Context<Self>) {
        let Mode::Edit(id) = self.mode.clone() else {
            return;
        };
        if !self.put(&id, cx) {
            return;
        }
        self.busy = true;
        // 存下的就是新的基准，密码存好了、格子里不留：等存着的那份推回来重新载入
        self.base = Some(self.form(cx));
        self.view = RemoteFormView::default();
        self.after(|this, _| this.busy = false, cx).detach();
    }

    /// 「放弃修改」：回到存着的。
    fn revert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_test();
        let app = self.app.read(cx);
        if let Some(view) = view_of(app, &self.home, &self.mode, &self.way, &self.stored) {
            self.view = view;
            self.load(window, cx);
        }
    }

    /// 添加到一半不要了：存下的那台移除，还在连的停下。
    pub(super) fn discard(&mut self, cx: &mut App) {
        self.stop_test();
        (self.trying, self.trial) = (None, None);
        if let Some(id) = self.added.take() {
            let home = self.home.clone();
            self.app.update(cx, |app, cx| {
                data::remove_host(app, &home, &id, cx);
            });
        }
    }

    /// 「取消」「关闭」、返回。
    pub(super) fn close(&mut self, cx: &mut Context<Self>) {
        self.discard(cx);
        cx.emit(PlugEvent::Close);
    }

    /// 「测试连接」。
    fn attempt(&mut self, cx: &mut Context<Self>) {
        self.stop_test();
        self.problem = None;
        cx.notify();
        let ask = remote::test_form(&self.machine(cx), &self.form(cx), &self.stored);
        let conn = self.app.read(cx).ssh_conn(&self.home);
        let (ask, conn) = match (ask, conn) {
            (Ok(ask), Some(conn)) => (ask, conn),
            (Err(err), _) => return self.problem = Some(err.into()),
            (_, None) => return self.problem = Some(tr("主机未连接").into()),
        };
        self.test = Some(Trial::Running);
        let work = conn.plugin_connect_test(&ask);
        // 改已有的写它存着的名字，没存下的写填着的（没填名称的是地址）
        let name = match &self.base {
            Some(base) if !base.name.is_empty() => base.name.clone(),
            _ => (self.stops(cx).pop()).map_or_else(String::new, |stop| stop.name),
        };
        let about = fr_ui::plugin_work::about(work.owner, name);
        let asked = fr_channel::plugin_finished::<Connected>(work);
        self.testing = Some(cx.spawn(async move |this, cx| {
            let got = asked.await;
            drop(about);
            this.update(cx, |this, cx| {
                this.test = match got {
                    Ok(done) => Some(Trial::Passed(done.message.into())),
                    // 问密码时点了「取消」：回到没测的样子
                    Err(err) if ApiError::code_of(&err) == Some(ErrorCode::Cancelled) => None,
                    Err(err) => Some(Trial::Failed(format!("{err:#}").into())),
                };
                cx.notify();
            })
            .ok();
        }));
    }

    /// 标题：改的是哪台。
    pub(super) fn title(&self) -> SharedString {
        let name = self.base.as_ref().map(|base| base.name.clone());
        let name = name.filter(|name| !name.is_empty());
        name.unwrap_or_else(|| self.view.name.clone()).into()
    }

    // ---- 画 ----

    fn stops(&self, cx: &App) -> Vec<RemoteStop> {
        let app = self.app.read(cx);
        let origin = app.machine_name(&self.home);
        let machine = app.ssh_machine(&self.home).unwrap_or_default();
        let form = self.form(cx);
        remote::stops(app.ssh_store(&self.home), &machine, &form, &origin)
    }

    /// 右边的卡片里的内容。
    pub(super) fn render_card(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme();
        let (success, danger) = (theme.success, theme.danger);
        let stops = self.stops(cx);
        let last = stops.len() - 1;
        let target = SharedString::from(stops[last].name.clone());
        let now = self.now().cloned();
        // 只知道通没通：直连的断在最后一段，经跳板机的不知道断在哪
        let mark = |at: usize| match &now {
            None => Stop::Idle,
            Some(Trial::Passed(_)) => Stop::Done,
            _ if at == 0 => Stop::Done,
            Some(Trial::Running) if at == last => Stop::Now,
            Some(Trial::Failed(_)) if last == 1 => Stop::Bad,
            _ => Stop::Idle,
        };
        let mut line: Vec<(SharedString, SharedString, Stop)> = (stops.into_iter().enumerate())
            .map(|(at, stop)| (stop.name.into(), stop.note.into(), mark(at)))
            .collect();
        // 别的主机的窗口：这台电脑先连到那台，再由那台发起
        if self.home != LOCAL {
            line.insert(0, (tr("本机").into(), SharedString::default(), mark(0)));
        }
        let path = chain(line, cx).into_any_element();
        match now {
            None => {
                let mut list = vec![title(tr("连接路径")).into_any_element(), path];
                match &self.mode {
                    Mode::Edit(id) => {
                        let last = last_text(self.app.read(cx), &self.home, id);
                        list.push(hint(last, cx).into_any_element());
                        list.push(self.render_open(id, cx).into_any_element());
                    }
                    Mode::Add => {
                        let home = self.app.read(cx).machine_name(&self.home);
                        let text = tf!(
                            "主机和密码保存在 {home}，由它发起连接。",
                            home = home.as_ref()
                        );
                        list.push(hint(text, cx).into_any_element());
                    }
                }
                let row = self.plugins.read(cx).row(&self.view.plugin);
                let plugin = match row {
                    Some(row) => format!("{} {}", row.name, row.version).trim().to_string(),
                    None => self.view.plugin.clone(),
                };
                let name = title(self.view.name.clone()).pt(px(6.));
                list.push(name.into_any_element());
                list.push(about(tr("用途"), self.view.views.clone(), cx).into_any_element());
                list.push(about(tr("插件"), plugin, cx).into_any_element());
                list
            }
            Some(Trial::Running) => {
                let spin = fr_ui::marks::sticks(15.).into_any_element();
                let text = tf!("正在连接 {name}…", name = target.as_ref());
                vec![head(spin, text).into_any_element(), path]
            }
            Some(Trial::Failed(why)) => {
                let mut list = vec![head(dot(danger), tr("连接失败")).into_any_element()];
                if !why.is_empty() {
                    let why = div().text_sm().whitespace_normal().child(why);
                    list.push(why.into_any_element());
                }
                list.push(path);
                list
            }
            Some(Trial::Passed(said)) => {
                let text = match self.test {
                    Some(_) => tr("连接成功"),
                    None => tr("已连接"),
                };
                let mut list = vec![head(dot(success), text).into_any_element(), path];
                if !said.is_empty() {
                    list.push(hint(said, cx).into_any_element());
                }
                list
            }
        }
    }

    fn render_open(&self, id: &str, cx: &mut Context<Self>) -> Div {
        let app = self.app.read(cx);
        let host = app.ssh_host(&self.home, id).unwrap_or_default();
        let text = match open::opens_term(&app.ssh_way(&self.home, &host)) {
            true => tr("打开终端"),
            false => tr("打开"),
        };
        let (dirty, id) = (self.dirty(cx), id.to_string());
        h_flex().pt(px(6.)).child(
            Button::new("form-terminal")
                .primary()
                .label(text)
                .disabled(dirty)
                .when(dirty, |button| button.tooltip(tr("请先保存修改")))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(PlugEvent::Open(id.clone())))),
        )
    }

    fn render_buttons(&self, cx: &mut Context<Self>) -> Div {
        let running = matches!(self.trial, Some(Trial::Running));
        let testing = matches!(self.test, Some(Trial::Running));
        let test = Button::new("host-test")
            .ghost()
            .label(tr("测试连接"))
            .loading(testing)
            .disabled(self.busy || running || testing)
            .on_click(cx.listener(|this, _, _, cx| this.attempt(cx)));
        let row = h_flex().gap(px(8.)).pt(px(4.));
        if matches!(self.mode, Mode::Edit(_)) {
            let dirty = self.dirty(cx);
            return row
                .child(
                    Button::new("host-save")
                        .primary()
                        .label(tr("保存"))
                        .disabled(!dirty || self.busy)
                        .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                )
                .child(
                    Button::new("host-revert")
                        .secondary()
                        .label(tr("放弃修改"))
                        .disabled(!dirty)
                        .on_click(cx.listener(|this, _, window, cx| this.revert(window, cx))),
                )
                .child(div().flex_1())
                .child(test)
                .child(
                    Button::new("host-close")
                        .ghost()
                        .label(tr("关闭"))
                        .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                );
        }
        let failed = matches!(self.now(), Some(Trial::Failed(_)));
        row.child(
            Button::new("add-connect")
                .primary()
                .label(match failed {
                    true => tr("重新连接"),
                    false => tr("连接"),
                })
                .loading(running)
                .disabled(self.busy || running || testing)
                .on_click(cx.listener(|this, _, _, cx| this.connect(cx))),
        )
        .child(
            Button::new("add-cancel")
                .secondary()
                .label(tr("取消"))
                .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
        )
        .child(div().flex_1())
        .when(failed, |row| {
            row.child(
                Button::new("add-keep")
                    .ghost()
                    .label(tr("仍然保存"))
                    .tooltip(tr("保存此主机，稍后连接"))
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.keep(cx))),
            )
        })
        .child(test)
    }
}

impl Render for PlugForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.read(cx);
        let (danger, groups) = (cx.theme().danger, app.ssh_groups(&self.home));
        let me = match &self.mode {
            Mode::Edit(id) => id.as_str(),
            Mode::Add => "",
        };
        let jump = self.view.jump.then(|| {
            let none = no_jump(app, &self.home, self.group.as_deref(), me);
            let choices = ssh_jump_choices(app, &self.home, me);
            let this = cx.entity().downgrade();
            let pick = move |to, _: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| {
                    this.jump = to;
                    this.touched(cx);
                })
                .ok();
            };
            let now = self.jump.clone();
            let picker = jump_picker(choices, now, none, tr("SSH 主机"), pick, cx);
            field(tr("跳板机"), None, picker, cx)
        });
        let (this, made) = (cx.entity().downgrade(), cx.entity().downgrade());
        let new_group = crate::host_form::new_group(
            self.app.clone(),
            self.home.clone(),
            self.group.clone(),
            move |id, _, cx| {
                made.update(cx, |this, cx| {
                    this.group = Some(id);
                    this.touched(cx);
                })
                .ok();
            },
        );
        let group = ways::group_picker(
            "group",
            groups,
            self.group.clone(),
            Some(new_group),
            move |to, _, cx| {
                this.update(cx, |this, cx| {
                    this.group = to;
                    this.touched(cx);
                })
                .ok();
            },
        );
        let name = field(
            tr("名称"),
            None,
            Input::new(&self.name).aria_label(tr("名称")),
            cx,
        );
        let group = field(tr("分组"), None, group, cx);
        v_flex()
            .w(px(FORM_WIDTH))
            .flex_none()
            .gap(px(14.))
            .child(self.cells.clone())
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .child(div().flex_1().min_w_0().child(name))
                    .child(div().w(px(200.)).flex_none().child(group)),
            )
            .children(jump)
            .child(field(tr("备注"), None, Input::new(&self.note), cx))
            .children(self.problem.clone().map(|problem| {
                div()
                    .id("plug-form-problem")
                    .test_support()
                    .aria_label(problem.clone())
                    .text_sm()
                    .text_color(danger)
                    .whitespace_normal()
                    .child(problem)
            }))
            .child(self.render_buttons(cx))
    }
}
