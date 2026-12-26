//! 主机页「常驻进程」一栏里的「Windows 密码」（原型见 `docs/design/windows-password/`）：主机无人登录时，
//! 常驻进程用它读取凭据管理器。密码交给主机的任务计划程序保存，Kuai 不存（见 kuaid 的 `logon`）。
//!
//! 一行：状态（未设置、已保存、已失效）和按钮；点「设置…」「更改…」弹对话框输入密码，「清除」先确认。
//! 本机的常驻进程没提权时保存会弹 UAC（见 [`AppState::set_logon`]）。

use fr_core::i18n::tr;
use fr_core::protocol::{Logon, LogonState};
use fr_ui::app_state::AppState;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 「Windows 密码」这一行。`busy`：常驻进程正在重启，按钮先不让点。
pub(crate) fn row(app: &Entity<AppState>, key: &str, logon: &Logon, busy: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let (muted, border, success, warning) = (
        theme.muted_foreground,
        theme.border,
        theme.success,
        theme.warning,
    );
    let dot = |color: Hsla| div().flex_none().size(px(7.)).rounded_full().bg(color);
    let state = match logon.state {
        LogonState::None => h_flex().text_xs().text_color(muted).child(tr("未设置")),
        LogonState::Saved => h_flex()
            .gap(px(6.))
            .text_xs()
            .text_color(success)
            .child(dot(success))
            .child(tr("已保存")),
        LogonState::Invalid => h_flex()
            .gap(px(6.))
            .text_xs()
            .text_color(warning)
            .child(dot(warning))
            .child(tr("已失效")),
    };
    let edit = {
        let (app, key, account) = (app.clone(), key.to_string(), logon.account.clone());
        let label = match logon.state {
            LogonState::None => tr("设置…"),
            _ => tr("更改…"),
        };
        Button::new("logon-edit")
            .secondary()
            .small()
            .label(label)
            .disabled(busy)
            .on_click(move |_, window, cx| {
                LogonDialog::open(app.clone(), &key, &account, window, cx);
            })
    };
    let clear = (logon.state != LogonState::None).then(|| {
        let (app, key) = (app.clone(), key.to_string());
        Button::new("logon-clear")
            .secondary()
            .small()
            .label(tr("清除"))
            .disabled(busy)
            .on_click(move |_, window, cx| {
                let (app, key) = (app.clone(), key.clone());
                fr_ui::ui::confirm(
                    tr("清除 Windows 密码？").to_string(),
                    tr("主机无人登录时，常驻进程将无法读取凭据管理器。").to_string(),
                    tr("清除"),
                    true,
                    window,
                    cx,
                    move |cx| {
                        let done = app.update(cx, |app, cx| app.set_logon(&key, None, cx));
                        let app = app.clone();
                        cx.spawn(async move |cx| {
                            if let Err(err) = done.await {
                                let text = fr_core::tf!(
                                    "无法清除 Windows 密码：{err}",
                                    err = format!("{err:#}")
                                );
                                app.update(cx, |_, cx| {
                                    cx.emit(fr_ui::mapping::Notice::Error(text.into()))
                                });
                            }
                        })
                        .detach();
                    },
                );
            })
    });
    v_flex()
        .gap(px(8.))
        .px(px(14.))
        .py(px(10.))
        .border_t_1()
        .border_color(border)
        .child(
            h_flex()
                .gap(px(12.))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(tr("Windows 密码")),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .whitespace_normal()
                                .child(tr(
                                    "无人登录时，常驻进程用此密码读取凭据管理器（例如 Antigravity CLI 的登录）。由任务计划程序保存。",
                                )),
                        ),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .gap(px(8.))
                        .child(state)
                        .child(edit)
                        .children(clear),
                ),
        )
        .when(logon.state == LogonState::Invalid, |this| {
            this.child(super::daemon::warning_note(
                tr("无人登录时无法读取凭据管理器。请重新设置密码。"),
                warning,
            ))
        })
}

/// 「设置 Windows 密码」对话框。
struct LogonDialog {
    app: Entity<AppState>,
    key: String,
    account: SharedString,
    input: Entity<InputState>,
    saving: bool,
    problem: Option<SharedString>,
    _subscription: Subscription,
}

impl LogonDialog {
    fn open(app: Entity<AppState>, key: &str, account: &str, window: &mut Window, cx: &mut App) {
        let input = cx.new(|cx| InputState::new(window, cx).masked(true));
        let view = cx.new(|cx| {
            let subscription = cx.subscribe_in(
                &input,
                window,
                |this: &mut Self, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.save(window, cx),
                    InputEvent::Change if this.problem.is_some() => {
                        this.problem = None;
                        cx.notify();
                    }
                    _ => {}
                },
            );
            LogonDialog {
                app,
                key: key.to_string(),
                account: account.to_string().into(),
                input: input.clone(),
                saving: false,
                problem: None,
                _subscription: subscription,
            }
        });
        let first_build = std::cell::Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            // 对话框打开的那一刻焦点会被它拿走，打开后再放到输入框
            if first_build.replace(false) {
                input.update(cx, |state, cx| state.focus(window, cx));
            }
            dialog
                .title(tr("设置 Windows 密码"))
                .w(px(440.))
                .child(view.clone())
        });
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let password = self.input.read(cx).value().to_string();
        if password.is_empty() {
            self.problem = Some(tr("请输入密码").into());
            cx.notify();
            return;
        }
        self.saving = true;
        self.problem = None;
        cx.notify();
        let done = (self.app).update(cx, |app, cx| app.set_logon(&self.key, Some(password), cx));
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match result {
                    Ok(()) => window.close_dialog(cx),
                    Err(err) => this.problem = Some(format!("{err:#}").into()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for LogonDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
        let label = |text: &'static str| div().text_xs().text_color(muted).child(text);
        v_flex()
            .gap(px(6.))
            .child(label(tr("账户")))
            .child(
                div()
                    .text_sm()
                    .font_family(fr_ui::fonts::mono())
                    .child(self.account.clone()),
            )
            .child(div().h(px(4.)))
            .child(label(tr("密码")))
            .child(Input::new(&self.input).disabled(self.saving))
            .children(self.problem.clone().map(|problem| {
                div()
                    .text_sm()
                    .text_color(danger)
                    .whitespace_normal()
                    .child(problem)
            }))
            .child(
                h_flex()
                    .pt(px(10.))
                    .gap(px(8.))
                    .justify_end()
                    .child(
                        Button::new("logon-cancel")
                            .secondary()
                            .label(tr("取消"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("logon-save")
                            .primary()
                            .label(match self.saving {
                                true => tr("正在保存…"),
                                false => tr("保存"),
                            })
                            .disabled(self.saving)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}
