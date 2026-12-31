//! 「添加技能」「添加 MCP 服务」里按来源分的几段（同网页 `shelf.tsx`）：上面一排来源，下面一段一个。一个来源问一次、一起
//! 问，回来一个画一次。分段、计数、写什么字由 [`fr_front::sources`] 定，这里只画、只问；点了哪一个交给主人
//! （[`ShelfEvent`]）。

use std::collections::HashMap;
use std::sync::Weak;
use std::time::Duration;

use fr_channel::Connection;
use fr_core::i18n::tr;
use fr_core::mcp_market::Listed;
use fr_core::skills::Fetch;
use fr_core::source::{Ask, Items, Kind, ListAsk, Source, What, method};
use fr_front::sources::{self, Got, Have, SrcPage, SrcRow, SrcSection};
use fr_ui::app_state::AppState;
use fr_ui::lay::{self, Look};
use fr_ui::logo::tile;
use fr_ui::strip::{Card, Chosen, Strip};
use fr_ui::ui::Faces as _;
use fr_ui::{prefs, ui};
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::json;

/// 停手多久才去问
const PAUSE: Duration = Duration::from_millis(300);
/// 卡片最窄多宽：放不下就少一列
const CARD: f32 = 260.;
const GAP: f32 = 10.;

/// 主人每次画之前交进来的。
#[derive(Default)]
pub(crate) struct ShelfGive {
    /// 装着的、加了的
    pub have: Have,
    pub off: bool,
    /// 正在取的技能：它的按钮转着，别的先不能点
    pub busy: Option<Fetch>,
    /// 没搜、看着「全部」时下面还有别的（[`Shelf::resting`]）：不写「暂无内容」
    pub rest: bool,
}

/// 点了一个。
pub(crate) enum ShelfEvent {
    Skill(Fetch),
    Service(Box<Listed>),
}

/// 问的是哪个词、哪个来源。
type Key = (String, String);

pub(crate) struct Shelf {
    app: Entity<AppState>,
    /// 哪台主机
    key: String,
    what: What,
    give: ShelfGive,
    /// 各个来源；还没读到是 None
    list: Option<Vec<Source>>,
    /// 没读到的原因
    error: Option<String>,
    /// 框里写着的；停手以后才换成 `query`
    typed: String,
    typing: Option<Task<()>>,
    /// 照着问的词
    query: String,
    /// 选中的来源；空的是全部
    picked: String,
    /// 问到的，按词记着：换回来不用再问
    got: HashMap<Key, Items>,
    /// 正在问的；换了词的丢掉，回来的不要
    flying: HashMap<Key, Task<()>>,
    /// 下一页没取成的原因
    stuck: HashMap<Key, String>,
    tabs: Entity<Strip>,
    seen: Option<(Weak<Connection>, u64)>,
    _heard: [Subscription; 2],
}

impl EventEmitter<ShelfEvent> for Shelf {}

impl Shelf {
    pub(crate) fn new(
        app: Entity<AppState>,
        key: &str,
        what: What,
        cx: &mut Context<Self>,
    ) -> Self {
        let tabs = cx.new(|cx| Strip::tabs("shelf-tab", cx));
        let heard = [
            cx.subscribe(&tabs, |this: &mut Self, _, Chosen(url), cx| {
                this.pick(url, cx)
            }),
            cx.observe(&app, |this: &mut Self, _, cx| this.follow(cx)),
        ];
        let mut shelf = Self {
            app,
            key: key.to_string(),
            what,
            give: ShelfGive::default(),
            list: None,
            error: None,
            typed: String::new(),
            typing: None,
            query: String::new(),
            picked: String::new(),
            got: HashMap::new(),
            flying: HashMap::new(),
            stuck: HashMap::new(),
            tabs,
            seen: None,
            _heard: heard,
        };
        shelf.follow(cx);
        shelf
    }

    pub(crate) fn give(&mut self, give: ShelfGive) {
        self.give = give;
    }

    /// 没在搜、看着「全部」。
    pub(crate) fn resting(&self) -> bool {
        self.query.is_empty() && self.whole()
    }

    fn whole(&self) -> bool {
        let known = |url: &str| self.list.iter().flatten().any(|one| one.url == url);
        self.picked.is_empty() || (self.picked != sources::COMMON && !known(&self.picked))
    }

    /// 搜 `text`；清空了的马上就是。
    pub(crate) fn search(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.typed == text {
            return;
        }
        self.typed = text.to_string();
        if text.is_empty() {
            self.typing = None;
            return self.turn_to(String::new(), cx);
        }
        let text = text.to_string();
        self.typing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            this.update(cx, |this, cx| this.turn_to(text, cx)).ok();
        }));
    }

    fn turn_to(&mut self, query: String, cx: &mut Context<Self>) {
        self.flying.retain(|(own, _), _| *own == query);
        self.query = query;
        self.ask(cx);
        cx.notify();
    }

    fn pick(&mut self, url: &str, cx: &mut Context<Self>) {
        self.picked = url.to_string();
        self.ask(cx);
        cx.notify();
    }

    fn conn(&self, cx: &App) -> Option<std::sync::Arc<Connection>> {
        self.app.read(cx).live_conn(&self.key)
    }

    /// 重新连上了、同步过来新的：名单再读一遍，断开时没问成的再问。
    fn follow(&mut self, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let Some(conn) = app.live_conn(&self.key) else {
            return cx.notify();
        };
        let turn = app.machine(&self.key).map_or(0, |own| own.store.sync);
        let now = std::sync::Arc::downgrade(&conn);
        let same = |(old, at): &(Weak<Connection>, u64)| old.ptr_eq(&now) && *at == turn;
        if self.seen.as_ref().is_some_and(same) {
            return;
        }
        self.seen = Some((now, turn));
        self.got.retain(|_, items| items.error.is_empty());
        // 旧版主机没有名单：只有「常用」
        if !conn.can(fr_core::protocol::CAP_SOURCES) {
            self.list = Some(Vec::new());
            return cx.notify();
        }
        let ask = conn.mcp::<Vec<Source>>(method::LIST, json!(ListAsk::default()));
        cx.spawn(async move |this, cx| {
            let got = ask.await;
            this.update(cx, |this, cx| {
                match got {
                    Ok(list) => (this.list, this.error) = (Some(list), None),
                    Err(err) => this.error = Some(format!("{err:#}")),
                }
                this.ask(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn asks(&self) -> Vec<Ask> {
        let list = self.list.as_deref().unwrap_or_default();
        sources::asks(self.what, list, &self.query, &self.picked)
    }

    /// 现在要的几个里还没问过的，一起问。
    fn ask(&mut self, cx: &mut Context<Self>) {
        for ask in self.asks() {
            let key = (ask.query.clone(), ask.url.clone());
            if !self.got.contains_key(&key) && !self.flying.contains_key(&key) {
                self.send(key, ask, cx);
            }
        }
    }

    fn send(&mut self, key: Key, ask: Ask, cx: &mut Context<Self>) {
        let Some(conn) = self.conn(cx) else { return };
        let more = !ask.next.is_empty();
        let ask = conn.mcp::<Items>(method::ITEMS, json!(ask));
        let own = key.clone();
        let task = cx.spawn(async move |this, cx| {
            let got = ask.await.map_err(|err| format!("{err:#}"));
            this.update(cx, |this, cx| {
                this.flying.remove(&own);
                match (got, more) {
                    (Ok(items), true) => {
                        sources::append(this.got.entry(own).or_default(), items);
                    }
                    (Err(why), true) => drop(this.stuck.insert(own, why)),
                    (got, false) => {
                        let items = got.unwrap_or_else(|error| Items {
                            error,
                            ..Items::default()
                        });
                        this.got.insert(own, items);
                    }
                }
                cx.notify();
            })
            .ok();
        });
        self.flying.insert(key, task);
        cx.notify();
    }

    /// 来源 `url` 现在问的那一次。
    fn ask_of(&self, url: &str) -> Option<(Key, Ask)> {
        let ask = self.asks().into_iter().find(|ask| ask.url == url)?;
        Some(((ask.query.clone(), ask.url.clone()), ask))
    }

    /// 没读成的那个再取一遍。
    fn again(&mut self, url: &str, cx: &mut Context<Self>) {
        let Some((key, ask)) = self.ask_of(url) else {
            return;
        };
        self.got.remove(&key);
        let refresh = true;
        self.send(key, Ask { refresh, ..ask }, cx);
    }

    /// 来源 `url` 的下一页。
    fn next(&mut self, url: &str, next: &str, cx: &mut Context<Self>) {
        let Some((key, ask)) = self.ask_of(url) else {
            return;
        };
        if !self.flying.contains_key(&key) {
            self.stuck.remove(&key);
            let next = next.to_string();
            self.send(key, Ask { next, ..ask }, cx);
        }
    }

    fn answers(&self) -> Vec<Got> {
        let asks = self.asks().into_iter();
        asks.filter_map(|ask| {
            let items = self.got.get(&(ask.query, ask.url.clone()))?.clone();
            Some(Got {
                url: ask.url,
                items,
            })
        })
        .collect()
    }

    fn take(&mut self, url: &str, index: u32, cx: &mut Context<Self>) {
        let got = self.answers();
        let event = match self.what {
            What::Skill => sources::skill_at(&got, url, index).map(ShelfEvent::Skill),
            What::Mcp => sources::service_at(&got, &self.query, url, index)
                .map(|one| ShelfEvent::Service(Box::new(one))),
        };
        if let Some(event) = event {
            cx.emit(event);
        }
    }

    // ---------- 画 ----------

    fn act(
        &self,
        at: usize,
        row: &SrcRow,
        got: &[Got],
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !row.able {
            return lay::cell(look)
                .id(("shelf-has", at))
                .test_support()
                .aria_label(row.act.clone())
                .child(row.act.clone())
                .into_any_element();
        }
        let busy = self.give.busy.is_some()
            && self.give.busy == sources::skill_at(got, &row.url, row.index);
        let (url, index) = (row.url.clone(), row.index);
        prefs::button(("shelf-add", at), row.act.clone())
            .flex_none()
            .loading(busy)
            .disabled(self.give.off || self.give.busy.is_some())
            .on_click(cx.listener(move |this, _, _, cx| this.take(&url, index, cx)))
            .into_any_element()
    }

    /// 技能一行一个：名称、哪个仓库的，下面是说明。
    fn skill(
        &self,
        at: usize,
        row: &SrcRow,
        got: &[Got],
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let words = v_flex()
            .flex_1()
            .min_w_0()
            .child(
                h_flex()
                    .min_w_0()
                    .gap(px(8.))
                    .child(
                        ui::clipped(("shelf-name", at), row.name.clone())
                            .flex_shrink(1.)
                            .text_size(ui::text_px(13.5)),
                    )
                    .child(
                        ui::clipped(("shelf-at", at), row.at.clone())
                            .flex_shrink(2.)
                            .text_size(ui::text_px(12.))
                            .text_color(look.muted),
                    ),
            )
            .when(!row.about.is_empty(), |words| {
                words.child(
                    ui::clipped(("shelf-about", at), row.about.clone())
                        .text_size(ui::text_px(12.))
                        .text_color(look.muted),
                )
            });
        prefs::list_row(("shelf-row", at), cx)
            .test_support()
            .aria_label(row.name.clone())
            .child(tile(&row.mark, 28., cx))
            .child(words)
            .child(self.act(at, row, got, look, cx))
            .into_any_element()
    }

    /// 目录里的服务写全：不知道是谁的，要看清连哪里、运行什么。
    fn service(
        &self,
        at: usize,
        row: &SrcRow,
        got: &[Got],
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
        let site = (!row.site.is_empty()).then(|| {
            let site = row.site.clone();
            prefs::button(("shelf-site", at), tr("打开项目网页"))
                .flex_none()
                .on_click(move |_, _, cx| cx.open_url(&site))
        });
        let words = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(3.))
            .line_height(px(18.))
            .child(ui::clipped(("shelf-name", at), row.name.clone()).text_size(ui::text_px(13.5)))
            .children(small(&row.about))
            .children(small(&row.at).map(|at| at.font_family(fr_ui::fonts::mono())));
        prefs::list_row(("shelf-row", at), cx)
            .test_support()
            .aria_label(row.name.clone())
            .items_start()
            .py(px(12.))
            .child(tile(&row.mark, 28., cx))
            .child(words)
            .child(self.act(at, row, got, look, cx))
            .children(site)
            .into_any_element()
    }

    /// 别的服务一块一张卡片。
    fn card(
        &self,
        at: usize,
        row: &SrcRow,
        got: &[Got],
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let below = match row.about.is_empty() {
            true => row.at.clone(),
            false => row.about.clone(),
        };
        let tip: Vec<&str> = [row.about.as_str(), row.at.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect();
        let tip = SharedString::from(tip.join("\n"));
        let words = v_flex()
            .id(("shelf-row", at))
            .test_support()
            .aria_label(row.name.clone())
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .truncate()
                    .text_size(ui::text_px(13.5))
                    .child(row.name.clone()),
            )
            .child(
                div()
                    .truncate()
                    .text_size(ui::text_px(12.))
                    .text_color(look.muted)
                    .child(below),
            )
            .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx));
        h_flex()
            .min_w_0()
            .h(px(60.))
            .px(px(12.))
            .gap(px(11.))
            .rounded(px(12.))
            .card_face(cx)
            .child(tile(&row.mark, 28., cx))
            .child(words)
            .child(self.act(at, row, got, look, cx))
            .into_any_element()
    }

    /// 一段：标题，各个，还有的、没读成的放在右边。`first` 是头一个排第几。
    fn section(
        &self,
        (nth, first): (usize, usize),
        section: &SrcSection,
        got: &[Got],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = Look::of(cx);
        let id = section.id.clone();
        let side = match (section.warn, section.more.is_empty()) {
            (true, _) => Some(
                prefs::button(("shelf-again", nth), tr("重试"))
                    .disabled(self.conn(cx).is_none())
                    .on_click(cx.listener(move |this, _, _, cx| this.again(&id, cx))),
            ),
            (false, false) => Some(
                prefs::button(("shelf-more", nth), section.more.clone())
                    .on_click(cx.listener(move |this, _, _, cx| this.pick(&id, cx))),
            ),
            _ => None,
        };
        let note = (!section.note.is_empty()).then(|| {
            ui::clipped(("shelf-note", nth), section.note.clone())
                .test_support()
                .aria_label(section.note.clone())
                .when(section.warn, |note| note.text_color(look.warning))
        });
        let title = ui::clipped(("shelf-title", nth), section.title.clone())
            .test_support()
            .aria_label(section.title.clone())
            .text_color(look.fg);
        let head = h_flex()
            .w_full()
            .min_h(px(26.))
            .mb(px(4.))
            .gap(px(8.))
            .text_size(ui::text_px(12.))
            .text_color(look.muted)
            .child(title)
            .children(note)
            .child(div().flex_1())
            .children(side);
        let rows = section.rows.iter().zip(first..);
        let body = match (section.busy, self.what) {
            (true, _) => {
                let text = match self.query.is_empty() {
                    true => tr("正在读取…"),
                    false => tr("正在搜索…"),
                };
                Some(prefs::list([waiting(text, look)], cx))
            }
            _ if section.rows.is_empty() => None,
            (_, What::Skill) => {
                let rows: Vec<_> = rows
                    .map(|(row, at)| self.skill(at, row, got, look, cx))
                    .collect();
                Some(prefs::list(rows, cx))
            }
            (_, What::Mcp) if self.written(&section.id) => {
                let rows: Vec<_> = rows
                    .map(|(row, at)| self.service(at, row, got, look, cx))
                    .collect();
                Some(prefs::list(rows, cx))
            }
            (_, What::Mcp) => {
                let cards: Vec<_> = rows
                    .map(|(row, at)| self.card(at, row, got, look, cx))
                    .collect();
                let grid = div().grid().grid_cols(self.columns(window, cx));
                Some(grid.gap(px(GAP)).w_full().children(cards))
            }
        };
        let next = (!section.next.is_empty()).then(|| self.more(nth, section, look, cx));
        v_flex()
            .w_full()
            .flex_none()
            .mb(px(18.))
            .child(head)
            .children(body)
            .children(next)
            .into_any_element()
    }

    /// MCP 目录里的：写全。
    fn written(&self, url: &str) -> bool {
        let mut all = self.list.iter().flatten();
        all.any(|one| one.url == url && one.kind == Kind::Registry)
    }

    /// 卡片排几列。
    fn columns(&self, window: &Window, cx: &App) -> u16 {
        let viewport = window.viewport_size().width.as_f32();
        let side = fr_ui::side_split::sidebar_open(&self.app.read(cx).settings.layout, viewport);
        let room = (viewport - side - 48.).clamp(1., prefs::WIDE);
        ((room + GAP) / (CARD + GAP)).max(1.) as u16
    }

    /// 列到底了：露出来就取下一页；没取成的写原因、给「重试」。
    fn more(
        &self,
        nth: usize,
        section: &SrcSection,
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (url, next) = (section.id.clone(), section.next.clone());
        if let Some(why) = self.stuck.get(&(self.query.clone(), url.clone())) {
            let again = prefs::button(("shelf-next", nth), tr("重试"))
                .on_click(cx.listener(move |this, _, _, cx| this.next(&url, &next, cx)));
            return h_flex()
                .px(px(16.))
                .py(px(10.))
                .gap(px(10.))
                .text_size(ui::text_px(13.))
                .text_color(look.danger)
                .child(div().min_w_0().whitespace_normal().child(why.clone()))
                .child(again)
                .into_any_element();
        }
        let this = cx.entity().downgrade();
        let seen = canvas(
            move |bounds, window, _| window.content_mask().bounds.intersects(&bounds),
            move |_, shown, window, cx| {
                if shown {
                    window.defer(cx, move |_, cx| {
                        this.update(cx, |this, cx| this.next(&url, &next, cx)).ok();
                    });
                }
            },
        );
        div()
            .relative()
            .child(waiting(tr("正在读取…"), look))
            .child(seen.absolute().inset_0())
            .into_any_element()
    }
}

fn waiting(text: &'static str, look: Look) -> AnyElement {
    h_flex()
        .w_full()
        .px(px(16.))
        .py(px(12.))
        .gap(px(10.))
        .text_size(ui::text_px(13.))
        .text_color(look.muted)
        .child(fr_ui::marks::sticks(14.))
        .child(text)
        .into_any_element()
}

impl Render for Shelf {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = v_flex().w_full();
        let Some(list) = &self.list else {
            let text = match &self.error {
                Some(why) => why.clone(),
                None if self.conn(cx).is_none() => tr("主机未连接").to_string(),
                None => tr("正在读取…").to_string(),
            };
            return body.child(prefs::list([prefs::nothing(text, cx)], cx));
        };
        let got = self.answers();
        let SrcPage {
            tabs,
            sections,
            empty,
            elsewhere,
        } = sources::page(
            self.what,
            list,
            &got,
            &self.query,
            &self.picked,
            &self.give.have,
        );
        let now = tabs.iter().find(|tab| tab.on);
        let now = now.map_or(String::new(), |tab| tab.id.clone());
        let ranged = !tabs.is_empty();
        let cards = tabs.into_iter().map(|tab| Card {
            key: tab.id,
            name: tab.name.into(),
            count: tab.count.into(),
            ..Card::default()
        });
        let cards = cards.collect();
        self.tabs.update(cx, |tabs, _| tabs.give(cards, &now));
        let mut first = 0;
        let mut parts = Vec::new();
        for (nth, section) in sections.iter().enumerate() {
            parts.push(self.section((nth, first), section, &got, window, cx));
            first += section.rows.len();
        }
        let none = !empty.is_empty() && !(self.give.rest && self.resting());
        let none = none.then(|| {
            let whole = (!elsewhere.is_empty()).then(|| {
                prefs::button("shelf-elsewhere", elsewhere)
                    .on_click(cx.listener(|this, _, _, cx| this.pick("", cx)))
            });
            let said = h_flex()
                .id("shelf-empty")
                .test_support()
                .aria_label(empty.clone())
                .child(prefs::nothing(empty, cx))
                .children(whole);
            prefs::list([said.into_any_element()], cx)
        });
        body.when(ranged, |body| {
            body.child(div().mb(px(14.)).child(self.tabs.clone()))
        })
        .children(parts)
        .children(none)
    }
}
