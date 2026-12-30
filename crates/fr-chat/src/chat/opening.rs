//! 正在开的对话：主机还没回话、会话还没有编号，先照对话页的样子摆出来——写的第一句话、「正在启动」、输入框。开成了
//! 换上真的（[`super::ChatView`]），位置都不动。

use fr_core::i18n::tr;
use fr_core::program::Program;
use fr_core::tf;
use fr_ui::ui::{self, Faces as _};
use fr_ui::{fonts, marks};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::attach::Shot;
use super::find::LIST_TOP;
use super::render::{COLUMN, bubble, thumb, thumbs};

pub fn page(agent: Program, text: &str, shots: &[Shot], cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let column = |child: AnyElement| {
        (div().w_full().flex().justify_center().px(px(24.)))
            .child(div().w_full().max_w(px(COLUMN)).child(child))
    };
    let first = (!text.is_empty() || !shots.is_empty()).then(|| {
        let shots = (shots.iter().enumerate())
            .map(|(at, shot)| {
                let id = SharedString::from(format!("chat-img-first-{at}"));
                thumb(id, shot, cx).test_support().into_any_element()
            })
            .collect();
        column(
            (v_flex().w_full().items_end().gap(px(6.)))
                .children(thumbs(shots))
                .when(!text.is_empty(), |el| {
                    el.child(bubble(StyledText::new(text.to_string()), cx))
                })
                .into_any_element(),
        )
    });
    let starting = tf!("正在启动 {name}…", name = agent.label());
    let working = h_flex()
        .id("chat-opening")
        .test_support()
        .aria_label(starting.clone())
        .gap(px(10.))
        .min_h(px(26.))
        .text_size(fonts::chat_px(13.))
        .text_color(muted)
        .child(marks::sticks(18.))
        .child(starting);
    let field = v_flex()
        .w_full()
        .rounded(px(18.))
        .p(px(1.))
        .field_face(cx)
        .child(
            div()
                .px(px(26.))
                .pt(px(19.))
                .h(fonts::chat_px(73.))
                .text_size(fonts::chat_px(14.5))
                .text_color(ui::tones(cx).dim)
                .child(tr("输入消息 · @ 文件 · / 命令")),
        )
        .child(div().h(px(40.)));
    let page = v_flex()
        .flex_1()
        .min_h_0()
        .child(
            v_flex()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                // 头一行上面空出的、两行之间的，同真的那一页
                .pt(px(LIST_TOP + 16.))
                .gap(px(10.))
                .children(first)
                .child(column(working.into_any_element())),
        )
        .child(
            column(field.into_any_element())
                .flex_none()
                .pt(px(4.))
                .pb(px(14.)),
        );
    match fonts::chat_family() {
        Some(family) => page.font_family(family).into_any_element(),
        None => page.into_any_element(),
    }
}
