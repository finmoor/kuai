//! 「添加技能」：一个框，粘贴仓库地址、写主机上的目录，或者在各个来源里搜（[`Shelf`]）；没搜的下面列几个常用的仓库。取回来
//! 以后换成选哪几个的那一页：看过内容、要留意的几处，再装。

use std::rc::Rc;

use fr_core::skills::{Add, Fetch, Fetched};
use fr_core::source::What;
use fr_front::skills::{SkillFound, SkillPick, SkillSource};
use fr_front::sources::Have;
use fr_ui::leave;
use gpui_kit::component::input::{InputEvent, InputState};

use super::reader::{OpenFile, findings};
use super::*;
use crate::mcp_page::{counted, find_field};
use crate::memory_page::Host;
use crate::shelf::{self, ShelfEvent, ShelfGive};
use crate::source_page;
use crate::ways::ways;

#[derive(Default)]
pub(super) struct Adding {
    find: Option<(Entity<InputState>, Subscription)>,
    /// 按来源分的几段
    shelf: Option<(Entity<shelf::Shelf>, Subscription)>,
    /// 正在取哪一个（源、只要的那个）；改了框里的字就丢掉
    fetching: Option<(Fetch, Task<()>)>,
    /// 没取到的原因
    bad: Option<String>,
    got: Option<Got>,
}

/// 取回来、还没装的一批。
struct Got {
    source: String,
    fetched: Fetched,
    /// 装完回清单；从来源里点的留在添加页，那一行变成「已安装」
    home: bool,
    picked: Vec<String>,
    /// 主机上的文件夹里的：留在原处
    stay: bool,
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
                    let query = skills::typed(&this.typed(cx)).query;
                    if let Some((shelf, _)) = &this.adding.shelf {
                        shelf.update(cx, |shelf, cx| shelf.search(&query, cx));
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    let source = skills::typed(&this.typed(cx)).source;
                    if !source.is_empty() {
                        this.fetch(whole(source), true, cx);
                    }
                }
                _ => {}
            },
        );
        find.update(cx, |find, cx| find.focus(window, cx));
        self.adding.find = Some((find, heard));
        let (app, key) = (self.app.clone(), self.key.clone());
        let shelf = cx.new(|cx| shelf::Shelf::new(app, &key, What::Skill, cx));
        let taken = cx.subscribe(&shelf, |this, _, event: &ShelfEvent, cx| {
            if let ShelfEvent::Skill(fetch) = event {
                this.fetch(fetch.clone(), false, cx);
            }
        });
        self.adding.shelf = Some((shelf, taken));
    }

    /// 「从此主机添加…」：选一个文件夹，看里面有哪些。
    fn add_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host = Host::new(self.app.clone(), &self.key);
        let page = cx.entity().downgrade();
        source_page::pick_folder(&host, String::new(), window, cx, move |dir, _, cx| {
            page.update(cx, |page, cx| page.fetch(whole(dir), true, cx))
                .ok();
        });
    }

    /// 框里写着的。
    fn typed(&self, cx: &App) -> String {
        let find = self.adding.find.as_ref();
        find.map_or(String::new(), |(find, _)| find.read(cx).value().to_string())
    }

    /// 取来看有哪些；`home` 是装完回清单。
    fn fetch(&mut self, fetch: Fetch, home: bool, cx: &mut Context<Self>) {
        if self.adding.fetching.is_some() || !self.live(cx) {
            return;
        }
        self.adding.bad = None;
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
                        let ways = skills::adding(&source);
                        this.adding.got = Some(Got {
                            source,
                            fetched,
                            home,
                            picked,
                            stay: ways.first().is_some_and(|way| way.stay),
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

    /// 装选着的几个。
    fn install(&mut self, anyway: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(got) = (self.adding.got.as_mut()).filter(|got| !got.waiting) else {
            return;
        };
        (got.waiting, got.bad) = (true, None);
        let ask = json!(Add {
            key: got.fetched.key.clone(),
            names: got.picked.clone(),
            anyway,
            stay: got.stay,
        });
        let (home, key) = (got.home, got.fetched.key.clone());
        cx.notify();
        let ask = self.call::<Shelf>(method::ADD, ask, cx);
        leave::wait(ask, window, cx, move |this, got, window, cx| {
            // 等的时候返回了、又看着别的来源的，不动它
            let here = this.adding.got.as_mut();
            let here = here.filter(|now| now.fetched.key == key);
            match (got, here) {
                (Ok(shelf), here) => {
                    let here = here.is_some();
                    this.put(shelf);
                    match home {
                        _ if !here => {}
                        true => this.home(cx),
                        false => this.adding.got = None,
                    }
                }
                (Err(why), Some(now)) => (now.waiting, now.bad) = (false, Some(why)),
                (Err(why), None) => {
                    window.push_notification(fr_ui::failure::from_text(&why), cx);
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
        let conn = self.app.read(cx).live_conn(&self.key);
        let sources = source_page::has(conn.as_deref()).then(|| {
            lay::aside("skill-sources", trc("列表", "来源"))
                .on_click(|_, _, cx| source_page::open(cx))
        });
        let folder = lay::aside("skill-folder", tr("从此主机添加…"))
            .disabled(off || self.adding.fetching.is_some())
            .on_click(cx.listener(|this, _, window, cx| this.add_folder(window, cx)));
        let buttons = h_flex()
            .flex_none()
            .gap(px(6.))
            .children(sources)
            .child(folder);
        let head = lay::back_head(back, tr("添加技能"), "", buttons, cx);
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
        } else if let Some((shelf, _)) = &self.adding.shelf {
            let shelf = shelf.clone();
            let give = ShelfGive {
                have: Have::of(self.shelf.as_ref(), None),
                off,
                busy: (self.adding.fetching.as_ref()).map(|(fetch, _)| fetch.clone()),
                rest: true,
            };
            shelf.update(cx, |shelf, _| shelf.give(give));
            let resting = shelf.read(cx).resting();
            parts.push(shelf.into_any_element());
            if resting {
                parts.push(self.render_sources(off, cx));
            }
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
            .on_click(cx.listener(move |this, _, _, cx| this.fetch(fetch.clone(), true, cx)))
    }

    /// 框里写的是地址、目录。
    fn render_source(&self, source: String, off: bool, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let fetch = whole(source.clone());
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
                let fetch = whole(source.clone());
                prefs::list_row(("skill-common", at), cx)
                    .test_support()
                    .aria_label(source.clone())
                    .child(tile(&mark, 28., cx))
                    .child(named(
                        ("skill-common-name", at),
                        &by,
                        &[],
                        "",
                        &source,
                        look,
                    ))
                    .child(self.fetch_button(("skill-common-open", at), tr("查看"), fetch, off, cx))
                    .into_any_element()
            })
            .collect();
        let title = tr("常用来源").into();
        prefs::section(Some(title), prefs::list(rows, cx), cx).into_any_element()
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
        let where_to = skills::adding(&got.source);
        if !where_to.is_empty() {
            let list = where_to.into_iter();
            let list = list.map(|way| (way.stay, way.title, way.note));
            let pick = |this: &mut Self, stay| {
                if let Some(got) = &mut this.adding.got {
                    got.stay = stay;
                }
            };
            let ways = ways("skill-add-way", list, &got.stay, pick, cx);
            let card = prefs::card([prefs::free(ways).into_any_element()], cx);
            parts.push(prefs::section(Some(tr("位置").into()), card, cx).into_any_element());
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

/// 整个来源，不挑哪一个。
fn whole(source: String) -> Fetch {
    Fetch {
        source,
        ..Fetch::default()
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
