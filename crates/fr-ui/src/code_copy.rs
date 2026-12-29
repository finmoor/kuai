//! 排好的文字里的代码块：右上角一个复制按钮，不写语言（写了会压住代码）。

use fr_core::i18n::tr;
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// 复制 `text` 的按钮，点了变成勾。
pub fn button(id: &'static str, text: impl Into<SharedString>) -> Clipboard {
    Clipboard::new(id).value(text).tooltip(tr("复制"))
}

/// `face` 是代码块原来的样子。右边给按钮留出位置；列表里的代码块上面没有间距，这里补一点。
pub fn code_blocks(text: TextView, face: StyleRefinement) -> TextView {
    // 组件给按钮垫的是默认的代码底色，和 `face` 不一样时会露出一小块
    let ground = face.background.clone();
    text.style(TextViewStyle {
        code_block: face.mt(px(6.)).pr(px(44.)),
        ..TextViewStyle::default()
    })
    .code_block_actions(move |block, _, _| {
        let copy = button("copy", block.code());
        div()
            .rounded(px(7.))
            .when_some(ground.clone(), |el, ground| el.bg(ground))
            .child(copy)
    })
}
