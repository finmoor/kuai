//! 点亮一处：搜索设置点了一条，到了那一页把那一行滚到看得见、闪一下。
//!
//! 一行画的时候照自己的名称来问（[`on`]），所以页上的各行都用 [`crate::prefs`]、[`crate::lay::form_row`] 画就行，
//! 自己画的要自己问。滚动的那一层放一个 [`keeper`]，没放的只闪不滚。

use std::time::Duration;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 闪多久。
const LASTS: Duration = Duration::from_millis(2200);
/// 页上的东西还在读时最多等多久。
const WAITS: Duration = Duration::from_secs(10);

struct Lit {
    /// 页上写的名称，去掉末尾的「…」
    name: String,
    serial: usize,
    /// 画出来过了
    seen: bool,
    /// 那一行在哪，等滚动的那一层来取
    row: Option<Bounds<Pixels>>,
}

impl Global for Lit {}

fn plain(name: &str) -> &str {
    name.trim_end_matches('…')
}

/// 点亮页上写着 `name` 的那一行；空的是都不点。
pub fn point(name: &str, cx: &mut App) {
    let serial = cx.try_global::<Lit>().map_or(0, |lit| lit.serial) + 1;
    cx.set_global(Lit {
        name: plain(name).to_string(),
        serial,
        seen: name.is_empty(),
        row: None,
    });
    if !name.is_empty() {
        put_out(serial, WAITS, cx);
    }
}

/// 过 `after` 还是它就熄掉；正闪着的等它闪完。
fn put_out(serial: usize, after: Duration, cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(after).await;
        cx.update(|cx| {
            let lit = cx.global_mut::<Lit>();
            if lit.serial == serial && (after == LASTS || !lit.seen) {
                lit.name.clear();
                lit.seen = true;
            }
        });
    })
    .detach();
}

/// 要点亮的就是 `name` 时，铺在那一行底下的一层。放在有大小的 `div` 里，排在头一个。
pub fn on(name: &str, cx: &App) -> Option<AnyElement> {
    let lit = cx.try_global::<Lit>()?;
    if lit.name.is_empty() || lit.name != plain(name) {
        return None;
    }
    let (serial, color) = (lit.serial, cx.theme().list_active);
    // 系统关了动画的停在最后一帧：一直亮到熄掉
    let still = cx.reduce_motion();
    let wash = div().absolute().inset_0().rounded(px(8.)).with_animation(
        ("lit", serial),
        Animation::new(LASTS),
        move |wash, at| {
            // 前一半不变，后一半淡掉
            let left = if still {
                1.
            } else {
                ((1. - at) * 2.).clamp(0., 1.)
            };
            wash.bg(color.opacity(left))
        },
    );
    let mark = canvas(
        move |bounds, _, cx| {
            let lit = cx.global_mut::<Lit>();
            if lit.serial == serial && !lit.seen {
                lit.seen = true;
                lit.row = Some(bounds);
                put_out(serial, LASTS, cx);
            }
        },
        |_, _, _, _| {},
    );
    Some(
        div()
            .absolute()
            .inset_0()
            .child(wash)
            .child(mark.absolute().size_full())
            .into_any_element(),
    )
}

/// 放在滚动的那一层里、排在最后：点亮的那一行看不见时滚到它。
pub fn keeper(scroll: &ScrollHandle) -> AnyElement {
    let scroll = scroll.clone();
    let look = move |_: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
        let Some(row) = cx.try_global::<Lit>().and_then(|lit| lit.row) else {
            return;
        };
        cx.global_mut::<Lit>().row = None;
        let view = scroll.bounds();
        if row.top() >= view.top() && row.bottom() <= view.bottom() {
            return;
        }
        // 放在靠上三分之一的地方；到头了由滚动的那一层自己收住
        let want = view.top() + (view.size.height - row.size.height) / 3.;
        let mut offset = scroll.offset();
        offset.y += want - row.top();
        scroll.set_offset(offset);
        window.request_animation_frame();
    };
    canvas(look, |_, _, _, _| {})
        .absolute()
        .size_0()
        .into_any_element()
}

/// 正点着的那一处画出来过没有（界面测试）。
pub fn seen(cx: &App) -> bool {
    cx.try_global::<Lit>().is_none_or(|lit| lit.seen)
}
