//! 「添加 MCP 服务」：一个框，粘贴网址、命令、JSON 配置，或者在各个来源里搜（[`Shelf`]）。粘贴里认出好几条时能勾，加完
//! 没成的留在这里、写着原因。

use std::collections::{BTreeMap, BTreeSet};

use fr_core::i18n::{tr, trc};
use fr_core::mcp::{Entry, method};
use fr_core::source::What;
use fr_core::tf;
use fr_front::mcp::{self, McpEntry};
use fr_front::sources::Have;

use super::*;
use crate::shelf::{Shelf, ShelfEvent, ShelfGive};
use crate::source_page;

#[derive(Default)]
pub(super) struct Adding {
    find: Option<(Entity<InputState>, Subscription)>,
    /// 粘贴了好几条里不加的、没加成的原因，按第几条
    skipped: BTreeSet<usize>,
    failed: BTreeMap<usize, String>,
    /// 正在加粘贴的
    busy: bool,
    /// 按来源分的几段
    shelf: Option<(Entity<Shelf>, Subscription)>,
}

impl McpPage {
    pub(super) fn open_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.home(cx);
        self.at = At::Add;
        let hint = tr("搜索，或粘贴网址、命令、JSON 配置");
        let find = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        let heard = cx.subscribe(&find, |this: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.adding.skipped.clear();
                this.adding.failed.clear();
                let text = this.typed(cx);
                let board = this.board.as_ref();
                let query = board.map_or(String::new(), |board| mcp::add(board, &text).query);
                if let Some((shelf, _)) = &this.adding.shelf {
                    shelf.update(cx, |shelf, cx| shelf.search(&query, cx));
                }
                cx.notify();
            }
        });
        find.update(cx, |find, cx| find.focus(window, cx));
        self.adding.find = Some((find, heard));
        let (app, key) = (self.app.clone(), self.key.clone());
        let shelf = cx.new(|cx| Shelf::new(app, &key, What::Mcp, cx));
        let taken = cx.subscribe_in(&shelf, window, |this, _, event, window, cx| {
            if let ShelfEvent::Service(one) = event
                && let Some(draft) = mcp::market_draft(one)
            {
                this.form_dialog(draft, true, window, cx);
            }
        });
        self.adding.shelf = Some((shelf, taken));
    }

    /// 框里写着的。
    fn typed(&self, cx: &App) -> String {
        let find = self.adding.find.as_ref();
        find.map_or(String::new(), |(find, _)| find.read(cx).value().to_string())
    }

    /// 加一个：有要填的先开对话框，不然直接加。加好了回清单。
    fn add_one(&mut self, entry: Entry, ask: bool, window: &mut Window, cx: &mut Context<Self>) {
        if ask {
            return self.form_dialog(mcp::draft_new(&entry), true, window, cx);
        }
        self.adding.busy = true;
        let text = self.typed(cx);
        let ask = self.call(method::SAVE, json!(mcp::save_entry(&entry)), cx);
        cx.spawn_in(window, async move |this, cx| {
            let got = ask.await;
            this.update_in(cx, |this, window, cx| {
                this.adding.busy = false;
                let here = this.at == At::Add;
                match got {
                    Ok(board) => {
                        this.saved(board, "", window, cx);
                        if here {
                            this.home(cx);
                        }
                    }
                    Err(why) if here && this.typed(cx) == text => {
                        this.adding.failed.insert(0, why);
                    }
                    Err(why) => {
                        window.push_notification(fr_ui::failure::from_text(&why), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// 粘贴里勾着的几条，一条一条加；都成了回清单。
    fn add_picked(&mut self, picked: Vec<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.adding.busy = true;
        cx.notify();
        let text = self.typed(cx);
        cx.spawn_in(window, async move |this, cx| {
            let mut bad = false;
            for at in picked {
                let Some(entry) = mcp::pasted(&text, at as u32) else {
                    continue;
                };
                let save = json!(mcp::save_entry(&entry));
                let Ok(ask) = this.update(cx, |this, cx| this.call(method::SAVE, save, cx)) else {
                    return;
                };
                let got = ask.await;
                this.update_in(cx, |this, window, cx| match got {
                    Ok(board) => {
                        this.adding.failed.remove(&at);
                        this.saved(board, "", window, cx);
                    }
                    Err(why) => {
                        bad = true;
                        // 框里的字换了的，这几条已经不在了
                        if this.typed(cx) == text {
                            this.adding.failed.insert(at, why);
                        }
                        cx.notify();
                    }
                })
                .ok();
            }
            this.update(cx, |this, cx| {
                this.adding.busy = false;
                if !bad && this.at == At::Add {
                    this.home(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn render_add(&mut self, off: bool, cx: &mut Context<Self>) -> Div {
        let conn = self.app.read(cx).live_conn(&self.key);
        let sources = source_page::has(conn.as_deref()).then(|| {
            lay::aside("mcp-sources", trc("列表", "来源"))
                .on_click(|_, _, cx| source_page::open(cx))
        });
        let buttons = h_flex().flex_none().children(sources);
        let head = lay::back_head(back(cx), tr("添加 MCP 服务"), "", buttons, cx);
        let find = (self.adding.find.as_ref()).map(|(find, _)| find_field("mcp-find", find, cx));
        // 框不跟着滚
        let head = v_flex()
            .flex_none()
            .child(head)
            .child(prefs::column(prefs::WIDE).pb(px(12.)).children(find));
        let mut parts: Vec<AnyElement> = Vec::new();
        let text = self.typed(cx);
        match self.board.as_ref().map(|board| mcp::add(board, &text)) {
            None => parts.push(prefs::list([self.waiting(off, cx)], cx).into_any_element()),
            Some(view) => {
                let off = off || self.adding.busy;
                if !view.bad.is_empty() {
                    let color = cx.theme().danger;
                    let text = div()
                        .id("mcp-bad")
                        .test_support()
                        .aria_label(view.bad.clone())
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .child(view.bad);
                    let strip = lay::strip(IconName::CircleX, color, cx).child(text);
                    parts.push(strip.into_any_element());
                } else if !view.entries.is_empty() {
                    parts.push(self.render_pasted(view.entries, off, cx));
                } else if let Some((shelf, _)) = &self.adding.shelf {
                    let give = ShelfGive {
                        have: Have::of(None, self.board.as_ref()),
                        off,
                        ..ShelfGive::default()
                    };
                    shelf.update(cx, |shelf, _| shelf.give(give));
                    parts.push(shelf.clone().into_any_element());
                }
            }
        }
        prefs::page("host-mcp-add", head, prefs::WIDE, None, parts)
    }

    /// 粘贴里认出来的：一条的给「添加」，好几条的能勾。
    fn render_pasted(
        &self,
        entries: Vec<McpEntry>,
        off: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let many = entries.len() > 1;
        let on = |at: usize| !entries[at].has && !self.adding.skipped.contains(&at);
        let picked: Vec<usize> = (0..entries.len()).filter(|at| on(*at)).collect();
        let busy = self.adding.busy;
        let title = match many {
            true => counted(tr("将添加"), entries.len(), cx),
            false => prefs::heading(tr("将添加"), cx).mb(px(4.)),
        };
        let all = many.then(|| {
            let none = picked.is_empty();
            let label = tf!("添加 {n} 个", n = picked.len());
            prefs::button("mcp-add-picked", label)
                .primary()
                .loading(busy)
                .disabled(off || none)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.add_picked(picked.clone(), window, cx)
                }))
        });
        let rows: Vec<AnyElement> = (entries.iter().enumerate())
            .map(|(at, entry)| self.pasted_row(at, entry, many, on(at), off, cx))
            .collect();
        v_flex()
            .w_full()
            .mb(px(18.))
            .child(title.child(div().flex_1()).children(all))
            .child(prefs::list(rows, cx))
            .into_any_element()
    }

    fn pasted_row(
        &self,
        at: usize,
        entry: &McpEntry,
        many: bool,
        on: bool,
        off: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = Look::of(cx);
        let tick = many.then(|| {
            let live = !off && !entry.has;
            ui::check_box(("mcp-paste-tick", at), Some(on), live, cx)
                .test_support()
                .aria_label(entry.name.clone())
                .aria_selected(on)
                .mt(px(6.))
                .when(live, |tick| {
                    tick.on_click(cx.listener(move |this, _, _, cx| {
                        let skipped = &mut this.adding.skipped;
                        if !skipped.remove(&at) {
                            skipped.insert(at);
                        }
                        cx.notify();
                    }))
                })
        });
        let small = |text: &str, color: Hsla| {
            (!text.is_empty()).then(|| {
                div()
                    .whitespace_normal()
                    .text_size(ui::text_px(12.))
                    .text_color(color)
                    .child(text.to_string())
            })
        };
        let failed = self.adding.failed.get(&at).map_or("", String::as_str);
        let words = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(3.))
            .line_height(px(18.))
            .child(
                h_flex()
                    .min_w_0()
                    .gap(px(8.))
                    .child(
                        ui::clipped(("mcp-paste-name", at), entry.name.clone())
                            .flex_shrink(1.)
                            .text_size(ui::text_px(13.5)),
                    )
                    .child(chip(entry.transport.clone(), look)),
            )
            .child(
                code_text(("mcp-paste-at", at), &entry.at, look.muted)
                    .max_w_full()
                    .text_size(ui::text_px(12.)),
            )
            .children(var_lines(&entry.vars, look))
            .children(small(&entry.ignored, look.muted))
            .children(small(&entry.warn, look.warning))
            .children(small(failed, look.danger));
        let act = match (entry.has, many) {
            (true, _) => Some(lay::cell(look).child(tr("已添加")).into_any_element()),
            (false, true) => entry.blank.then(|| {
                prefs::button(("mcp-paste-fill", at), tr("填写…"))
                    .disabled(off)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let text = this.typed(cx);
                        if let Some(entry) = mcp::pasted(&text, at as u32) {
                            this.form_dialog(mcp::draft_new(&entry), false, window, cx);
                        }
                    }))
                    .into_any_element()
            }),
            (false, false) => {
                let label = match entry.ask {
                    true => tr("添加…"),
                    false => tr("添加"),
                };
                let opens = entry.ask;
                Some(
                    prefs::button(("mcp-paste-add", at), label)
                        .primary()
                        .loading(self.adding.busy)
                        .disabled(off)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let text = this.typed(cx);
                            if let Some(entry) = mcp::pasted(&text, at as u32) {
                                this.add_one(entry, opens, window, cx);
                            }
                        }))
                        .into_any_element(),
                )
            }
        };
        prefs::list_row(("mcp-paste", at), cx)
            .items_start()
            .py(px(12.))
            .children(tick)
            .child(tile(&entry.mark, 28., cx))
            .child(words)
            .children(act)
            .into_any_element()
    }
}

/// 页首的框：按 Esc 清空。
pub(crate) fn find_field(
    id: &'static str,
    find: &Entity<InputState>,
    cx: &App,
) -> impl IntoElement + use<> {
    let clear = find.clone();
    div()
        .id(id)
        .test_support()
        .w_full()
        .capture_key_down(move |event: &KeyDownEvent, window, cx| {
            if event.keystroke.key == "escape" && !clear.read(cx).value().is_empty() {
                cx.stop_propagation();
                clear.update(cx, |find, cx| find.set_value("", window, cx));
                cx.refresh_windows();
            }
        })
        .child(ui::search_field(find, cx).h(px(36.)))
}
