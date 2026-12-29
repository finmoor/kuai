//! 「复制到…」：把一个另装的插件复制到这台电脑连着的其他主机（见 [`fr_core::plugins::Plugins::copy_target`]）。
//! 复制过去是未确认的，每台那一行给「前往启用」。

use std::rc::Rc;
use std::sync::Arc;

use fr_channel::Connection;
use fr_core::i18n::tr;
use fr_core::plugins::method;
use fr_core::protocol::CAP_PLUGINS;
use fr_core::tf;
use fr_ui::app_state::AppState;
use fr_ui::machines::LOCAL;
use fr_ui::ui;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::json;

/// 一台主机现在怎么样。
#[derive(Clone, PartialEq, Eq)]
enum State {
    /// 正在问它装了哪些
    Checking,
    /// 不能选，写明原因（未连接、已经装了）
    Cannot(String),
    Can,
    Copying,
    Done,
    Failed(String),
}

struct Target {
    key: String,
    name: SharedString,
    conn: Option<Arc<Connection>>,
    state: State,
    checked: bool,
}

type Enable = Rc<dyn Fn(String, &mut Window, &mut App)>;

pub struct CopyDialog {
    /// 插件的名字
    plugin: String,
    from: Arc<Connection>,
    /// 插件所在的主机叫什么：写进复制过去的来源
    host: String,
    targets: Vec<Target>,
    /// 点过「复制」了：底部换成「完成」
    started: bool,
    /// 「前往启用」：到那台主机的插件页
    enable: Enable,
}

/// 打开对话框。`machine` 是插件所在的主机。
pub fn open(
    app: &Entity<AppState>,
    machine: &str,
    plugin: String,
    enable: impl Fn(String, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let state = app.read(cx);
    let Some(from) = state.live_conn(machine) else {
        return;
    };
    let host = match machine == LOCAL {
        true => fr_core::pair::computer_name(),
        false => state.machine_name(machine).to_string(),
    };
    let keys = std::iter::once(LOCAL.to_string())
        .chain(state.settings.servers().iter().map(|one| one.id.clone()));
    let targets = keys
        .filter(|key| key != machine)
        .map(|key| {
            let conn = state.live_conn(&key);
            Target {
                name: state.machine_name(&key),
                state: match &conn {
                    None => State::Cannot(tr("未连接").to_string()),
                    Some(conn) if !conn.can(CAP_PLUGINS) => {
                        State::Cannot(tr("对方的常驻进程版本过旧").to_string())
                    }
                    Some(_) => State::Checking,
                },
                conn,
                key,
                checked: false,
            }
        })
        .collect();
    let title = tf!("复制插件「{name}」到其他主机", name = plugin.as_str());
    let view = cx.new(|cx| {
        let mut view = CopyDialog {
            plugin,
            from,
            host,
            targets,
            started: false,
            enable: Rc::new(enable),
        };
        view.check(cx);
        view
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(title.clone())
            .w(px(480.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

impl CopyDialog {
    /// 问各台装没装同名的。
    fn check(&mut self, cx: &mut Context<Self>) {
        for (at, target) in self.targets.iter().enumerate() {
            let Some(conn) = target
                .conn
                .as_ref()
                .filter(|_| target.state == State::Checking)
            else {
                continue;
            };
            let ask = conn.plugins(method::LIST, json!({}));
            cx.spawn(async move |this, cx| {
                let got = ask.await;
                this.update(cx, |this, cx| {
                    this.targets[at].state = match got {
                        Ok(list) => {
                            let target = list.copy_target(&this.plugin);
                            match target.can {
                                true => State::Can,
                                false => State::Cannot(target.note),
                            }
                        }
                        Err(err) => State::Cannot(format!("{err:#}")),
                    };
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        for (at, target) in self.targets.iter_mut().enumerate() {
            if !target.checked || target.state != State::Can {
                continue;
            }
            let Some(conn) = target.conn.clone() else {
                continue;
            };
            self.started = true;
            target.state = State::Copying;
            let ask = self.from.plugin_copy(&self.host, &self.plugin, conn);
            let (name, host) = (self.plugin.clone(), target.name.clone());
            cx.spawn(async move |this, cx| {
                let got = ask.await;
                let failed = got.as_ref().err().map(|err| format!("{err:#}"));
                let told = this.update(cx, |this, cx| {
                    this.targets[at].state = match got {
                        Ok(_) => State::Done,
                        Err(err) => {
                            log::warn!("Could not copy plugin: {err:#}");
                            State::Failed(format!("{err:#}"))
                        }
                    };
                    cx.notify();
                });
                // 框已经关了：没成的弹提示
                if let (Err(_), Some(err)) = (told, failed) {
                    let text = tf!("复制插件「{name}」到「{host}」失败：{err}", name, host, err);
                    cx.update(|cx| {
                        fr_ui::hooks::front_window(cx, move |window, cx| {
                            window.push_notification(fr_ui::failure::from_text(&text), cx);
                        })
                    });
                }
            })
            .detach();
        }
        cx.notify();
    }

    fn copying(&self) -> bool {
        (self.targets.iter()).any(|one| one.state == State::Copying)
    }

    fn render_target(&self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, success, danger) = (theme.muted_foreground, theme.foreground, theme.danger);
        let target = &self.targets[at];
        let note = |text: String, color: Hsla| {
            ui::clipped(("plugin-copy-note", at), text)
                .text_xs()
                .text_color(color)
                .into_any_element()
        };
        let right: AnyElement = match &target.state {
            State::Checking => note(tr("正在检查…").to_string(), muted),
            State::Can => div().into_any_element(),
            State::Cannot(why) => note(why.clone(), muted),
            State::Copying => note(tr("正在复制…").to_string(), muted),
            State::Failed(err) => note(err.clone(), danger),
            State::Done => {
                let (enable, key) = (self.enable.clone(), target.key.clone());
                h_flex()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_xs()
                            .text_color(success)
                            .child(tr("已复制，尚未启用")),
                    )
                    .child(
                        Button::new(("plugin-copy-enable", at))
                            .link()
                            .xsmall()
                            .label(tr("前往启用"))
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                enable(key.clone(), window, cx);
                            }),
                    )
                    .into_any_element()
            }
        };
        let picks = target.state == State::Can && !self.started;
        h_flex()
            .min_h(px(32.))
            .gap(px(12.))
            .child(
                div().flex_1().min_w_0().child(
                    Checkbox::new(("plugin-copy-host", at))
                        .label(target.name.clone())
                        .checked(target.checked)
                        .disabled(!picks)
                        .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                            this.targets[at].checked = *checked;
                            cx.notify();
                        })),
                ),
            )
            .child(
                h_flex()
                    .max_w(relative(0.6))
                    .min_w_0()
                    .justify_end()
                    .child(right),
            )
            .into_any_element()
    }
}

impl Render for CopyDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let ready = (self.targets.iter()).any(|one| one.checked && one.state == State::Can);
        let rows: Vec<AnyElement> = (0..self.targets.len())
            .map(|at| self.render_target(at, cx))
            .collect();
        let buttons = match self.started {
            true => h_flex().child(
                Button::new("ok")
                    .primary()
                    .label(match self.copying() {
                        true => tr("正在复制…"),
                        false => tr("完成"),
                    })
                    .disabled(self.copying())
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            ),
            false => h_flex()
                .gap(px(8.))
                .child(
                    Button::new("cancel")
                        .secondary()
                        .label(tr("取消"))
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    Button::new("ok")
                        .primary()
                        .label(tr("复制"))
                        .disabled(!ready)
                        .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                ),
        };
        v_flex()
            .gap(px(10.))
            .text_sm()
            .child(
                v_flex()
                    .id("plugin-copy-hosts")
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .whitespace_normal()
                    .child(tr("复制后为「未确认」，在该主机上启用前不会运行。")),
            )
            .child(h_flex().justify_end().child(buttons))
    }
}
