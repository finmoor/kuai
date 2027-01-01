//! 「连接」页里的「主机编号」一行（会话号的前一段，见 [`fr_core::session_no`]）：写什么照 [`fr_front::interlink`]，三端一样。

use std::cell::Cell;
use std::rc::Rc;

use fr_core::i18n::tr;
use fr_core::store::{Op, Store};
use fr_front::interlink;
use fr_ui::app_state::AppState;
use fr_ui::{lay, prefs, ui};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

type Submit = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct HostCode {
    app: Entity<AppState>,
    /// 哪台主机
    key: String,
}

impl HostCode {
    pub fn new(app: Entity<AppState>, key: &str, cx: &mut Context<Self>) -> Self {
        cx.observe(&app, |_, _, cx| cx.notify()).detach();
        Self {
            app,
            key: key.to_string(),
        }
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    fn store(&self, cx: &App) -> Option<Store> {
        let machine = self.app.read(cx).machine(&self.key)?;
        Some(machine.store.clone())
    }

    /// 更改编号：边输入边在下面写能不能用、用了以后会话号是什么样。
    fn change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(store) = self.store(cx) else {
            return;
        };
        let now = store.codes.first().cloned().unwrap_or_default();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(now));
        let (app, key) = (self.app.clone(), self.key.clone());
        let submit: Submit = {
            let (input, store) = (input.clone(), store.clone());
            Rc::new(move |window, cx| {
                let code = input.read(cx).value().trim().to_string();
                if !interlink::check(&store, &code).ok {
                    return;
                }
                window.close_dialog(cx);
                app.update(cx, |app, cx| {
                    app.apply(&key, vec![Op::SetCode { code }], cx);
                });
            })
        };
        let first = Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                input.focus_handle(cx).focus(window, cx);
            }
            let said = interlink::check(&store, &input.read(cx).value());
            let color = match said.ok {
                true => cx.theme().muted_foreground,
                false => cx.theme().danger,
            };
            let (on_enter, on_click) = (submit.clone(), submit.clone());
            dialog
                .title(tr("主机编号"))
                .w(px(420.))
                .on_ok(move |_, window, cx| {
                    on_enter(window, cx);
                    false
                })
                .child(
                    v_flex().gap_2().child(ui::input(&input, cx)).child(
                        div()
                            .id("host-code-note")
                            .test_support()
                            .aria_label(said.note.clone())
                            .text_size(ui::text_px(12.5))
                            .text_color(color)
                            .child(said.note),
                    ),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel")
                                .secondary()
                                .label(tr("取消"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("ok")
                                .primary()
                                .label(tr("保存"))
                                .disabled(!said.ok)
                                .on_click(move |_, window, cx| on_click(window, cx)),
                        ),
                )
        });
    }
}

impl Render for HostCode {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let live = self.app.read(cx).live_conn(&self.key).is_some();
        let page = (self.store(cx)).map(|store| interlink::page(&store));
        let Some(page) = page.filter(|page| !page.code.is_empty()) else {
            return div();
        };
        let change = prefs::button("host-code-change", tr("更改…"))
            .disabled(!live)
            .on_click(cx.listener(|this, _, window, cx| this.change(window, cx)));
        let code = div()
            .id("host-code")
            .test_support()
            .aria_label(page.code.clone())
            .text_size(ui::text_px(13.))
            .font_family(fr_ui::fonts::mono())
            .child(page.code.clone());
        let body = v_flex()
            .gap(px(5.))
            .child(
                h_flex()
                    .min_h(px(32.))
                    .gap(px(10.))
                    .child(code)
                    .child(change),
            )
            .child(lay::form_note(page.note, cx));
        lay::form_row(tr("主机编号"), body, cx)
    }
}
