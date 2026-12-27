//! 用插件的接入方式连的主机的表单（清单的 `[[reach]]`）：格子由插件声明，下面是名称、初始目录、启动时自动连接。和
//! [`HostForm`](crate::host_form::HostForm) 管理的主机那一种对应，添加、改已有的共用；照什么存在 fr-front 的
//! `servers`。

use fr_channel::TestSecret;
use fr_core::i18n::{tr, trc};
use fr_core::tf;
use fr_front::servers::{self, ReachFormView};
use fr_ui::app_state::AppState;
use fr_ui::machines::LOCAL;
use fr_ui::plugin_form::{Changed, Entered, Layout, PluginForm, Source};
use fr_ui::settings::Server;
use fr_ui::{lay, ui};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::host_form::{
    Common, HostFormEvent, Mode, Step, advanced_head, button_row, field, own_step,
};

pub(crate) struct ReachForm {
    app: Entity<AppState>,
    mode: Mode,
    /// `插件/编号`
    way: String,
    view: ReachFormView,
    cells: Entity<PluginForm>,
    name: Entity<InputState>,
    start_dir: Entity<InputState>,
    auto_connect: bool,
    /// 改已有的：载入时各格的样子
    base: Option<servers::ReachForm>,
    /// 「高级选项」展开着
    advanced: bool,
    problem: Option<SharedString>,
    /// 添加时：存下的那台，连得上才算添加
    added: Option<String>,
    /// 按钮画在外面那一页的顶上
    pub(crate) apart: bool,
    _changed: Vec<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<HostFormEvent> for ReachForm {}

/// 名单在本机上，插件也装在本机上。
pub(crate) fn machine(app: &AppState) -> String {
    app.ssh_machine(LOCAL).unwrap_or_default()
}

/// 表单现在该是什么样；插件没了的是 None。
fn view_of(app: &AppState, mode: &Mode, way: &str) -> Option<ReachFormView> {
    let id = match mode {
        Mode::Add => "",
        Mode::Edit(id) => id,
    };
    servers::open_reach(app.ssh_store(LOCAL), &machine(app), way, id)
}

impl ReachForm {
    /// 接入方式 `way` 的表单；插件没了的是 None。
    pub(crate) fn open(
        app: &Entity<AppState>,
        mode: Mode,
        way: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Entity<Self>> {
        let view = view_of(app.read(cx), &mode, way)?;
        Some(cx.new(|cx| {
            let input = |hint: &str, window: &mut Window, cx: &mut Context<Self>| {
                cx.new(|cx| InputState::new(window, cx).placeholder(hint.to_string()))
            };
            let name = input(&view.name_hint, window, cx);
            let start_dir = input(tr("留空则为主目录"), window, cx);
            let mut subscriptions =
                vec![
                    cx.observe_in(app, window, |this, _, window, cx| {
                        this.refresh(window, cx);
                        cx.notify();
                    }),
                    // 表单关了：没连上的那台不留（连得上才算添加）
                    cx.on_release(|this, cx| {
                        if !this.added.as_deref().is_some_and(|id| {
                            matches!(own_step(this.app.read(cx), id), Step::Ready(_))
                        }) {
                            this.discard(cx);
                        }
                    }),
                ];
            for text in [&name, &start_dir] {
                subscriptions.push(cx.subscribe_in(text, window, |this, _, event, window, cx| {
                    match event {
                        InputEvent::PressEnter { .. } => this.submit(window, cx),
                        InputEvent::Change => this.touched(cx),
                        _ => {}
                    }
                }));
            }
            let cells = Self::cells(app, &mode, way, &view, window, cx);
            let mut this = Self {
                app: app.clone(),
                mode,
                way: way.to_string(),
                view,
                cells,
                name,
                start_dir,
                auto_connect: true,
                base: None,
                advanced: false,
                problem: None,
                added: None,
                apart: false,
                _changed: Vec::new(),
                _subscriptions: subscriptions,
            };
            this.load(window, cx);
            // 改一台这几项不是默认值的主机时展开着
            let more = (this.view.cells.iter())
                .filter(|cell| cell.advanced && cell.kind != "bool")
                .any(|cell| !cell.text.is_empty());
            this.advanced = this.base.is_some() && (more || this.summary(cx).is_some());
            this
        }))
    }

    fn cells(
        app: &Entity<AppState>,
        mode: &Mode,
        way: &str,
        view: &ReachFormView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<PluginForm> {
        let saved = match mode {
            Mode::Edit(id) => id.as_str(),
            Mode::Add => "",
        };
        let source = Source::of("reach", way, saved);
        let cells = view.cells.clone();
        cx.new(|cx| {
            PluginForm::of_cells(cells, Layout::Page, window, cx)
                .apart()
                .on_host(app, LOCAL, Some(source), true, cx)
        })
    }

    /// 各格填成 `self.view` 的样子。
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let app = self.app.clone();
        self.cells = Self::cells(&app, &self.mode, &self.way, &self.view, window, cx);
        self._changed = vec![
            // 高级选项那几格画在这边
            cx.observe(&self.cells, |_, _, cx| cx.notify()),
            cx.subscribe(&self.cells, |this, _, _: &Changed, cx| this.touched(cx)),
            cx.subscribe_in(&self.cells, window, |this, _, _: &Entered, window, cx| {
                this.submit(window, cx)
            }),
        ];
        let form = self.view.form.clone();
        self.auto_connect = form.auto_connect;
        for (input, text) in [(&self.name, form.name), (&self.start_dir, form.start_dir)] {
            input.update(cx, |state, cx| state.set_value(text, window, cx));
        }
        self.problem = None;
        self.base = matches!(self.mode, Mode::Edit(_)).then(|| self.form(cx));
        cx.notify();
    }

    /// 存着的在别处变了、存好了：没动过的重新载入，动过的留着，保存时只套改过的几样。
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = view_of(self.app.read(cx), &self.mode, &self.way) else {
            return;
        };
        if self.base.is_some() && view != self.view && !self.dirty(cx) {
            self.view = view;
            self.load(window, cx);
        }
    }

    /// 现在填的。
    fn form(&self, cx: &App) -> servers::ReachForm {
        servers::ReachForm {
            id: match &self.mode {
                Mode::Edit(id) => id.clone(),
                Mode::Add => self.added.clone().unwrap_or_default(),
            },
            way: self.way.clone(),
            typed: self.cells.read(cx).typed(cx).into_iter().collect(),
            name: self.name.read(cx).value().to_string(),
            start_dir: self.start_dir.read(cx).value().to_string(),
            auto_connect: self.auto_connect,
        }
    }

    fn dirty(&self, cx: &App) -> bool {
        (self.base.as_ref()).is_some_and(|base| *base != self.form(cx))
    }

    fn touched(&mut self, cx: &mut Context<Self>) {
        self.problem = None;
        cx.notify();
    }

    pub(crate) fn focus_first(&self, window: &mut Window, cx: &mut App) {
        if let Some(focus) = self.cells.read(cx).first_focus(cx) {
            focus.focus(window, cx);
        }
    }

    pub(crate) fn common(&self, cx: &App) -> Common {
        Common {
            name: self.name.read(cx).value().to_string(),
            start_dir: self.start_dir.read(cx).value().to_string(),
            auto_connect: self.auto_connect,
        }
    }

    pub(crate) fn set_common(
        &mut self,
        common: Common,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (input, text) in [
            (&self.name, common.name),
            (&self.start_dir, common.start_dir),
        ] {
            input.update(cx, |state, cx| state.set_value(text, window, cx));
        }
        self.auto_connect = common.auto_connect;
        cx.notify();
    }

    /// 填的收成主机；没填对的写在表单上。
    fn collect(&mut self, cx: &mut Context<Self>) -> Option<Server> {
        let form = self.form(cx);
        let app = self.app.read(cx);
        let store = app.ssh_store(LOCAL);
        let got = servers::save_reach(store, &machine(app), &form, self.base.as_ref(), &form.id);
        self.problem = got.as_ref().err().map(|err| err.clone().into());
        cx.notify();
        got.ok().map(Server::from)
    }

    /// 回车：添加时是「连接」，改已有的是「保存」。
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.mode {
            Mode::Add => self.connect(cx),
            Mode::Edit(_) => self.save(window, cx),
        }
    }

    // ---- 添加 ----

    pub(crate) fn step(&self, cx: &App) -> Step {
        match &self.added {
            Some(id) => own_step(self.app.read(cx), id),
            None => Step::Form,
        }
    }

    /// 添加时已经存下的那台。
    pub(crate) fn added(&self) -> Option<&String> {
        self.added.as_ref()
    }

    /// 「连接」「重新连接」：第一次存下来去连，连不上改了再点是照新填的更新了再连。
    fn connect(&mut self, cx: &mut Context<Self>) {
        if matches!(self.step(cx), Step::Connecting(_) | Step::Ready(_)) {
            return;
        }
        // 上一次存下的在别处移除了：当新的
        self.added = (self.added.take()).filter(|id| self.app.read(cx).server(id).is_some());
        let Some(server) = self.collect(cx) else {
            return;
        };
        let again = self.added.clone();
        let id = self.app.update(cx, |app, cx| match again {
            Some(id) => app.update_server(server, cx).map(|_| id),
            None => app.add_server(server, cx),
        });
        let Some(id) = id else {
            return;
        };
        self.added = Some(id.clone());
        (self.app).update(cx, |app, cx| drop(app.connect_fresh(&id, cx)));
    }

    /// 「仍然保存」：照现在填的存下，不再连。
    fn keep(&mut self, cx: &mut Context<Self>) {
        let Some(server) = self.collect(cx) else {
            return;
        };
        let id = server.id.clone();
        let saved = (self.app).update(cx, |app, cx| app.update_server(server, cx).is_some());
        if saved {
            self.added = None;
            cx.emit(HostFormEvent::Kept(id));
        }
    }

    /// 添加到一半不要了：已经存下的那台移除，还在连的停下。
    pub(crate) fn discard(&mut self, cx: &mut App) {
        if let Some(id) = self.added.take() {
            self.app.update(cx, |app, cx| app.remove_server(&id, cx));
        }
    }

    /// 关掉添加主机页：连上了的留着，没连上的同「取消」。
    pub(crate) fn close(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.step(cx), Step::Ready(_)) {
            self.discard(cx);
        }
        cx.emit(HostFormEvent::Close);
    }

    // ---- 改已有的 ----

    /// 「保存」。填的变了的已经断开了旧的连接，马上照新的连。
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.dirty(cx) {
            return;
        }
        let Some(server) = self.collect(cx) else {
            return;
        };
        let id = server.id.clone();
        let Some(reconnect) = (self.app).update(cx, |app, cx| app.update_server(server, cx)) else {
            return;
        };
        if reconnect {
            (self.app).update(cx, |app, cx| drop(app.connect(&id, cx)));
            let text = tr("重新打开仓库后，新设置生效。");
            window.push_notification(Notification::info(text), cx);
        }
        self.revert(window, cx);
    }

    /// 回到存着的：「放弃修改」、存好了。
    fn revert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = view_of(self.app.read(cx), &self.mode, &self.way) {
            self.view = view;
            self.load(window, cx);
        }
    }

    /// 「测试连接」：照填着的连一次，不存。
    fn test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(server) = self.collect(cx) else {
            return;
        };
        let app = self.app.clone();
        fr_ui::diagnose::Diagnose::open_form(app, &server, &[], TestSecret::Known, window, cx);
    }

    // ---- 画 ----

    /// 收着时写的一句：初始目录、不自动连接。
    fn summary(&self, cx: &App) -> Option<String> {
        let dir = self.start_dir.read(cx).value().trim().to_string();
        let mut parts: Vec<String> = Vec::new();
        if !dir.is_empty() {
            parts.push(tf!("初始目录 {dir}", dir));
        }
        if !self.auto_connect {
            parts.push(tr("启动时不自动连接").to_string());
        }
        (!parts.is_empty()).then(|| parts.join(tr("，")))
    }

    fn render_advanced(&self, cx: &mut Context<Self>) -> Div {
        let more = self.cells.update(cx, |cells, cx| cells.more(cx));
        v_flex()
            .gap(px(14.))
            .children(more)
            .child(field(
                tr("初始目录"),
                None,
                ui::input(&self.start_dir, cx),
                cx,
            ))
            .child(field(
                tr("启动时自动连接"),
                None,
                h_flex().min_h(px(32.)).child(
                    Switch::new("auto-connect")
                        .small()
                        .checked(self.auto_connect)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.auto_connect = *checked;
                            this.touched(cx);
                        })),
                ),
                cx,
            ))
    }

    /// 一排按钮（见 [`crate::host_form::button_row`]）。
    pub(crate) fn render_buttons(&self, cx: &mut Context<Self>) -> Option<Div> {
        let row = button_row(self.apart);
        if matches!(self.mode, Mode::Edit(_)) {
            let dirty = self.dirty(cx);
            return Some(
                row.child(
                    Button::new("host-save")
                        .primary()
                        .label(tr("保存"))
                        .disabled(!dirty)
                        .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                )
                .child(
                    Button::new("host-revert")
                        .secondary()
                        .label(tr("放弃修改"))
                        .disabled(!dirty)
                        .on_click(cx.listener(|this, _, window, cx| this.revert(window, cx))),
                )
                .child(
                    Button::new("host-test")
                        .ghost()
                        .label(tr("测试连接"))
                        .on_click(cx.listener(|this, _, window, cx| this.test(window, cx))),
                ),
            );
        }
        let step = self.step(cx);
        let busy = matches!(step, Step::Connecting(_));
        let failed = matches!(step, Step::Failed(..));
        if matches!(step, Step::Ready(_)) {
            return None;
        }
        Some(
            row.child(
                Button::new("add-connect")
                    .primary()
                    .label(match failed {
                        true => tr("重新连接"),
                        false => tr("连接"),
                    })
                    .loading(busy)
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.connect(cx))),
            )
            .child(
                Button::new("add-cancel")
                    .secondary()
                    .label(tr("取消"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.discard(cx);
                        cx.emit(HostFormEvent::Close);
                    })),
            )
            .when(failed, |row| {
                row.child(
                    Button::new("add-keep")
                        .secondary()
                        .label(tr("仍然保存"))
                        .tooltip(tr("保存此主机，稍后连接"))
                        .on_click(cx.listener(|this, _, _, cx| this.keep(cx))),
                )
            }),
        )
    }
}

/// 只读的几行：左边名字，右边值。
pub(crate) fn rows(list: Vec<(String, String)>, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let row = |(name, value): (String, String)| {
        h_flex()
            .min_h(px(28.))
            .gap(px(16.))
            .text_size(ui::text_px(13.))
            .child(
                div()
                    .w(px(lay::FORM_LABEL))
                    .flex_none()
                    .text_color(muted)
                    .child(name),
            )
            .child(div().flex_1().min_w_0().whitespace_normal().child(value))
    };
    v_flex().gap(px(2.)).children(list.into_iter().map(row))
}

/// 没填对的那句。
pub(crate) fn problem_line(text: SharedString, cx: &App) -> impl IntoElement {
    div()
        .id("reach-problem")
        .test_support()
        .aria_label(text.clone())
        .text_sm()
        .text_color(cx.theme().danger)
        .whitespace_normal()
        .child(text)
}

impl Render for ReachForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let way = (self.base.is_some()).then(|| {
            let name = trc("字段", "接入方式").to_string();
            rows(vec![(name, self.view.name.clone())], cx)
        });
        let toggle = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.advanced = !this.advanced;
            cx.notify();
        });
        let head = advanced_head(self.advanced, self.summary(cx), toggle, cx);
        let advanced = self.advanced.then(|| self.render_advanced(cx));
        v_flex()
            .w_full()
            .gap(px(14.))
            .children(way)
            .child(self.cells.clone())
            .child(field(tr("名称"), None, ui::input(&self.name, cx), cx))
            .child(head)
            .children(advanced)
            .children((self.problem.clone()).map(|text| problem_line(text, cx)))
            .children((!self.apart).then(|| self.render_buttons(cx)).flatten())
    }
}
