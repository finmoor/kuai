//! 远程页的添加、编辑主机页（原型见 `docs/design/ssh/design-demos/ssh-v5.html`）。
//!
//! 左边最上面选连接方式（装了带连接方式的插件才有），下面是 SSH 的表单（[`HostForm`]，多了分组、连接后运行、
//! 备注），或者照插件声明的字段画的一张（[`PlugForm`]）；改选时地址、用户名、名称、分组、备注带过去，各种填到
//! 一半的留着。右边一张卡片：连接路径（从哪台电脑发起、经过哪几台跳板机），点了「连接」以后是连到哪一步了。
//!
//! 这里加的主机不装常驻进程；要切换过去用会话、Git、文件的主机从左上角的主机菜单添加，那是另一张表
//! （见 `super::data`）。SSH 的卡片上写明这一点。

use fr_front::remote::RemoteWay;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::Button;

use super::plug_form::{PlugEvent, PlugForm, Trial};
use super::*;
use crate::host_form::{Carry, FORM_WIDTH, HostForm, HostFormEvent, Mode, Outline, Step, field};

pub(super) enum FormEvent {
    /// 不加了、改完了：回主机页
    Close,
    /// 存下了但先不连：回主机页，选中它
    Kept(String),
    /// 打开这台主机
    Open(String),
    /// 打开刚存下的主机的文件、网页，看连不连得上（结果由 [`FormPage::heard`] 告诉）
    Try(String, Look),
    /// 密码可能换了：存着哪些重新读一遍
    Saved,
}

/// 连接路径上的一台走到哪了。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Stop {
    Idle,
    Now,
    Done,
    Bad,
}

pub(super) struct FormPage {
    app: Entity<AppState>,
    home: String,
    mode: Mode,
    /// 选着的连接方式（`插件/编号`）；SSH 是空的
    way: String,
    ssh: Option<Entity<HostForm>>,
    /// 插件的连接方式各一张：改选过的留着填到一半的
    plugs: HashMap<String, Entity<PlugForm>>,
    /// 改选时带过去的
    carry: Carry,
    stored: Stored,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<FormEvent> for FormPage {}

/// 连接路径：从发起连接的电脑到目标，一台一行（名字、说明、走到哪了）。
pub(super) fn chain(stops: Vec<(SharedString, SharedString, Stop)>, cx: &App) -> Div {
    let theme = cx.theme();
    let (muted, primary, border) = (theme.muted_foreground, theme.primary, theme.border);
    let last = stops.len() - 1;
    let mut column = v_flex();
    for (at, (name, note, stop)) in stops.into_iter().enumerate() {
        let mark = match stop {
            Stop::Now => Spinner::new().xsmall().into_any_element(),
            Stop::Done => dot(theme.success),
            Stop::Bad => dot(theme.danger),
            Stop::Idle => div()
                .size(px(8.))
                .rounded_full()
                .border_1()
                .border_color(muted)
                .into_any_element(),
        };
        column = column.child(
            h_flex()
                .h(px(26.))
                .gap(px(10.))
                .text_sm()
                .child(h_flex().w(px(14.)).flex_none().justify_center().child(mark))
                .child(
                    div()
                        .flex_none()
                        .max_w(px(180.))
                        .truncate()
                        .when(at == last, |name| name.text_color(primary))
                        .child(name),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(muted)
                        .child(note),
                ),
        );
        // 两台之间一小段竖线
        if at != last {
            column = column.child(div().ml(px(6.5)).w(px(1.)).h(px(8.)).bg(border));
        }
    }
    column
}

/// 卡片最上面一行：状态的点（或转圈）和一句话。
pub(super) fn head(mark: AnyElement, text: impl Into<SharedString>) -> Div {
    h_flex()
        .gap(px(8.))
        .child(mark)
        .child(div().font_weight(FontWeight::SEMIBOLD).child(text.into()))
}

pub(super) fn dot(color: Hsla) -> AnyElement {
    div()
        .size(px(8.))
        .rounded_full()
        .bg(color)
        .into_any_element()
}

/// 卡片里一段的名字。
pub(super) fn title(text: impl Into<SharedString>) -> Div {
    div().font_weight(FontWeight::SEMIBOLD).child(text.into())
}

pub(super) fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .whitespace_normal()
        .child(text.into())
}

/// 「用途」这样的一行。
pub(super) fn about(label: &'static str, value: impl Into<SharedString>, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .items_start()
        .gap(px(12.))
        .text_sm()
        .child(div().w(px(64.)).flex_none().text_color(muted).child(label))
        .child(div().flex_1().min_w_0().child(value.into()))
}

/// 主机 `id` 上次连接是什么时候。
pub(super) fn last_text(app: &AppState, home: &str, id: &str) -> SharedString {
    match app.ssh_recent(home, id) {
        Some(at) => {
            let when = fr_core::task_text::ago(at, hosts::now_secs());
            tf!("上次连接 {when}", when).into()
        }
        None => tr("从未连接").into(),
    }
}

impl FormPage {
    pub(super) fn new(
        app: Entity<AppState>,
        home: String,
        mode: Mode,
        stored: Stored,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![cx.observe_in(&app, window, |this, _, window, cx| {
            this.follow(window, cx);
            cx.notify();
        })];
        let mut this = Self {
            app,
            home,
            mode,
            way: String::new(),
            ssh: None,
            plugs: HashMap::new(),
            carry: Carry::default(),
            stored,
            _subscriptions: subscriptions,
        };
        if let Mode::Edit(id) = &this.mode {
            let host = this.app.read(cx).ssh_host(&this.home, id);
            this.way = host
                .and_then(|host| host.connect)
                .map_or_else(String::new, |one| one.kind());
        }
        this.ensure(window, cx);
        this
    }

    /// 选着的连接方式的表单还没有的，建一张。
    fn ensure(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (app, home, mode) = (self.app.clone(), self.home.clone(), self.mode.clone());
        if self.way.is_empty() {
            if self.ssh.is_some() {
                return;
            }
            let form = cx.new(|cx| HostForm::for_ssh(app, home, mode, window, cx));
            self._subscriptions.extend([
                cx.observe(&form, |_, _, cx| cx.notify()),
                cx.subscribe(&form, |_, _, event: &HostFormEvent, cx| {
                    cx.emit(match event {
                        HostFormEvent::Close => FormEvent::Close,
                        HostFormEvent::Kept(id) => FormEvent::Kept(id.clone()),
                    })
                }),
            ]);
            self.ssh = Some(form);
            return;
        }
        if self.plugs.contains_key(&self.way) {
            return;
        }
        let stored = self.stored.clone();
        let Some(form) = PlugForm::open(&app, &home, mode, &self.way, stored, window, cx) else {
            return;
        };
        self._subscriptions.extend([
            cx.observe(&form, |_, _, cx| cx.notify()),
            cx.subscribe(&form, |_, _, event: &PlugEvent, cx| {
                cx.emit(match event {
                    PlugEvent::Close => FormEvent::Close,
                    PlugEvent::Kept(id) => FormEvent::Kept(id.clone()),
                    PlugEvent::Open(id) => FormEvent::Open(id.clone()),
                    PlugEvent::Try(id, look) => FormEvent::Try(id.clone(), *look),
                    PlugEvent::Saved => FormEvent::Saved,
                })
            }),
        ]);
        self.plugs.insert(self.way.clone(), form);
    }

    /// 插件停用了：添加的回到 SSH；改的那台由外面盖住，启用了接着改。
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.mode {
            Mode::Edit(_) => self.ensure(window, cx),
            Mode::Add if !self.ways(cx).iter().any(|way| way.id == self.way) => {
                self.pick("", window, cx)
            }
            Mode::Add => {}
        }
    }

    /// 能选的连接方式。
    fn ways(&self, cx: &App) -> Vec<RemoteWay> {
        let machine = self.app.read(cx).ssh_machine(&self.home);
        remote::ways(&machine.unwrap_or_default())
    }

    /// 选着的插件的连接方式的表单。
    fn plug(&self) -> Option<&Entity<PlugForm>> {
        self.plugs.get(&self.way)
    }

    /// 改选连接方式：连到一半的不留，填着的带过去。
    fn pick(&mut self, way: &str, window: &mut Window, cx: &mut Context<Self>) {
        if way == self.way {
            return;
        }
        let was = std::mem::take(&mut self.carry);
        let carry = match (self.way.is_empty(), &self.ssh, self.plug()) {
            (true, Some(form), _) => form.update(cx, |form, cx| {
                form.discard(cx);
                form.carry(cx)
            }),
            (false, _, Some(form)) => form.update(cx, |form, cx| {
                form.discard(cx);
                form.carry(was, cx)
            }),
            _ => was,
        };
        self.carry = carry.clone();
        self.way = way.to_string();
        self.ensure(window, cx);
        match (self.way.is_empty(), &self.ssh, self.plug()) {
            (true, Some(form), _) => form.update(cx, |form, cx| form.set_carry(carry, window, cx)),
            (false, _, Some(form)) => form.update(cx, |form, cx| form.set_carry(carry, window, cx)),
            _ => {}
        }
        self.focus_first(window, cx);
        cx.notify();
    }

    pub(super) fn focus_first(&self, window: &mut Window, cx: &mut App) {
        match (self.way.is_empty(), &self.ssh, self.plug()) {
            (true, Some(form), _) => form.update(cx, |form, cx| form.focus_address(window, cx)),
            (false, _, Some(form)) => form.update(cx, |form, cx| form.focus_first(window, cx)),
            _ => {}
        }
    }

    /// 添加时先放进分组 `group`（主机页左边选着的）。
    pub(super) fn set_group(&self, group: String, window: &mut Window, cx: &mut App) {
        if let Some(form) = &self.ssh {
            form.update(cx, |form, cx| form.set_ssh_group(Some(group), window, cx));
        }
    }

    /// 「返回」：添加到一半的不留（连上了的留着）。点左边的分组离开表单也走这里。
    pub(super) fn back(&mut self, cx: &mut Context<Self>) {
        match (&self.mode, self.way.is_empty(), &self.ssh, self.plug()) {
            (Mode::Add, true, Some(form), _) => form.update(cx, |form, cx| form.close(cx)),
            (Mode::Add, false, _, Some(form)) => form.update(cx, |form, cx| form.close(cx)),
            _ => cx.emit(FormEvent::Close),
        }
    }

    /// 改的那台用的插件缺了：它的 id。
    pub(super) fn lacking(&self, cx: &App) -> Option<String> {
        let Mode::Edit(id) = &self.mode else {
            return None;
        };
        let app = self.app.read(cx);
        let host = app.ssh_host(&self.home, id)?;
        (!app.ssh_way(&self.home, &host).missing.is_empty()).then(|| id.clone())
    }

    /// 改的那台存着的密码；添加时没有。
    pub(super) fn editing(&self) -> Option<&str> {
        match &self.mode {
            Mode::Edit(id) => Some(id),
            Mode::Add => None,
        }
    }

    pub(super) fn restock(&mut self, stored: Stored, window: &mut Window, cx: &mut Context<Self>) {
        self.stored = stored;
        for form in self.plugs.values() {
            let stored = self.stored.clone();
            form.update(cx, |form, cx| form.restock(stored, window, cx));
        }
    }

    /// 正试着打开它的文件、网页的那台。
    pub(super) fn trying(&self, cx: &App) -> Option<String> {
        self.plug()?.read(cx).trying().map(str::to_string)
    }

    pub(super) fn heard(&mut self, trial: Trial, cx: &mut Context<Self>) {
        if let Some(form) = self.plug() {
            form.update(cx, |form, cx| form.heard(trial, cx));
        }
    }

    /// 最上面选连接方式的一排；只有 SSH 的不列。`fixed`：连上了，不能再改选。
    fn render_ways(&self, fixed: bool, cx: &mut Context<Self>) -> Option<Div> {
        if self.mode != Mode::Add {
            return None;
        }
        let ways = self.ways(cx);
        if ways.len() < 2 {
            return None;
        }
        let theme = cx.theme();
        let (primary, muted, hover) = (theme.primary, theme.muted_foreground, theme.list_hover);
        let (line, fg) = (ui::tones(cx).line_strong, theme.foreground);
        let list = ways.into_iter().enumerate().map(|(at, way)| {
            let on = way.id == self.way;
            let still = fixed && !on;
            let color = if on { primary } else { muted };
            let icon = match way.id.is_empty() {
                true => Icon::new(IconName::Server)
                    .size(px(14.))
                    .text_color(color)
                    .into_any_element(),
                false => ui::plugin_mark(&way.icon, 14., color),
            };
            h_flex()
                .id(("remote-way", at))
                .test_support()
                .aria_label(way.name.clone())
                .h(px(30.))
                .pl(px(9.))
                .pr(px(11.))
                .gap(px(7.))
                .rounded(px(7.))
                .border_1()
                .text_size(ui::text_px(13.))
                .map(|chip| match on {
                    true => chip
                        .border_color(primary)
                        .text_color(primary)
                        .bg(primary.opacity(0.08)),
                    false => chip.border_color(line).text_color(fg),
                })
                .when(still, |chip| chip.opacity(0.45))
                .when(!still && !on, |chip| {
                    let id = way.id.clone();
                    chip.cursor_pointer().hover(|s| s.bg(hover)).on_click(
                        cx.listener(move |this, _, window, cx| this.pick(&id, window, cx)),
                    )
                })
                .child(icon)
                .child(way.name)
        });
        let list = h_flex().flex_wrap().gap(px(6.)).children(list);
        Some(field(trc("字段", "连接方式"), None, list, cx))
    }

    /// SSH 的连接路径。`done` 是已经登录上几台（跳板机在前），None 是还没开始；`all` 是都连上了。
    fn ssh_chain(&self, outline: &Outline, done: Option<u32>, all: bool, cx: &App) -> Div {
        let home = self.app.read(cx).machine_name(&self.home);
        let mut stops: Vec<(SharedString, SharedString, Stop)> = Vec::new();
        let started = done.is_some() || all;
        let origin = match started {
            true => Stop::Done,
            false => Stop::Idle,
        };
        // 别的主机的窗口：这台电脑先连到那台，再由那台发起
        if self.home != LOCAL {
            stops.push((tr("本机").into(), SharedString::default(), origin));
        }
        stops.push((home, tr("发起连接").into(), origin));
        // 经的那台：开了 TCP 才登录第一台，和发起的那台一起算
        if let Some((name, note)) = &outline.via {
            stops.push((name.clone(), note.clone(), origin));
        }
        let done = done.unwrap_or(0) as usize;
        let state = |at: usize| match (all, started) {
            (true, _) => Stop::Done,
            (false, true) if at < done => Stop::Done,
            (false, true) if at == done => Stop::Now,
            _ => Stop::Idle,
        };
        for (at, jump) in outline.jumps.iter().enumerate() {
            stops.push((jump.clone(), tr("跳板机").into(), state(at)));
        }
        let target = match outline.name.is_empty() {
            true => tr("目标主机").into(),
            false => outline.name.clone(),
        };
        stops.push((target, outline.address.clone(), state(outline.jumps.len())));
        chain(stops, cx)
    }

    /// 连上以后、改已有的主机时的去处。
    fn open_buttons(&self, form: &Entity<HostForm>, id: &str, cx: &mut Context<Self>) -> Div {
        let term = id.to_string();
        // 终端按存着的设置连：表单改了没存时打开的不是表单里的，先存
        let dirty = form.read(cx).dirty(cx);
        let terminal = Button::new("form-terminal")
            .primary()
            .label(tr("打开终端"))
            .disabled(dirty)
            .when(dirty, |button| button.tooltip(tr("请先保存修改")))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(FormEvent::Open(term.clone()))));
        h_flex().flex_wrap().gap(px(8.)).pt(px(6.)).child(terminal)
    }

    /// SSH 的表单右边的卡片里的内容。
    fn render_ssh(
        &self,
        form: &Entity<HostForm>,
        step: Step,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let (muted, success, danger) = (theme.muted_foreground, theme.success, theme.danger);
        let (outline, id) = {
            let form = form.read(cx);
            let id = match &self.mode {
                Mode::Edit(id) => id.clone(),
                Mode::Add => form.added().cloned().unwrap_or_default(),
            };
            (form.outline(cx), id)
        };
        let app = self.app.read(cx);
        let home = app.machine_name(&self.home);
        match step {
            // 改已有的：连接路径、上次连接的时刻
            Step::Form if self.mode != Mode::Add => {
                let last = last_text(app, &self.home, &id);
                vec![
                    title(tr("连接路径")).into_any_element(),
                    self.ssh_chain(&outline, None, false, cx).into_any_element(),
                    hint(last, cx).into_any_element(),
                    self.open_buttons(form, &id, cx).into_any_element(),
                ]
            }
            // 添加：连接路径，和 SSH 主机是做什么用的（和左上角主机菜单里添加的主机分清）
            Step::Form => {
                let saved = tf!("主机、密钥和密码保存在 {home}。", home = home.as_ref());
                let more = tr("要使用会话、Git、文件，请在主机菜单中添加主机。");
                let kind = title(trc("类型", "SSH 主机")).pt(px(6.));
                vec![
                    title(tr("连接路径")).into_any_element(),
                    self.ssh_chain(&outline, None, false, cx).into_any_element(),
                    hint(saved, cx).into_any_element(),
                    kind.into_any_element(),
                    about(tr("用途"), tr("终端、文件传输、端口转发"), cx).into_any_element(),
                    about(tr("常驻进程"), tr("不安装"), cx).into_any_element(),
                    hint(more, cx).into_any_element(),
                ]
            }
            Step::Connecting(text) => {
                let name = tf!("正在连接 {name}…", name = outline.address.as_ref());
                let stage = Some(outline.stage.unwrap_or(0));
                vec![
                    head(Spinner::new().small().into_any_element(), name).into_any_element(),
                    (div().text_sm().text_color(muted).child(text)).into_any_element(),
                    self.ssh_chain(&outline, stage, false, cx)
                        .into_any_element(),
                ]
            }
            Step::Failed(err, _) => vec![
                head(dot(danger), tr("连接失败")).into_any_element(),
                (div().text_sm().whitespace_normal().child(err)).into_any_element(),
                self.ssh_chain(&outline, None, false, cx).into_any_element(),
            ],
            Step::Ready(_) => vec![
                head(dot(success), tr("已连接")).into_any_element(),
                self.ssh_chain(&outline, None, true, cx).into_any_element(),
                self.open_buttons(form, &id, cx).into_any_element(),
            ],
        }
    }
}

impl Render for FormPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (mut heading, mut card, mut left) = (SharedString::default(), Vec::new(), None);
        let mut fixed = false;
        match (self.way.is_empty(), self.ssh.clone(), self.plug().cloned()) {
            (true, Some(form), _) => {
                let step = form.read(cx).step(cx);
                fixed = matches!(step, Step::Ready(_));
                if let Some(id) = self.editing() {
                    let host = self.app.read(cx).ssh_host(&self.home, id);
                    heading = host.map(|host| host.name.into()).unwrap_or_default();
                }
                card = self.render_ssh(&form, step, cx);
                left = Some(form.into_any_element());
            }
            (false, _, Some(form)) => {
                heading = form.read(cx).title();
                card = form.update(cx, |form, cx| form.render_card(cx));
                left = Some(form.into_any_element());
            }
            _ => {}
        }
        if self.mode == Mode::Add {
            heading = tr("添加主机").into();
        }
        let theme = cx.theme();
        let (border, panel, background) = (theme.border, theme.sidebar, theme.background);
        let card = v_flex()
            .flex_1()
            .min_w(px(280.))
            // 卡片和左边第一格的输入框顶上对齐（上面是那一格的标题）
            .pt(px(25.))
            .child(
                v_flex()
                    .id("remote-form-card")
                    .gap(px(10.))
                    .p(px(18.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(border)
                    .bg(panel)
                    .children(card),
            );
        let left = v_flex()
            .w(px(FORM_WIDTH))
            .flex_none()
            .gap(px(14.))
            .children(self.render_ways(fixed, cx))
            .children(left);
        div()
            .id("ssh-host-form")
            .size_full()
            .overflow_y_scroll()
            .bg(background)
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(1040.))
                    .mx_auto()
                    .px(px(40.))
                    .py(px(28.))
                    .gap(px(14.))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            // 按钮自己有内边距：往左挪一点，箭头和下面各格的标题对齐
                            .ml(px(-8.))
                            .child(
                                Button::new("form-back")
                                    .ghost()
                                    .small()
                                    .icon(ui::icon(IconName::ArrowLeft))
                                    .tooltip(tr("返回"))
                                    .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_xl()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(heading),
                            ),
                    )
                    .child(h_flex().items_start().gap(px(34.)).child(left).child(card)),
            )
    }
}
