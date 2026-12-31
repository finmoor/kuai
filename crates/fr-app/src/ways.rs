//! 几种办法里选一个，各写着后果：记忆的使用范围、整理哪些，技能和 MCP 服务放在哪。

use fr_ui::ui;
use gpui_kit::component::radio::Radio;
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// `list` 是各个的编号、名称、后果，`now` 是选着的。
pub(crate) fn ways<V: 'static, K: PartialEq + Clone + 'static>(
    id: impl Into<SharedString>,
    list: impl IntoIterator<Item = (K, String, String)>,
    now: &K,
    pick: impl Fn(&mut V, K) + Clone + 'static,
    cx: &mut Context<V>,
) -> Div {
    let (id, muted) = (id.into(), cx.theme().muted_foreground);
    let rows = list
        .into_iter()
        .enumerate()
        .map(|(at, (code, title, note))| {
            let (pick, on) = (pick.clone(), code == *now);
            let id = ElementId::NamedInteger(id.clone(), at as u64);
            let radio = Radio::new(id).label(title).checked(on);
            v_flex()
                .gap(px(3.))
                .child(radio.on_click(cx.listener(move |this, _, _, cx| {
                    pick(this, code.clone());
                    cx.notify();
                })))
                .child(
                    div()
                        .pl(px(24.))
                        .whitespace_normal()
                        .text_size(ui::text_px(12.))
                        .text_color(muted)
                        .child(note),
                )
        });
    v_flex().gap(px(10.)).children(rows.collect::<Vec<_>>())
}
