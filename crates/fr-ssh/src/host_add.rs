//! 添加主机页（主机菜单里的「添加主机…」；原型见 `docs/design/host-pages/design-demos/
//! host-pages-v3.html`）。
//!
//! 左边是主机表单（[`HostForm`]，和「管理此主机 → 连接」是同一张），右边一张卡片：还没开始连时列
//! 主机要求，点了「连接」以后是连到哪一步了。连上了给两个去处（在这个窗口打开、在新窗口打开）；连
//! 不上写明原因，可以改了再连、「仍然保存」，取消就把它移除（连得上才算添加）。
//!
//! 第一次连接要确认的主机密钥指纹、要输入的密码照旧由连接时的对话框问（`prompt.rs`）。

use fr_core::i18n::tr;
use fr_core::tf;
use fr_ui::app_state::AppState;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::host_form::{HostForm, HostFormEvent, Mode, Step};

pub enum HostAddEvent {
    /// 连上了，要看这台：`fresh` 是在新窗口里看
    Open { id: String, fresh: bool },
    /// 不加了（没存，或者存了又移除了）、存下了但先不看：关掉这一页
    Close,
}

pub struct HostAdd {
    app: Entity<AppState>,
    form: Entity<HostForm>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<HostAddEvent> for HostAdd {}

impl HostAdd {
    pub fn new(app: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let form = cx.new(|cx| HostForm::new(app.clone(), Mode::Add, window, cx));
        let subscriptions = vec![
            cx.observe(&app, |_, _, cx| cx.notify()),
            cx.observe(&form, |_, _, cx| cx.notify()),
            cx.subscribe(&form, |_, _, event: &HostFormEvent, cx| match event {
                HostFormEvent::Close | HostFormEvent::Kept(_) => cx.emit(HostAddEvent::Close),
            }),
        ];
        Self {
            app,
            form,
            _subscriptions: subscriptions,
        }
    }

    pub fn focus_address(&self, window: &mut Window, cx: &mut App) {
        self.form
            .update(cx, |form, cx| form.focus_address(window, cx));
    }

    /// 关掉这一页（标签上的 ×、Ctrl+W）：连上了的留着，没连上的同「取消」。
    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.form.update(cx, |form, cx| form.close(cx));
    }

    /// 右边：还没开始连时列主机要求，开始以后是连接到哪一步了。
    fn render_progress(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, panel, success, danger) = (
            theme.muted_foreground,
            theme.border,
            theme.sidebar,
            theme.success,
            theme.danger,
        );
        let card = v_flex()
            .gap(px(10.))
            .p(px(18.))
            .rounded(px(10.))
            .border_1()
            .border_color(border)
            .bg(panel);
        let (step, id) = {
            let form = self.form.read(cx);
            (form.step(cx), form.added().cloned().unwrap_or_default())
        };
        let name = self.app.read(cx).machine_name(&id);
        let body = match step {
            Step::Form => {
                let row = |label: &'static str, value: &'static str| {
                    h_flex()
                        .gap(px(12.))
                        .text_sm()
                        .child(div().w(px(64.)).flex_none().text_color(muted).child(label))
                        .child(div().flex_1().min_w_0().child(value))
                };
                card.child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr("主机要求")),
                )
                .child(row(tr("系统"), tr("x86_64 的 Linux 或 Windows")))
                .child(row("Git", tr("2.31 及以上")))
                .child(row(tr("登录"), tr("SSH 密钥或密码")))
                .child(
                    div()
                        .pt(px(2.))
                        .text_xs()
                        .text_color(muted)
                        .whitespace_normal()
                        .child(tr(
                            "首次连接时核对主机密钥指纹，并在主机的 ~/.kuai/ 安装 kuaid，无需 root 权限。",
                        )),
                )
            }
            Step::Connecting(text) => card
                .child(
                    h_flex().gap(px(10.)).child(Spinner::new().small()).child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tf!("正在连接 {name}…", name = name.as_ref())),
                    ),
                )
                .child(div().text_sm().text_color(muted).child(text)),
            Step::Failed(err, retrying) => {
                let app = self.app.clone();
                card.child(
                    h_flex()
                        .gap(px(8.))
                        .child(div().size(px(8.)).rounded_full().bg(danger))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tf!("无法连接 {host}", host = name.as_ref())),
                        ),
                )
                .child(div().text_sm().whitespace_normal().child(err))
                .children(retrying.map(|text| div().text_sm().text_color(muted).child(text)))
                .child(
                    h_flex().child(
                        Button::new("add-diagnose")
                            .small()
                            .label(tr("诊断…"))
                            .on_click(move |_, window, cx| {
                                fr_ui::diagnose::Diagnose::open(app.clone(), &id, None, window, cx)
                            }),
                    ),
                )
            }
            Step::Ready(text) => {
                let (here, fresh) = (id.clone(), id);
                card.child(
                    h_flex()
                        .gap(px(8.))
                        .child(div().size(px(8.)).rounded_full().bg(success))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tf!("已连接 {name}", name = name.as_ref())),
                        ),
                )
                .child(div().text_sm().text_color(muted).child(text))
                .child(
                    h_flex()
                        .gap(px(8.))
                        .pt(px(6.))
                        .child(
                            Button::new("add-open")
                                .primary()
                                .label(tr("打开"))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(HostAddEvent::Open {
                                        id: here.clone(),
                                        fresh: false,
                                    })
                                })),
                        )
                        .child(
                            Button::new("add-open-fresh")
                                .label(tr("在新窗口打开"))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(HostAddEvent::Open {
                                        id: fresh.clone(),
                                        fresh: true,
                                    })
                                })),
                        ),
                )
            }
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

impl Render for HostAdd {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let progress = self.render_progress(cx);
        div()
            .id("host-add")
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
                        div()
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("添加主机")),
                    )
                    .child(
                        h_flex()
                            .items_start()
                            .gap(px(34.))
                            .child(self.form.clone())
                            .child(progress),
                    ),
            )
    }
}
