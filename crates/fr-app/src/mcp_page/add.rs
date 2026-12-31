//! 「添加 MCP 服务」：一个框，粘贴网址、命令、JSON 配置，或者搜常用的，下面接着官方目录里搜到的。粘贴里认出好几条时
//! 能勾，加完没成的留在这里、写着原因。

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use fr_core::i18n::{tr, trc};
use fr_core::mcp::{Entry, Market, method};
use fr_core::tf;
use fr_front::mcp::{self, McpAdd, McpCommon, McpEntry, McpListed};
use fr_ui::ui::Faces as _;

use super::*;

/// 常用的一张卡片最窄多宽：放不下就少一列
const CARD: f32 = 260.;
const GAP: f32 = 10.;
/// 停手多久才去官方目录里搜
const PAUSE: Duration = Duration::from_millis(400);

#[derive(Default)]
pub(super) struct Adding {
    find: Option<(Entity<InputState>, Subscription)>,
    /// 粘贴了好几条里不加的、没加成的原因，按第几条
    skipped: BTreeSet<usize>,
    failed: BTreeMap<usize, String>,
    /// 正在加粘贴的，或者常用的哪一个
    busy: Option<Busy>,
    /// 官方目录里搜的
    market: Option<Searching>,
}

/// 在官方目录里搜一个词。
struct Searching {
    query: String,
    /// 还没回来的是 None
    got: Option<Result<Market, String>>,
    /// 换了词就丢掉：先发出去的不会盖掉后来的
    _task: Task<()>,
}

#[derive(Clone, PartialEq, Eq)]
enum Busy {
    Pasted,
    Common(String),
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
                this.search(cx);
                cx.notify();
            }
        });
        find.update(cx, |find, cx| find.focus(window, cx));
        self.adding.find = Some((find, heard));
    }

    /// 框里写着的。
    fn typed(&self, cx: &App) -> String {
        let find = self.adding.find.as_ref();
        find.map_or(String::new(), |(find, _)| find.read(cx).value().to_string())
    }

    /// 框里的字拿去官方目录里搜；词没变的不再搜，不用搜的收掉。
    fn search(&mut self, cx: &mut Context<Self>) {
        let text = self.typed(cx);
        let board = self.board.as_ref().filter(|_| self.can_login(cx));
        let query = board.map_or(String::new(), |board| mcp::add(board, &text).query);
        if query.is_empty() {
            self.adding.market = None;
        } else if (self.adding.market.as_ref()).is_none_or(|now| now.query != query) {
            self.look_up(query, PAUSE, cx);
        }
    }

    fn look_up(&mut self, query: String, pause: Duration, cx: &mut Context<Self>) {
        let ask = json!({ "query": query });
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(pause).await;
            let ask = this.update(cx, |this, cx| this.call::<Market>(method::MARKET, ask, cx));
            let Ok(ask) = ask else { return };
            let got = ask.await;
            this.update(cx, |this, cx| {
                if let Some(market) = &mut this.adding.market {
                    market.got = Some(got);
                }
                cx.notify();
            })
            .ok();
        });
        self.adding.market = Some(Searching {
            query,
            got: None,
            _task: task,
        });
        cx.notify();
    }

    /// 当成官方目录回的是 `got`（界面测试用）。
    #[cfg(test)]
    pub(crate) fn listed(&mut self, got: Result<Market, String>, cx: &mut Context<Self>) {
        self.adding.market = Some(Searching {
            query: mcp::add(&self.board.clone().unwrap_or_default(), &self.typed(cx)).query,
            got: Some(got),
            _task: Task::ready(()),
        });
        cx.notify();
    }

    /// 加一个：有要填的先开对话框，不然直接加。加好了回清单。
    fn add_one(
        &mut self,
        entry: Entry,
        ask: bool,
        busy: Busy,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ask {
            return self.form_dialog(mcp::draft_new(&entry), true, window, cx);
        }
        self.adding.busy = Some(busy.clone());
        let ask = self.call(method::SAVE, json!(mcp::save_entry(&entry)), cx);
        cx.spawn_in(window, async move |this, cx| {
            let got = ask.await;
            this.update_in(cx, |this, window, cx| {
                this.adding.busy = None;
                match (got, busy) {
                    (Ok(board), _) => {
                        this.saved(board, "", window, cx);
                        this.home(cx);
                    }
                    (Err(why), Busy::Pasted) => drop(this.adding.failed.insert(0, why)),
                    (Err(why), Busy::Common(_)) => {
                        window.push_notification(fr_ui::failure::from_text(&why), cx)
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
        self.adding.busy = Some(Busy::Pasted);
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
                this.adding.busy = None;
                if !bad && this.at == At::Add {
                    this.home(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn render_add(
        &mut self,
        off: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let head = lay::back_head(back(cx), tr("添加 MCP 服务"), "", div(), cx);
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
                let McpAdd {
                    bad,
                    entries,
                    common,
                    none,
                    query: _,
                } = view;
                let off = off || self.adding.busy.is_some();
                if !bad.is_empty() {
                    let color = cx.theme().danger;
                    let text = div()
                        .id("mcp-bad")
                        .test_support()
                        .aria_label(bad.clone())
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .child(bad);
                    let strip = lay::strip(IconName::CircleX, color, cx).child(text);
                    parts.push(strip.into_any_element());
                }
                if !entries.is_empty() {
                    parts.push(self.render_pasted(entries, off, cx));
                }
                // 官方目录里还在搜的，搜完才知道有没有
                if !none.is_empty() && self.adding.market.is_none() {
                    let none = prefs::nothing(none, cx);
                    parts.push(prefs::list([none], cx).into_any_element());
                }
                if !common.is_empty() {
                    parts.push(self.render_common(common, off, window, cx));
                }
                if self.adding.market.is_some() {
                    parts.push(self.render_market(off, cx));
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
        let busy = self.adding.busy == Some(Busy::Pasted);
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
                        .loading(self.adding.busy == Some(Busy::Pasted))
                        .disabled(off)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let text = this.typed(cx);
                            if let Some(entry) = mcp::pasted(&text, at as u32) {
                                this.add_one(entry, opens, Busy::Pasted, window, cx);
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

    fn render_common(
        &self,
        common: Vec<McpCommon>,
        off: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = Look::of(cx);
        let viewport = window.viewport_size().width.as_f32();
        let side = fr_ui::side_split::sidebar_open(&self.app.read(cx).settings.layout, viewport);
        let room = (viewport - side - 48.).clamp(1., prefs::WIDE);
        let columns = ((room + GAP) / (CARD + GAP)).max(1.) as u16;
        let cards = common.into_iter().enumerate().map(|(at, one)| {
            let tip: Vec<&str> = [one.about.as_str(), one.need.as_str()]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect();
            let tip = SharedString::from(tip.join("\n"));
            let act = match one.has {
                true => lay::cell(look).child(tr("已添加")).into_any_element(),
                false => {
                    let label = match one.ask {
                        true => tr("添加…"),
                        false => tr("添加"),
                    };
                    let (name, ask) = (one.name.clone(), one.ask);
                    prefs::button(("mcp-common-add", at), label)
                        .loading(self.adding.busy == Some(Busy::Common(one.name.clone())))
                        .disabled(off)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(entry) = mcp::common(&name) {
                                let busy = Busy::Common(name.clone());
                                this.add_one(entry, ask, busy, window, cx);
                            }
                        }))
                        .into_any_element()
                }
            };
            h_flex()
                .min_w_0()
                .h(px(60.))
                .px(px(12.))
                .gap(px(11.))
                .rounded(px(12.))
                .card_face(cx)
                .child(tile(&one.mark, 28., cx))
                .child(
                    v_flex()
                        .id(("mcp-common", at))
                        .test_support()
                        .aria_label(one.name.clone())
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_size(ui::text_px(13.5))
                                .child(one.name.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(ui::text_px(12.))
                                .text_color(look.muted)
                                .child(one.about.clone()),
                        )
                        .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx)),
                )
                .child(act)
        });
        let cards: Vec<Div> = cards.collect();
        let grid = div()
            .grid()
            .grid_cols(columns)
            .gap(px(GAP))
            .w_full()
            .children(cards);
        let title = trc("服务", "常用").into();
        prefs::section(Some(title), grid, cx).into_any_element()
    }

    /// 官方目录里搜到的；正在搜、没有、没读到分开写。
    fn render_market(&self, off: bool, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let got = self.adding.market.as_ref().and_then(|one| one.got.as_ref());
        let said = |text: String| {
            div()
                .id("mcp-market-said")
                .test_support()
                .aria_label(text.clone())
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .text_size(ui::text_px(13.))
                .text_color(look.muted)
                .child(text)
        };
        let line = || h_flex().w_full().px(px(16.)).py(px(12.)).gap(px(10.));
        let rows: Vec<AnyElement> = match got {
            None => {
                let sticks = fr_ui::marks::sticks(14.);
                let line = line().child(sticks).child(said(tr("正在搜索…").into()));
                vec![line.into_any_element()]
            }
            Some(Err(why)) => {
                let again = prefs::button("mcp-market-again", tr("重试"))
                    .flex_none()
                    .disabled(off)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(market) = &this.adding.market {
                            this.look_up(market.query.clone(), Duration::ZERO, cx);
                        }
                    }));
                let text = tf!("读取失败：{err}", err = why);
                vec![line().child(said(text)).child(again).into_any_element()]
            }
            Some(Ok(found)) => {
                let board = self.board.as_ref();
                let list = board.map_or(Vec::new(), |board| mcp::market(board, found));
                match list.is_empty() {
                    true => {
                        let none = said(tr("没有匹配的服务").into());
                        vec![line().child(none).into_any_element()]
                    }
                    false => (list.iter().enumerate())
                        .map(|(at, one)| self.market_row(at, one, off, look, cx))
                        .collect(),
                }
            }
        };
        let title = tr("官方 MCP 目录").into();
        prefs::section(Some(title), prefs::list(rows, cx), cx).into_any_element()
    }

    fn market_row(
        &self,
        at: usize,
        one: &McpListed,
        off: bool,
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let small = |text: &str| {
            (!text.is_empty()).then(|| {
                div()
                    .whitespace_normal()
                    .text_size(ui::text_px(12.))
                    .text_color(look.muted)
                    .child(text.to_string())
            })
        };
        // 不能自动添加的写原因
        let what = match one.able || one.has {
            true => code_text(("mcp-market-at", at), &one.at, look.muted)
                .max_w_full()
                .text_size(ui::text_px(12.))
                .into_any_element(),
            false => div().children(small(&one.at)).into_any_element(),
        };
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
                        ui::clipped(("mcp-market-name", at), one.name.clone())
                            .flex_shrink(1.)
                            .text_size(ui::text_px(13.5)),
                    )
                    .child(
                        ui::clipped(("mcp-market-by", at), one.publisher.clone())
                            .flex_shrink(2.)
                            .text_size(ui::text_px(12.))
                            .text_color(look.muted),
                    ),
            )
            .children(small(&one.about))
            .child(what);
        let act = match (one.has, one.able) {
            (true, _) => Some(lay::cell(look).child(tr("已添加")).into_any_element()),
            (false, true) => Some(
                prefs::button(("mcp-market-add", at), tr("添加…"))
                    .flex_none()
                    .disabled(off)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let market = this.adding.market.as_ref();
                        let found = market.and_then(|market| market.got.as_ref()?.as_ref().ok());
                        let draft = found.and_then(|found| mcp::market_draft(found, at as u32));
                        if let Some(draft) = draft {
                            this.form_dialog(draft, true, window, cx);
                        }
                    }))
                    .into_any_element(),
            ),
            (false, false) => (!one.site.is_empty()).then(|| {
                let site = one.site.clone();
                prefs::button(("mcp-market-site", at), tr("打开项目网页"))
                    .flex_none()
                    .on_click(move |_, _, cx| cx.open_url(&site))
                    .into_any_element()
            }),
        };
        prefs::list_row(("mcp-market", at), cx)
            .test_support()
            .aria_label(one.name.clone())
            .items_start()
            .py(px(12.))
            .child(tile(&one.mark, 28., cx))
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
