//! 「管理此主机 › 会话互联」：此主机的编号（会话号的前一段，见 [`fr_core::session_no`]），和它的主机列表里
//! 各台的编号。内容照 [`fr_front::interlink`]，三端一样。

use std::cell::Cell;
use std::rc::Rc;

use fr_core::i18n::{tr, trc};
use fr_core::store::{Op, Store};
use fr_front::interlink::{self, InterlinkHost, InterlinkPage as Page};
use fr_ui::app_state::AppState;
use fr_ui::lay::Look;
use fr_ui::{lay, prefs, ui};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

type Submit = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct InterlinkPage {
    app: Entity<AppState>,
    /// 哪台主机
    key: String,
}

impl InterlinkPage {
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

    fn own(&self, page: &Page, live: bool, cx: &mut Context<Self>) -> AnyElement {
        let title = format!("{} · {}", tr("此主机编号"), page.code);
        let change = prefs::button("host-code-change", tr("更改…"))
            .disabled(!live)
            .on_click(cx.listener(|this, _, window, cx| this.change(window, cx)));
        div()
            .id("host-code")
            .test_support()
            .aria_label(page.code.clone())
            .child(prefs::line(
                title,
                Some(page.note.clone().into()),
                change,
                cx,
            ))
            .into_any_element()
    }

    fn host(&self, at: usize, host: &InterlinkHost, cx: &App) -> AnyElement {
        let look = Look::of(cx);
        let said = match host.code.is_empty() {
            true => host.note.clone(),
            false => host.code.clone(),
        };
        prefs::list_row(("host-code-row", at), cx)
            .test_support()
            .aria_label(format!("{} {said}", host.name))
            .child(ui::clipped(("host-code-name", at), host.name.clone()).flex_1())
            .child(
                lay::cell(look)
                    .when(!host.code.is_empty(), |cell| {
                        cell.text_color(cx.theme().foreground)
                    })
                    .child(said),
            )
            .into_any_element()
    }
}

impl Render for InterlinkPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let live = self.app.read(cx).live_conn(&self.key).is_some();
        let page = (self.store(cx)).map(|store| interlink::page(&store));
        let head = lay::page_head(
            tr("会话互联"),
            tr("各主机的会话可以按会话号互相发送消息"),
            div(),
            cx,
        );
        let mut parts: Vec<AnyElement> = Vec::new();
        match page.filter(|page| !page.code.is_empty()) {
            None => {
                let said = match live {
                    true => tr("正在读取…"),
                    false => tr("主机未连接"),
                };
                parts.push(prefs::list([prefs::nothing(said, cx)], cx).into_any_element());
            }
            Some(page) => {
                let own = self.own(&page, live, cx);
                parts.push(prefs::section(None, prefs::list([own], cx), cx).into_any_element());
                if !page.hosts.is_empty() {
                    let rows: Vec<AnyElement> = (page.hosts.iter().enumerate())
                        .map(|(at, host)| self.host(at, host, cx))
                        .collect();
                    let title = Some(trc("标题", "其他主机").into());
                    parts.push(prefs::section(title, prefs::list(rows, cx), cx).into_any_element());
                }
            }
        }
        prefs::page("host-interlink", head, prefs::WIDE, None, parts)
    }
}
