//! 「添加技能」：一个框，粘贴仓库地址、写主机上的目录，或者去 skills.sh 里搜；空着列几个常用的仓库。取回来以后换成
//! 选哪几个的那一页：看过内容、要留意的几处，再装。

use std::rc::Rc;
use std::time::Duration;

use fr_core::skills::{Add, Fetch, Fetched, Market};
use fr_core::tf;
use fr_front::skills::{SkillFound, SkillListed, SkillPick, SkillSource};
use fr_ui::leave;
use gpui_kit::component::input::{InputEvent, InputState};

use super::reader::{OpenFile, findings};
use super::*;
use crate::mcp_page::find_field;

/// 停手多久才去搜
const PAUSE: Duration = Duration::from_millis(400);

#[derive(Default)]
pub(super) struct Adding {
    find: Option<(Entity<InputState>, Subscription)>,
    market: Option<Searching>,
    /// 正在取哪一个（源、只要的那个）；改了框里的字就丢掉
    fetching: Option<(Fetch, Task<()>)>,
    /// 没取到的原因
    bad: Option<String>,
    got: Option<Got>,
}

/// 搜一个词。
struct Searching {
    query: String,
    /// 还没回来的是 None
    got: Option<Result<Market, String>>,
    /// 换了词就丢掉：先发出去的不会盖掉后来的
    _task: Task<()>,
}

/// 取回来、还没装的一批。
struct Got {
    source: String,
    fetched: Fetched,
    picked: Vec<String>,
    waiting: bool,
    bad: Option<String>,
}

impl SkillsPage {
    pub(super) fn open_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.home(cx);
        self.at = At::Add;
        let hint = tr("搜索，或粘贴仓库地址、主机上的目录");
        let find = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        let heard = cx.subscribe(
            &find,
            |this: &mut Self, _, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    this.adding.fetching = None;
                    this.adding.bad = None;
                    this.search(cx);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    let source = skills::typed(&this.typed(cx)).source;
                    if !source.is_empty() {
                        this.fetch(source, String::new(), cx);
                    }
                }
                _ => {}
            },
        );
        find.update(cx, |find, cx| find.focus(window, cx));
        self.adding.find = Some((find, heard));
    }

    /// 框里写着的。
    fn typed(&self, cx: &App) -> String {
        let find = self.adding.find.as_ref();
        find.map_or(String::new(), |(find, _)| find.read(cx).value().to_string())
    }

    /// 框里的字拿去搜；词没变的不再搜，不用搜的收掉。
    fn search(&mut self, cx: &mut Context<Self>) {
        let query = skills::typed(&self.typed(cx)).query;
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

    /// 当成搜到的是 `got`（界面测试用）。
    #[cfg(test)]
    pub(crate) fn listed(&mut self, got: Result<Market, String>, cx: &mut Context<Self>) {
        self.adding.market = Some(Searching {
            query: skills::typed(&self.typed(cx)).query,
            got: Some(got),
            _task: Task::ready(()),
        });
        cx.notify();
    }

    /// 取 `source` 来看有哪些；`only` 是只要这一个。
    fn fetch(&mut self, source: String, only: String, cx: &mut Context<Self>) {
        if self.adding.fetching.is_some() || !self.live(cx) {
            return;
        }
        self.adding.bad = None;
        let fetch = Fetch { source, only };
        let ask = self.call::<Fetched>(method::FETCH, json!(fetch), cx);
        let source = fetch.source.clone();
        let task = cx.spawn(async move |this, cx| {
            let got = ask.await;
            this.update(cx, |this, cx| {
                this.adding.fetching = None;
                match got {
                    Ok(fetched) => {
                        // 只有一个的直接选中
                        let picked = match &fetched.list[..] {
                            [one] if one.bad.is_empty() && !one.has => vec![one.name.clone()],
                            _ => Vec::new(),
                        };
                        this.adding.got = Some(Got {
                            source,
                            fetched,
                            picked,
                            waiting: false,
                            bad: None,
                        });
                    }
                    Err(why) => this.adding.bad = Some(why),
                }
                cx.notify();
            })
            .ok();
        });
        self.adding.fetching = Some((fetch, task));
        cx.notify();
    }

    /// 装选着的几个，装好了回清单。
    fn install(&mut self, anyway: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(got) = (self.adding.got.as_mut()).filter(|got| !got.waiting) else {
            return;
        };
        (got.waiting, got.bad) = (true, None);
        let ask = json!(Add {
            key: got.fetched.key.clone(),
            names: got.picked.clone(),
            anyway,
        });
        cx.notify();
        let ask = self.call::<Shelf>(method::ADD, ask, cx);
        leave::wait(ask, window, cx, |this, got, _, cx| {
            match got {
                Ok(shelf) => {
                    this.put(shelf);
                    this.home(cx);
                }
                Err(why) => {
                    if let Some(got) = &mut this.adding.got {
                        (got.waiting, got.bad) = (false, Some(why));
                    }
                }
            }
            cx.notify();
        });
    }

    pub(super) fn render_add(&mut self, off: bool, cx: &mut Context<Self>) -> Div {
        if let Some(got) = &self.adding.got {
            let view = skills::found(&got.fetched, &got.picked);
            return self.render_pick(got, view, off, cx);
        }
        let back = back("skill-back", cx, |this, cx| this.home(cx));
        let head = lay::back_head(back, tr("添加技能"), "", div(), cx);
        let find = self.adding.find.as_ref();
        let find = find.map(|(find, _)| find_field("skill-find", find, cx));
        // 框不跟着滚
        let head = v_flex()
            .flex_none()
            .child(head)
            .child(prefs::column(prefs::WIDE).pb(px(12.)).children(find));
        let mut parts: Vec<AnyElement> = Vec::new();
        parts.extend(self.adding.bad.iter().map(|why| bad_strip(why, cx)));
        let source = skills::typed(&self.typed(cx)).source;
        if !source.is_empty() {
            parts.push(self.render_source(source, off, cx));
        } else if self.adding.market.is_some() {
            parts.push(self.render_market(off, cx));
        } else {
            parts.push(self.render_sources(off, cx));
        }
        prefs::page("host-skill-add", head, prefs::WIDE, None, parts)
    }

    /// 取一个的按钮：正在取它的转着，别的先不能点。
    fn fetch_button(
        &self,
        id: impl Into<ElementId>,
        label: &'static str,
        fetch: Fetch,
        off: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        let now = self.adding.fetching.as_ref();
        prefs::button(id, label)
            .flex_none()
            .loading(now.is_some_and(|(now, _)| *now == fetch))
            .disabled(off || now.is_some())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.fetch(fetch.source.clone(), fetch.only.clone(), cx)
            }))
    }

    /// 框里写的是地址、目录。
    fn render_source(&self, source: String, off: bool, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let fetch = Fetch {
            source: source.clone(),
            only: String::new(),
        };
        let go = self
            .fetch_button("skill-fetch", tr("继续"), fetch, off, cx)
            .primary();
        let row = prefs::list_row("skill-source", cx)
            .child(
                code_text("skill-source-at", &source, look.fg)
                    .flex_1()
                    .max_w_full(),
            )
            .child(go);
        let title = tr("来源").into();
        let list = prefs::list([row.into_any_element()], cx);
        prefs::section(Some(title), list, cx).into_any_element()
    }

    /// 没搜时列的几个仓库。
    fn render_sources(&self, off: bool, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let rows: Vec<AnyElement> = (skills::sources().into_iter().enumerate())
            .map(|(at, one)| {
                let SkillSource { source, by, mark } = one;
                let fetch = Fetch {
                    source: source.clone(),
                    only: String::new(),
                };
                prefs::list_row(("skill-common", at), cx)
                    .test_support()
                    .aria_label(source.clone())
                    .child(tile(&mark, 28., cx))
                    .child(named(("skill-common-name", at), &by, "", &source, look))
                    .child(self.fetch_button(("skill-common-open", at), tr("查看"), fetch, off, cx))
                    .into_any_element()
            })
            .collect();
        let title = tr("常用来源").into();
        prefs::section(Some(title), prefs::list(rows, cx), cx).into_any_element()
    }

    /// 搜到的；正在搜、没有、没读到分开写。
    fn render_market(&self, off: bool, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let got = self.adding.market.as_ref().and_then(|one| one.got.as_ref());
        let said = |text: String| {
            div()
                .id("skill-market-said")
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
                let again = prefs::button("skill-market-again", tr("重试"))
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
                let shelf = self.shelf.as_ref();
                let list = shelf.map_or(Vec::new(), |shelf| skills::market(shelf, found));
                match list.is_empty() {
                    true => {
                        let none = said(tr("没有匹配的技能").into());
                        vec![line().child(none).into_any_element()]
                    }
                    false => (list.iter().enumerate())
                        .map(|(at, one)| self.market_row(at, one, off, look, cx))
                        .collect(),
                }
            }
        };
        let title = "skills.sh".into();
        prefs::section(Some(title), prefs::list(rows, cx), cx).into_any_element()
    }

    fn market_row(
        &self,
        at: usize,
        one: &SkillListed,
        off: bool,
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let act = match one.has {
            true => lay::cell(look).child(tr("已添加")).into_any_element(),
            false => {
                let fetch = Fetch {
                    source: one.source.clone(),
                    only: one.name.clone(),
                };
                self.fetch_button(("skill-market-open", at), tr("查看"), fetch, off, cx)
                    .into_any_element()
            }
        };
        prefs::list_row(("skill-market", at), cx)
            .test_support()
            .aria_label(one.name.clone())
            .child(tile(&one.mark, 28., cx))
            .child(named(
                ("skill-market-name", at),
                &one.name,
                "",
                &one.source,
                look,
            ))
            .child(lay::cell(look).child(one.installs.clone()))
            .child(act)
            .into_any_element()
    }

    // ---------- 选哪几个 ----------

    fn render_pick(&self, got: &Got, view: SkillPick, off: bool, cx: &mut Context<Self>) -> Div {
        let off = off || got.waiting;
        let back = back("skill-back", cx, |this, cx| {
            this.adding.got = None;
            cx.notify();
        });
        let anyway = view.anyway;
        let go = ui::page_button(
            Button::new("skill-install").primary().flex_none(),
            view.action.clone(),
        )
        .loading(got.waiting)
        .disabled(off || got.picked.is_empty())
        .on_click(cx.listener(move |this, _, window, cx| this.install(anyway, window, cx)));
        let head = lay::back_head(back, tr("添加技能"), got.source.clone(), go, cx);
        let mut parts: Vec<AnyElement> = Vec::new();
        parts.extend(got.bad.iter().map(|why| bad_strip(why, cx)));
        let able: Vec<String> = (view.list.iter())
            .filter(|one| one.bad.is_empty())
            .map(|one| one.name.clone())
            .collect();
        let many = view.list.len() > 1;
        let all = (many && able.len() > 1).then(|| {
            let state = match got.picked.len() {
                0 => Some(false),
                n if n == able.len() => Some(true),
                _ => None,
            };
            let next = match state {
                Some(true) => Vec::new(),
                _ => able,
            };
            h_flex()
                .id("skill-all")
                .test_support()
                .aria_label(tr("全选"))
                .aria_selected(state == Some(true))
                .gap(px(8.))
                .text_size(ui::text_px(12.5))
                .child(ui::check_box("skill-all-tick", state, !off, cx))
                .child(tr("全选"))
                .when(!off, |all| {
                    all.cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pick(|picked| *picked = next.clone(), cx)
                        }))
                })
        });
        let rows: Vec<AnyElement> = (view.list.iter().enumerate())
            .map(|(at, one)| self.pick_row(at, one, many, got, off, cx))
            .collect();
        let list = v_flex()
            .w_full()
            .mb(px(12.))
            .child(
                counted(tr("技能"), view.list.len(), cx)
                    .child(div().flex_1())
                    .children(all),
            )
            .child(prefs::list(rows, cx));
        parts.push(list.into_any_element());
        if !view.note.is_empty() {
            parts.push(prefs::lead(view.note, cx).into_any_element());
        }
        prefs::page("host-skill-pick", head, prefs::WIDE, None, parts)
    }

    fn pick(&mut self, change: impl FnOnce(&mut Vec<String>), cx: &mut Context<Self>) {
        if let Some(got) = &mut self.adding.got {
            change(&mut got.picked);
        }
        cx.notify();
    }

    /// 看没装的一个的内容，`file` 先看哪个。
    fn preview(&self, name: &str, file: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(got) = &self.adding.got else {
            return;
        };
        let ask = json!({ "key": got.fetched.key, "name": name });
        self.text_dialog(name.to_string(), ask, file, window, cx);
    }

    fn pick_row(
        &self,
        at: usize,
        one: &SkillFound,
        many: bool,
        got: &Got,
        off: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = Look::of(cx);
        let on = got.picked.contains(&one.name);
        let tick = many.then(|| {
            let live = !off && one.bad.is_empty();
            let name = one.name.clone();
            ui::check_box(("skill-pick", at), Some(on), live, cx)
                .test_support()
                .aria_label(one.name.clone())
                .aria_selected(on)
                .mt(px(6.))
                .when(live, |tick| {
                    tick.on_click(cx.listener(move |this, _, _, cx| {
                        this.pick(
                            |picked| match picked.iter().position(|one| *one == name) {
                                Some(at) => drop(picked.remove(at)),
                                None => picked.push(name.clone()),
                            },
                            cx,
                        )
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
        let open: OpenFile = {
            let (page, name) = (cx.entity().downgrade(), one.name.clone());
            Rc::new(move |file: &str, window: &mut Window, cx: &mut App| {
                page.update(cx, |page, cx| page.preview(&name, file, window, cx))
                    .ok();
            })
        };
        let id = format!("skill-pick-at-{at}");
        let list = findings(id, &one.findings, Some(open), cx);
        let words = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(3.))
            .line_height(px(18.))
            .child(
                h_flex()
                    .min_w_0()
                    .items_baseline()
                    .gap(px(8.))
                    .child(
                        ui::clipped(("skill-pick-name", at), one.name.clone())
                            .flex_shrink(1.)
                            .text_size(ui::text_px(13.5)),
                    )
                    .children(small(&one.size, look.muted).map(|size| size.flex_none())),
            )
            .children(small(&one.about, look.muted))
            .children(small(&one.bad, look.warning))
            .children(small(&one.warn, look.warning))
            .children(list);
        let name = one.name.clone();
        let see = prefs::button(("skill-pick-open", at), tr("查看内容"))
            .flex_none()
            .on_click(cx.listener(move |this, _, window, cx| this.preview(&name, "", window, cx)));
        prefs::list_row(("skill-pick-row", at), cx)
            .test_support()
            .aria_label(one.name.clone())
            .items_start()
            .py(px(12.))
            .children(tick)
            .child(tile(&one.mark, 28., cx))
            .child(words)
            .child(see)
            .into_any_element()
    }
}

fn bad_strip(why: &str, cx: &App) -> AnyElement {
    let text = div()
        .id("skill-bad")
        .test_support()
        .aria_label(why.to_string())
        .flex_1()
        .min_w_0()
        .whitespace_normal()
        .child(why.to_string());
    lay::strip(IconName::CircleX, cx.theme().danger, cx)
        .mb(px(12.))
        .child(text)
        .into_any_element()
}
