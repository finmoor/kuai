//! 添加主机页的「加入码」：在新主机上输入它就能加入（见 [`fr_core::join`]）。打开就生成一个，离开时作废。

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fr_channel::Connection;
use fr_core::i18n::tr;
use fr_core::join::{StartAsk, Started};
use fr_core::protocol::method;
use fr_core::tf;
use fr_ui::app_state::AppState;
use fr_ui::machines::LOCAL;
use fr_ui::ui::{self, Faces as _};
use fr_ui::{lay, prefs};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::sync::Arc;

use crate::host_form::field;

const TICK: Duration = Duration::from_secs(1);

enum Phase {
    Making,
    Failed(SharedString),
    Ready(Started),
    /// 谁加入了
    Joined(SharedString),
}

pub struct JoinCode {
    app: Entity<AppState>,
    phase: Phase,
    /// 新主机不在同一网络时用的地址；改了重新生成
    public: Entity<InputState>,
    /// 生成时填着的
    used: String,
    copied: bool,
    _job: Task<()>,
    _typed: Subscription,
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs())
}

/// 作废，不等结果。
fn cancel(conn: Option<Arc<Connection>>, id: &str, cx: &App) {
    if let Some(conn) = conn {
        let call = conn.join_cancel(id);
        (cx.background_executor()
            .spawn(async move { drop(call.await) }))
        .detach();
    }
}

impl JoinCode {
    pub fn new(app: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filled = fr_ui::roll::view(&app, cx).map(|roll| roll.own.public);
        let public = cx.new(|cx| {
            let hint = tf!("例如 {example}", example = "example.com:2222");
            let mut state = InputState::new(window, cx).placeholder(hint);
            state.set_value(filled.unwrap_or_default(), window, cx);
            state
        });
        let typed = cx.subscribe(&public, |this, _, event: &InputEvent, cx| {
            let left = matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. });
            if left && this.public.read(cx).value().trim() != this.used {
                this.make(cx);
            }
        });
        cx.on_release(|this, cx| this.drop_code(cx)).detach();
        let mut this = Self {
            app,
            phase: Phase::Making,
            public,
            used: String::new(),
            copied: false,
            _job: Task::ready(()),
            _typed: typed,
        };
        this.make(cx);
        this
    }

    fn drop_code(&mut self, cx: &App) {
        if let Phase::Ready(code) = &self.phase {
            cancel(self.app.read(cx).live_conn(LOCAL), &code.id, cx);
        }
    }

    /// 生成一个，原来的作废；之后每秒看用了没有。
    fn make(&mut self, cx: &mut Context<Self>) {
        self.drop_code(cx);
        self.phase = Phase::Making;
        self.copied = false;
        self.used = self.public.read(cx).value().trim().to_string();
        cx.notify();
        let Some(conn) = self.app.read(cx).live_conn(LOCAL) else {
            self.phase = Phase::Failed(tr("主机未连接").into());
            return;
        };
        let ask = StartAsk {
            address: self.used.clone(),
        };
        let call = conn.host_act::<Started>(method::HOST_JOIN_START, &ask);
        self._job = cx.spawn(async move |this, cx| {
            let made = async {
                let mut code = call.await?;
                if let Some(elevate) = code.elevate.take()
                    && let Err(err) = fr_ui::elevate::run_for(&conn, elevate).await
                {
                    let _ = conn.join_cancel(&code.id).await;
                    return Err(err);
                }
                anyhow::Ok(code)
            };
            let made = made.await;
            let id = made.as_ref().map(|code| code.id.clone()).ok();
            let shown = this.update(cx, |this, cx| {
                this.phase = match made {
                    Ok(code) => Phase::Ready(code),
                    Err(err) => Phase::Failed(format!("{err:#}").into()),
                };
                cx.notify();
            });
            let Some(id) = id else {
                return;
            };
            if shown.is_err() {
                // 这会儿离开了：作废
                let _ = conn.join_cancel(&id).await;
                return;
            }
            loop {
                cx.background_executor().timer(TICK).await;
                let state = conn.join_state(&id).await;
                let go = this.update(cx, |this, cx| {
                    cx.notify();
                    match state {
                        Ok(state) if !state.name.is_empty() => {
                            this.phase = Phase::Joined(state.name.into());
                            false
                        }
                        // 过期了的留着，写已失效
                        Ok(state) => state.waiting,
                        // 断线的接着等
                        Err(_) => true,
                    }
                });
                if !go.unwrap_or(false) {
                    return;
                }
            }
        });
    }

    fn render_code(&self, code: &Started, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let left = code.expires.saturating_sub(now());
        let life: SharedString = match left {
            0 => tr("已失效").into(),
            _ => tf!(
                "{time} 后失效",
                time = format!("{}:{:02}", left / 60, left % 60)
            )
            .into(),
        };
        let (icon, copy) = match self.copied {
            true => (IconName::Check, tr("已复制")),
            false => (IconName::Copy, tr("复制")),
        };
        let text = code.text.clone();
        let big = h_flex()
            .w_full()
            .px(px(16.))
            .py(px(14.))
            .gap(px(14.))
            .rounded(px(11.))
            .field_face(cx)
            .child(
                div()
                    .id("join-code")
                    .test_support()
                    .aria_label(code.code.clone())
                    .font_family(fr_ui::fonts::mono())
                    .text_size(ui::text_px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(left == 0, |el| el.opacity(0.4))
                    .child(code.code.clone()),
            )
            .child(div().flex_1())
            .child(
                div()
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .child(life),
            );
        let buttons = h_flex()
            .gap(px(8.))
            .child(
                Button::new("join-copy")
                    .secondary()
                    .icon(icon)
                    .label(copy)
                    .disabled(left == 0)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        this.copied = true;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("join-again")
                    .ghost()
                    .label(tr("重新生成"))
                    .on_click(cx.listener(|this, _, _, cx| this.make(cx))),
            );
        let plain = |text: String| {
            div()
                .min_h(px(32.))
                .flex()
                .items_center()
                .text_size(ui::text_px(13.))
                .child(text)
        };
        v_flex()
            .gap(px(14.))
            .child(field(
                tr("加入码"),
                None,
                v_flex().gap(px(10.)).child(big).child(buttons),
                cx,
            ))
            .child(field(
                tr("主机地址"),
                None,
                plain(code.addresses.join(tr("、"))),
                cx,
            ))
            .child(field(tr("用户名"), None, plain(code.user.clone()), cx))
            .child(lay::form_row(
                Empty,
                lay::form_note(
                    tr("在新主机的「加入已有主机」中粘贴，或手动输入以上三项。"),
                    cx,
                ),
                cx,
            ))
    }
}

impl Render for JoinCode {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
        let body = match &self.phase {
            Phase::Making => div()
                .text_size(ui::text_px(13.))
                .text_color(muted)
                .child(tr("正在生成…")),
            Phase::Failed(err) => v_flex()
                .gap(px(10.))
                .child(
                    div()
                        .text_color(danger)
                        .whitespace_normal()
                        .child(err.clone()),
                )
                .child(
                    h_flex().child(
                        prefs::button("join-again", tr("重试"))
                            .on_click(cx.listener(|this, _, _, cx| this.make(cx))),
                    ),
                ),
            Phase::Ready(code) => self.render_code(&code.clone(), cx),
            Phase::Joined(name) => v_flex()
                .gap(px(12.))
                .child(
                    h_flex()
                        .id("join-done")
                        .test_support()
                        .aria_label(name.clone())
                        .gap(px(8.))
                        .child(Icon::new(IconName::CircleCheck).size(px(17.)))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tf!("{name} 已加入", name = name.as_ref())),
                        ),
                )
                .child(
                    h_flex().child(
                        prefs::button("join-again", tr("生成新的加入码"))
                            .on_click(cx.listener(|this, _, _, cx| this.make(cx))),
                    ),
                ),
        };
        let more = matches!(self.phase, Phase::Ready(_) | Phase::Failed(_));
        v_flex().w_full().gap(px(14.)).child(body).when(more, |el| {
            el.child(field(
                tr("公网地址"),
                Some(lay::form_note(tr("新主机不在同一网络时填写"), cx).into_any_element()),
                ui::input(&self.public, cx).aria_label(tr("公网地址")),
                cx,
            ))
        })
    }
}
