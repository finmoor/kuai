//! 输入框右下角的上下文用量：百分比和圆环，点开看用在了哪些地方（程序说得出明细时，见
//! [`fr_front::mods::context`]）、压缩对话。

use fr_core::i18n::tr;
use fr_core::tf;
use fr_front::mods::ContextRow;
use fr_ui::{fonts, presets, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::picker::Trigger;
use super::{ChatView, composer::USAGE_WARN, model, mods};

impl ChatView {
    /// 用了百分之几、画成什么颜色（平时是这一家的，快满了是琥珀色）。
    fn context_used(&self, cx: &App) -> Option<(u8, Hsla)> {
        let context = self.state.info.context?;
        let percent = (context.used as f64 * 100. / context.max.max(1) as f64)
            .round()
            .min(100.) as u8;
        let logo = self.state.info.agent.spec().logo.unwrap_or_default();
        let color = match percent >= USAGE_WARN {
            true => ui::tones(cx).wait_dot,
            false => presets::color(logo, None, cx),
        };
        (context.max > 0).then_some((percent, color))
    }

    pub(super) fn context_chip(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (percent, color) = self.context_used(cx)?;
        let ring = fr_ui::marks::rings(16., 7., &[Some((percent, color))], cx);
        let face = h_flex()
            .gap(px(7.))
            .child(format!("{percent}%"))
            .child(ring)
            .into_any_element();
        let said: SharedString = tf!("上下文 {n}%", n = percent).into();
        let view = cx.entity().downgrade();
        let shown = view.clone();
        Some(
            Popover::new("chat-ctx")
                .anchor(Anchor::BottomRight)
                .trigger(Trigger::new("chat-ctx-chip", face).muted().named(said))
                .on_open_change(move |open, _, cx| {
                    if *open {
                        view.update(cx, |this, cx| this.read_usage(cx)).ok();
                    }
                })
                .content(move |_, _, cx| {
                    let popover = cx.entity();
                    match shown.upgrade() {
                        Some(view) => card(&view, &popover, cx),
                        None => div().into_any_element(),
                    }
                })
                .into_any_element(),
        )
    }

    /// 读明细；读到之前画着上一次的。
    fn read_usage(&mut self, cx: &mut Context<Self>) {
        if !self.state.info.parts {
            self.usage = None;
            return cx.notify();
        }
        let call = self.conn.chat_context(&self.id.term);
        self.usage_task = Some(cx.spawn(async move |this, cx| {
            let usage = call.await;
            this.update(cx, |this, cx| {
                match usage {
                    Ok(usage) => this.usage = Some(fr_front::mods::context(&usage)),
                    // 总数还看得到，不单独说
                    Err(err) => log::info!("Could not read context breakdown: {err:#}"),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }
}

fn card(view: &Entity<ChatView>, popover: &Entity<PopoverState>, cx: &mut App) -> AnyElement {
    let this = view.read(cx);
    let (Some((percent, color)), Some(context)) = (this.context_used(cx), this.state.info.context)
    else {
        return div().into_any_element();
    };
    let usage = this.usage.clone().filter(|_| this.state.info.parts);
    let open = this.usage_open.clone();
    let compact = (this.state.caps.commands.iter())
        .any(|command| command.name == "compact" && !command.skill);
    let muted = cx.theme().muted_foreground;
    let track = ui::tones(cx).send;
    let part = |share: f32, color: Hsla| div().h_full().flex_none().w(relative(share)).bg(color);
    let (percent, total, strip) = match &usage {
        Some(usage) => (
            usage.percent,
            format!("{} / {}", usage.used, usage.max),
            (usage.rows.iter().filter(|row| row.used))
                .map(|row| part(row.part as f32 / 1000., mods::dot(&row.color, cx)))
                .collect(),
        ),
        None => (
            u32::from(percent),
            format!(
                "{} / {}",
                model::tokens_label(context.used),
                model::tokens_label(context.max)
            ),
            vec![part(f32::from(percent) / 100., color)],
        ),
    };
    let mut rows: Vec<AnyElement> = Vec::new();
    if let Some(usage) = &usage {
        let mut used = true;
        for (at, row) in usage.rows.iter().enumerate() {
            let gap = used && !row.used;
            used = row.used;
            rows.extend(lines(view, at, row, open.contains(&row.id), gap, cx));
        }
    }
    let wide = usage.is_some();
    v_flex()
        .id("chat-ctx-card")
        .test_support()
        .w(px(if wide { 330. } else { 230. }))
        .max_h(px(600.))
        .overflow_y_scroll()
        .p(px(6.))
        .text_size(fonts::chat_px(13.))
        .child(
            div()
                .mb(px(6.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(tr("上下文")),
        )
        .child(
            h_flex()
                .child(div().flex_1().child(tf!("已使用 {n}%", n = percent)))
                .child(div().text_color(muted).child(total)),
        )
        .child(
            h_flex()
                .h(px(5.))
                .mt(px(6.))
                .mb(px(if wide { 10. } else { 4. }))
                .gap(px(1.))
                .rounded_full()
                .overflow_hidden()
                .bg(track)
                .children(strip),
        )
        .children(rows)
        .when(compact, |el| {
            let (view, popover) = (view.clone(), popover.clone());
            el.child(
                Button::new("chat-compact")
                    .secondary()
                    .small()
                    .mt(px(8.))
                    .label(tr("压缩对话"))
                    .on_click(move |_, window, cx| {
                        popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                        view.update(cx, |this, cx| {
                            this.send_message("/compact".into(), Vec::new(), None, window, cx)
                        });
                    }),
            )
        })
        .into_any_element()
}

/// 明细的一项；有里面的能点开。`gap`：上面空一点（换了一组）。
fn lines(
    view: &Entity<ChatView>,
    at: usize,
    row: &ContextRow,
    open: bool,
    gap: bool,
    cx: &App,
) -> Vec<AnyElement> {
    let theme = cx.theme();
    let (muted, hover) = (theme.muted_foreground, theme.list_hover);
    let more = !row.more.is_empty();
    let line = h_flex()
        .id(("chat-ctx-row", at))
        .test_support()
        .aria_label(row.label.clone())
        .min_h(px(25.))
        .mx(px(-6.))
        .px(px(6.))
        .gap(px(10.))
        .rounded(px(6.))
        .when(gap, |el| el.mt(px(8.)))
        .child(
            div()
                .size(px(10.))
                .flex_none()
                .rounded(px(3.))
                .bg(mods::dot(&row.color, cx)),
        )
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap(px(3.))
                .text_color(muted)
                .child(div().min_w_0().truncate().child(row.label.clone()))
                .when(more, |el| {
                    el.child(ui::icon_small(match open {
                        true => IconName::ChevronDown,
                        false => IconName::ChevronRight,
                    }))
                }),
        )
        .child(
            div()
                .flex_none()
                .text_color(muted)
                .child(row.tokens.clone()),
        )
        .child(
            div()
                .w(px(48.))
                .flex_none()
                .text_right()
                .font_weight(FontWeight::MEDIUM)
                .child(row.share.clone()),
        )
        .when(more, |el| {
            let (view, id) = (view.clone(), row.id.clone());
            el.cursor_pointer()
                .hover(|s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    view.update(cx, |this, cx| {
                        if !this.usage_open.remove(&id) {
                            this.usage_open.insert(id.clone());
                        }
                        cx.notify();
                    });
                })
        });
    let mut all = vec![line.into_any_element()];
    if open {
        all.extend(row.more.iter().enumerate().map(|(n, one)| {
            h_flex()
                .min_h(px(23.))
                .pl(px(20.))
                .gap(px(10.))
                .text_size(fonts::chat_px(12.5))
                .text_color(muted)
                .child(
                    ui::clipped(
                        ElementId::Name(format!("chat-ctx-more-{at}-{n}").into()),
                        one.name.clone(),
                    )
                    .flex_1(),
                )
                .child(div().flex_none().child(one.tokens.clone()))
                .child(div().w(px(48.)).flex_none())
                .into_any_element()
        }));
    }
    all
}
