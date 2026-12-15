//! SSH 页的添加、编辑主机页（原型见 `docs/design/ssh/design-demos/ssh-v5.html`）。
//!
//! 左边是主机表单（[`HostForm`]，多了分组、连接后运行、备注），右边一张卡片：连接路径（从哪台电脑
//! 发起、经过哪几台跳板机），点了「连接」以后是连到哪一步了。连上以后不自动跳走，卡片上给去处：
//! 打开终端。
//!
//! 这里加的是 SSH 主机，只用 SSH、不装常驻进程；要切换过去用会话、Git、文件的主机从左上角的主机
//! 菜单添加，那是另一张表（见 `super::data`）。卡片上写明这一点。

use fr_core::i18n::{tr, trc};
use fr_core::tf;
use fr_ui::app_state::AppState;
use fr_ui::machines::LOCAL;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::host_form::{HostForm, HostFormEvent, Mode, Outline, Step};

pub(super) enum FormEvent {
    /// 不加了、存下了但先不看、改完了：回主机页
    Close,
    /// 打开这台主机的终端
    Terminal(String),
}

/// 连接路径上的一台走到哪了。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    Idle,
    Now,
    Done,
}

pub(super) struct FormPage {
    app: Entity<AppState>,
    home: String,
    mode: Mode,
    form: Entity<HostForm>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<FormEvent> for FormPage {}

impl FormPage {
    pub(super) fn new(
        app: Entity<AppState>,
        home: String,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let form =
            cx.new(|cx| HostForm::for_ssh(app.clone(), home.clone(), mode.clone(), window, cx));
        let subscriptions = vec![
            cx.observe(&app, |_, _, cx| cx.notify()),
            cx.observe(&form, |_, _, cx| cx.notify()),
            cx.subscribe(&form, |_, _, event: &HostFormEvent, cx| match event {
                HostFormEvent::Close => cx.emit(FormEvent::Close),
            }),
        ];
        Self {
            app,
            home,
            mode,
            form,
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn focus_address(&self, window: &mut Window, cx: &mut App) {
        self.form
            .update(cx, |form, cx| form.focus_address(window, cx));
    }

    /// 添加时先放进分组 `group`（主机页左边选着的）。
    pub(super) fn set_group(&self, group: String, window: &mut Window, cx: &mut App) {
        self.form
            .update(cx, |form, cx| form.set_ssh_group(Some(group), window, cx));
    }

    /// 「返回」：添加到一半的不留（连上了的留着）。点左边的分组离开表单也走这里。
    pub(super) fn back(&mut self, cx: &mut Context<Self>) {
        match self.mode {
            Mode::Add => self.form.update(cx, |form, cx| form.close(cx)),
            Mode::Edit(_) => cx.emit(FormEvent::Close),
        }
    }

    /// 连接路径：从发起连接的电脑到目标，一台一行。`done` 是已经登录上几台（跳板机在前），None 是
    /// 还没开始；`all` 是都连上了。
    fn chain(&self, outline: &Outline, done: Option<u32>, all: bool, cx: &App) -> Div {
        let theme = cx.theme();
        let (muted, success, primary, border) = (
            theme.muted_foreground,
            theme.success,
            theme.primary,
            theme.border,
        );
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
        let last = stops.len() - 1;
        let mut column = v_flex();
        for (at, (name, note, stop)) in stops.into_iter().enumerate() {
            let mark = match stop {
                Stop::Now => Spinner::new().xsmall().into_any_element(),
                Stop::Done => div()
                    .size(px(8.))
                    .rounded_full()
                    .bg(success)
                    .into_any_element(),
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
    fn head(mark: AnyElement, text: impl Into<SharedString>) -> Div {
        h_flex()
            .gap(px(8.))
            .child(mark)
            .child(div().font_weight(FontWeight::SEMIBOLD).child(text.into()))
    }

    fn dot(color: Hsla) -> AnyElement {
        div()
            .size(px(8.))
            .rounded_full()
            .bg(color)
            .into_any_element()
    }

    /// 连上以后、改已有的主机时的去处。
    fn open_buttons(&self, id: &str, cx: &mut Context<Self>) -> Div {
        let term = id.to_string();
        // 终端按存着的设置连：表单改了没存时打开的不是表单里的，先存
        let dirty = self.form.read(cx).dirty(cx);
        let terminal = Button::new("form-terminal")
            .primary()
            .label(tr("打开终端"))
            .disabled(dirty)
            .when(dirty, |button| button.tooltip(tr("请先保存修改")))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(FormEvent::Terminal(term.clone()))));
        h_flex().flex_wrap().gap(px(8.)).pt(px(6.)).child(terminal)
    }

    /// 右边的卡片。
    fn render_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, panel, success, danger) = (
            theme.muted_foreground,
            theme.border,
            theme.sidebar,
            theme.success,
            theme.danger,
        );
        let title = |text: &'static str| div().font_weight(FontWeight::SEMIBOLD).child(text);
        let card = v_flex()
            .gap(px(10.))
            .p(px(18.))
            .rounded(px(10.))
            .border_1()
            .border_color(border)
            .bg(panel);
        let (step, outline, id) = {
            let form = self.form.read(cx);
            let id = match &self.mode {
                Mode::Edit(id) => id.clone(),
                Mode::Add => form.added().cloned().unwrap_or_default(),
            };
            (form.step(cx), form.outline(cx), id)
        };
        let app = self.app.read(cx);
        let home_name = app.machine_name(&self.home);
        let hint = |text: SharedString| {
            div()
                .text_xs()
                .text_color(muted)
                .whitespace_normal()
                .child(text)
        };
        let body = match step {
            // 改已有的：连接路径、上次连接的时刻
            Step::Form if matches!(self.mode, Mode::Edit(_)) => {
                let last: SharedString = match app.ssh_recent(&self.home, &id) {
                    Some(at) => {
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |d| d.as_secs());
                        tf!("上次连接 {when}", when = fr_core::task_text::ago(at, now)).into()
                    }
                    None => tr("从未连接").into(),
                };
                card.child(title(tr("连接路径")))
                    .child(self.chain(&outline, None, false, cx))
                    .child(hint(last))
                    .child(self.open_buttons(&id, cx))
            }
            // 添加：连接路径，和 SSH 主机是做什么用的（和左上角主机菜单里添加的主机分清）
            Step::Form => {
                let row = |label: &'static str, value: &'static str| {
                    h_flex()
                        .gap(px(12.))
                        .text_sm()
                        .child(div().w(px(64.)).flex_none().text_color(muted).child(label))
                        .child(div().flex_1().min_w_0().child(value))
                };
                card.child(title(tr("连接路径")))
                    .child(self.chain(&outline, None, false, cx))
                    .when(self.home != LOCAL, |card| {
                        card.child(hint(
                            tf!("主机、密钥和密码保存在 {home}。", home = home_name.as_ref())
                                .into(),
                        ))
                    })
                    .child(title(trc("类型", "SSH 主机")).pt(px(6.)))
                    .child(row(tr("用途"), tr("终端、文件传输、端口转发")))
                    .child(row(tr("常驻进程"), tr("不安装")))
                    .child(hint(
                        tr("要使用会话、Git、文件，请在主机菜单中添加主机。").into(),
                    ))
            }
            Step::Connecting(text) => card
                .child(Self::head(
                    Spinner::new().small().into_any_element(),
                    tf!("正在连接 {name}…", name = outline.address.as_ref()),
                ))
                .child(div().text_sm().text_color(muted).child(text))
                .child(self.chain(&outline, Some(outline.stage.unwrap_or(0)), false, cx)),
            Step::Failed(err, retrying) => card
                .child(Self::head(Self::dot(danger), tr("连接失败")))
                .child(div().text_sm().whitespace_normal().child(err))
                .children(retrying.map(|text| div().text_sm().text_color(muted).child(text)))
                .child(self.chain(&outline, None, false, cx)),
            Step::Ready(text) => card
                .child(Self::head(Self::dot(success), tr("已连接")))
                .when(!text.is_empty(), |card| card.child(hint(text)))
                .child(self.chain(&outline, None, true, cx))
                .child(self.open_buttons(&id, cx)),
        };
        v_flex()
            .flex_1()
            .min_w(px(280.))
            // 卡片和左边第一格的输入框顶上对齐（上面是那一格的标题）
            .pt(px(25.))
            .child(body)
            .into_any_element()
    }
}

impl Render for FormPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let card = self.render_card(cx);
        let title: SharedString = match &self.mode {
            Mode::Add => tr("添加 SSH 主机").into(),
            Mode::Edit(id) => {
                let host = self.app.read(cx).ssh_host(&self.home, id);
                host.map(|host| host.name.into()).unwrap_or_default()
            }
        };
        div()
            .id("ssh-host-form")
            .size_full()
            .overflow_y_scroll()
            .bg(cx.theme().background)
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
                                    .child(title),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_start()
                            .gap(px(34.))
                            .child(self.form.clone())
                            .child(card),
                    ),
            )
    }
}
