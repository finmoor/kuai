//! 查找条的样子和按键：在改动中搜索、文件的预览、两版预览的对比共用。
//!
//! 写「第几处 / 共几处」，Enter 下一处（输入框自己发事件，由用它的接）、Shift+Enter 上一处，可以区分
//! 大小写，Esc 关掉。

use fr_core::diff_find::count_text;
use fr_core::i18n::tr;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Escape, Input, InputState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 在查找条上做了什么。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FindAct {
    /// 往后（1）、往前（-1）一处
    Step(isize),
    /// 换要不要区分大小写
    Case,
    Close,
}

pub(super) struct FindLook<'a> {
    /// 各个按钮的标识以它开头
    pub(super) id: &'a str,
    pub(super) input: &'a Entity<InputState>,
    /// 找到几处，停在第几处
    pub(super) hits: usize,
    pub(super) pos: Option<usize>,
    pub(super) case: bool,
    /// 右边写的查找范围
    pub(super) scope: &'static str,
}

/// 往后、往前一处，到头绕回去；一处也没有的不动。
pub(super) fn stepped(pos: Option<usize>, count: usize, step: isize) -> Option<usize> {
    let count = count as isize;
    if count == 0 {
        return pos;
    }
    Some(match pos {
        Some(pos) => (pos as isize + step).rem_euclid(count) as usize,
        None if step < 0 => (count - 1) as usize,
        None => 0,
    })
}

pub(super) fn find_bar<V: 'static>(
    look: FindLook,
    act: impl Fn(&mut V, FindAct, &mut Window, &mut Context<V>) + Clone + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    let theme = cx.theme();
    let (border, muted) = (theme.border, theme.muted_foreground);
    let typed = !look.input.read(cx).value().is_empty();
    let any = look.hits > 0;
    let id = |part: &str| ElementId::Name(format!("{}-{part}", look.id).into());
    let button = |part: &str, icon: IconName, tip: &'static str| {
        Button::new(id(part))
            .xsmall()
            .ghost()
            .icon(ui::icon(icon))
            .tooltip(tip)
    };
    let view = cx.entity().downgrade();
    let on = |what: FindAct| {
        let (act, view) = (act.clone(), view.clone());
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| act(this, what, window, cx)).ok();
        }
    };
    let (keys, escape) = (act.clone(), act.clone());
    h_flex()
        .h(px(34.))
        .flex_none()
        .pl(px(10.))
        .pr(px(8.))
        .gap(px(4.))
        .border_b_1()
        .border_color(border)
        // 在输入框收到之前先拦下来
        .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
            let key = &event.keystroke;
            match key.key.as_str() {
                "escape" => keys(this, FindAct::Close, window, cx),
                "enter" if key.modifiers.shift => keys(this, FindAct::Step(-1), window, cx),
                _ => return,
            }
            cx.stop_propagation();
        }))
        .on_action(
            cx.listener(move |this, _: &Escape, window, cx| {
                escape(this, FindAct::Close, window, cx)
            }),
        )
        .child(
            div().w(px(260.)).flex_shrink(1.).min_w(px(120.)).child(
                Input::new(look.input)
                    .small()
                    .cleanable(true)
                    .aria_label(tr("查找"))
                    .prefix(ui::icon(IconName::Search).text_color(muted)),
            ),
        )
        .child(
            div()
                .id(id("count"))
                .test_support()
                .flex_none()
                .min_w(px(52.))
                .px(px(6.))
                .text_xs()
                .text_color(muted)
                .child(count_text(look.hits, look.pos, typed)),
        )
        .child(
            button("prev", IconName::ChevronUp, tr("上一处（Shift+Enter）"))
                .disabled(!any)
                .on_click(on(FindAct::Step(-1))),
        )
        .child(
            button("next", IconName::ChevronDown, tr("下一处（Enter）"))
                .disabled(!any)
                .on_click(on(FindAct::Step(1))),
        )
        .child(
            button("case", IconName::CaseSensitive, tr("区分大小写"))
                .selected(look.case)
                .on_click(on(FindAct::Case)),
        )
        .child(
            ui::clipped(id("scope"), look.scope)
                .flex_1()
                .px(px(6.))
                .text_xs()
                .text_color(muted)
                .text_right(),
        )
        .child(button("close", IconName::X, tr("关闭（Esc）")).on_click(on(FindAct::Close)))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::stepped;

    #[test]
    fn 走到头绕回去() {
        assert_eq!(stepped(None, 3, 1), Some(0));
        assert_eq!(stepped(None, 3, -1), Some(2));
        assert_eq!(stepped(Some(2), 3, 1), Some(0));
        assert_eq!(stepped(Some(0), 3, -1), Some(2));
        assert_eq!(stepped(None, 0, 1), None);
    }
}
