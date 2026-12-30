//! 「接替其他主机」：重装了系统的主机换了标识，新加的这台用原来那台的名称和设置，原来的从名单中移除。

use fr_core::protocol::method;
use fr_front::roll::RollHeir;
use fr_ui::app_state::AppState;
use fr_ui::{roll, ui};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::radio::Radio;
use gpui_kit::component::{Sizable as _, WindowExt as _, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use fr_core::i18n::tr;

struct HeirDialog {
    heirs: Vec<RollHeir>,
    picked: usize,
    body: SharedString,
}

impl Render for HeirDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = (self.heirs.iter().enumerate()).map(|(ix, heir)| {
            Radio::new(("heir", ix))
                .label(heir.name.clone())
                .checked(self.picked == ix)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.picked = ix;
                    cx.notify();
                }))
        });
        v_flex()
            .gap(px(12.))
            .child(
                div()
                    .text_size(ui::text_px(13.))
                    .whitespace_normal()
                    .child(self.body.clone()),
            )
            .children(list)
    }
}

/// 选一台（`heirs`）由名单里的 `server`（编号）接替。
pub fn show(
    app: &Entity<AppState>,
    server: &str,
    heirs: Vec<RollHeir>,
    window: &mut Window,
    cx: &mut App,
) {
    let act = roll::act(app, "succeed", server, cx);
    let body = act.body.clone().into();
    let view = cx.new(|_| HeirDialog {
        heirs,
        picked: 0,
        body,
    });
    let (app, server) = (app.clone(), server.to_string());
    window.open_dialog(cx, move |dialog, _, _| {
        let (app, server, picked) = (app.clone(), server.clone(), view.clone());
        dialog
            .title(act.title.clone())
            .w(px(440.))
            .child(view.clone())
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("heir-cancel")
                            .secondary()
                            .small()
                            .label(tr("取消"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("heir-ok")
                            .primary()
                            .small()
                            .label(act.ok.clone())
                            .on_click(move |_, window, cx| {
                                let view = picked.read(cx);
                                let old = view.heirs[view.picked].server.clone();
                                window.close_dialog(cx);
                                let ask = serde_json::json!({ "old": old, "id": server });
                                roll::tell(&app, method::HOST_SUCCEED, ask, window, cx);
                            }),
                    ),
            )
    });
}
