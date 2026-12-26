//! 折起来的过程下面的一行图：全部排在一行里，左右滑着看，默认停在最右（最新的）。滑到附近的才向主机取。

use std::collections::HashMap;
use std::ops::Range;

use fr_core::agent::Image as AgentImage;
use fr_core::i18n::tr;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::ChatView;
use super::render::{SHOT_MANY, fit};

/// 两张之间
const GAP: f32 = 6.;
/// 还不知道多大的图先占多宽
const BLANK: f32 = 140.;
/// 离看得见的地方这么近就取
const NEAR: f32 = 300.;
/// 悬停才出现的左右箭头
const GROUP: &str = "chat-strip";

/// 一行图滑到了哪。位置从右边算起：左边的图陆续取回来、变宽了，看着的不动。
#[derive(Default)]
pub(super) struct Strip {
    scroll: ScrollHandle,
    from_end: f32,
    /// 上一次画的时候：能看到多宽、最多能滑多远、放在了哪
    view: f32,
    max: f32,
    at: f32,
    /// 见过的图多大（像素）：没用着的图会从内存里清掉，宽度留着
    sizes: HashMap<String, (u32, u32)>,
}

/// 这一次怎么画。
#[derive(Debug, PartialEq)]
struct Placed {
    /// 从左边滑过去多远；还没量过时没有，停在最右
    at: Option<f32>,
    max: f32,
    /// 要取的那几张
    near: Range<usize>,
}

/// 宽 `widths` 的几张图，看得见 `view` 宽，离最右 `from_end`。
fn place(widths: &[f32], view: f32, from_end: f32) -> Placed {
    let total = widths.iter().sum::<f32>() + GAP * widths.len().saturating_sub(1) as f32;
    let known = view > 0.;
    let view = if known { view } else { 700. };
    let max = (total - view).max(0.);
    let at = (max - from_end).clamp(0., max);
    let (from, to) = (at - NEAR, at + view + NEAR);
    let mut left = 0.;
    let mut near = widths.len()..widths.len();
    for (i, width) in widths.iter().enumerate() {
        if left + width >= from && left <= to {
            near = near.start.min(i)..i + 1;
        }
        left += width + GAP;
    }
    Placed {
        at: known.then_some(at),
        max,
        near,
    }
}

impl Strip {
    /// 上一次画过以后用户滑了：记下现在离最右多远。
    fn follow(&mut self) {
        let (view, now) = (
            f32::from(self.scroll.bounds().size.width),
            -f32::from(self.scroll.offset().x),
        );
        // 刚量出宽度、窗口变宽变窄时，位置是被挤过去的
        if self.view > 0. && (view - self.view).abs() < 0.5 && (now - self.at).abs() > 0.5 {
            self.from_end = (self.max - now).max(0.);
        }
        self.view = view;
    }
}

impl ChatView {
    /// 一行图；`key` 是这一行的名字。
    pub(super) fn render_strip(
        &mut self,
        key: &str,
        images: &[AgentImage],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let strip = self.strips.entry(key.to_string()).or_default();
        strip.follow();
        let widths: Vec<f32> = (images.iter())
            .map(|image| match strip.sizes.get(&image.id) {
                Some((w, h)) => fit(*w, *h, SHOT_MANY.0, SHOT_MANY.1).0,
                None => BLANK,
            })
            .collect();
        let placed = place(&widths, strip.view, strip.from_end);
        // 没量过的先推到头，排的时候会收到最右
        strip.at = placed.at.unwrap_or(f32::MAX);
        strip.max = placed.max;
        (strip.scroll).set_offset(point(px(-placed.at.unwrap_or(1e6)), px(0.)));
        let scroll = strip.scroll.clone();
        let line = cx.theme().border;
        let thumbs: Vec<AnyElement> = (0..images.len())
            .map(|index| match placed.near.contains(&index) {
                true => {
                    let id = SharedString::from(format!("chat-shown-{key}-{index}"));
                    let shown = self.render_image(id, images, index, SHOT_MANY, cx);
                    if let Some((_, w, h)) = self.picture(&images[index], cx)
                        && let Some(strip) = self.strips.get_mut(key)
                    {
                        strip.sizes.insert(images[index].id.clone(), (w, h));
                    }
                    shown
                }
                false => div()
                    .flex_none()
                    .w(px(widths[index]))
                    .h(px(SHOT_MANY.1))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(line)
                    .into_any_element(),
            })
            .collect();
        let side = |forward: bool, cx: &mut Context<Self>| {
            let theme = cx.theme();
            let (fg, muted) = (theme.foreground, theme.muted_foreground);
            let (icon, tip, id) = match forward {
                false => (IconName::ChevronLeft, tr("更早的图"), "back"),
                true => (IconName::ChevronRight, tr("更新的图"), "forward"),
            };
            let name = key.to_string();
            div()
                .id(SharedString::from(format!("chat-strip-{id}-{key}")))
                .absolute()
                .top(px((SHOT_MANY.1 - 30.) / 2.))
                .map(|el| match forward {
                    false => el.left(px(8.)),
                    true => el.right(px(8.)),
                })
                .size(px(30.))
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .shadow_md()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(muted)
                .hover(|s| s.text_color(fg))
                .invisible()
                .group_hover(GROUP, |s| s.visible())
                .occlude()
                .child(Icon::new(icon).size(px(16.)))
                .tooltip(move |window, cx| ui::tip(tip, window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(strip) = this.strips.get_mut(&name) {
                        strip.follow();
                        let step = strip.view * 0.8;
                        let to = match forward {
                            false => strip.from_end + step,
                            true => strip.from_end - step,
                        };
                        strip.from_end = to.clamp(0., strip.max);
                        cx.notify();
                    }
                }))
                .test_support()
                .into_any_element()
        };
        let at = placed.at.unwrap_or(placed.max);
        let back = (at > 1.).then(|| side(false, cx));
        let forward = (at < placed.max - 1.).then(|| side(true, cx));
        div()
            .id(SharedString::from(format!("chat-strip-{key}")))
            .group(GROUP)
            .relative()
            .w_full()
            .child(
                h_flex()
                    .id(SharedString::from(format!("chat-strip-row-{key}")))
                    .w_full()
                    .gap(px(GAP))
                    .rounded(px(8.))
                    .overflow_x_scroll()
                    // 竖着滚的是对话，不滑这一行
                    .restrict_scroll_to_axis()
                    .track_scroll(&scroll)
                    .children(thumbs),
            )
            .children(back)
            .children(forward)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{GAP, place};

    #[test]
    fn 默认停在最右_只取看得见的附近几张() {
        let widths = vec![200.; 16];
        let total = 16. * 200. + 15. * GAP;
        let placed = place(&widths, 800., 0.);
        assert_eq!(placed.at, Some(total - 800.));
        assert_eq!(placed.near, 10..16);
        // 滑到头：前面几张
        let placed = place(&widths, 800., placed.max);
        assert_eq!(placed.at, Some(0.));
        assert_eq!(placed.near, 0..6);
        // 滑过头的收回来
        assert_eq!(place(&widths, 800., 1e6).at, Some(0.));
    }

    #[test]
    fn 放得下就不滑_还没量过的停在最右() {
        let placed = place(&[100., 100.], 800., 0.);
        assert_eq!((placed.at, placed.max), (Some(0.), 0.));
        assert_eq!(placed.near, 0..2);
        let placed = place(&[200.; 16], 0., 0.);
        assert_eq!(placed.at, None);
        assert_eq!(placed.near.end, 16);
        assert!(placed.near.start > 0);
    }
}
