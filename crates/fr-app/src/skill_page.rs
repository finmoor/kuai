//! 「管理此主机 → 技能」（同网页 `ManageSkills.tsx`）：内容只有一份，各程序目录里是指向它的链接。清单、单个技能在这里，
//! 按来源分的组、各程序自有的和接管在 `own`，添加页在 `add`，看内容的在 `reader`，确认、更改、更新的对话框在 `dialogs`。
//!
//! 写什么字、点了是什么都由 [`fr_front::skills`] 定，这里只画、只调接口：改动都回改完以后的整份 [`Shelf`]，整个换掉。

use std::rc::Rc;
use std::sync::Weak;

use fr_channel::Connection;
use fr_core::i18n::{tr, trc};
use fr_core::protocol::CAP_SKILL_LIB;
use fr_core::skills::{Shelf, Switch as Turn, method};
use fr_core::tf;
use fr_front::skills::{
    self, SkillAct, SkillAsk, SkillLook, SkillOne, SkillOwn, SkillRow, SkillSeat, SkillSide,
};
use fr_ui::app_state::AppState;
use fr_ui::lay::{self, Look};
use fr_ui::logo::{logo, tile};
use fr_ui::{prefs, ui};
use futures::lock::Mutex;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::by_host::{ByHost, HostPick, Part, Words};
use crate::mcp_page::{chip, code_text};

mod add;
mod dialogs;
mod own;
mod reader;

use reader::Reader;

/// 开着哪一页。
#[derive(Clone, Default, PartialEq, Eq)]
enum At {
    #[default]
    List,
    /// 哪个技能
    One(String),
    Add,
}

pub struct SkillsPage {
    app: Entity<AppState>,
    /// 哪台主机
    key: String,
    /// 读到的；读到之前留着上次的
    shelf: Option<Shelf>,
    /// 没读到的原因
    error: Option<String>,
    /// 正在问有没有新版
    checking: bool,
    /// 正在更新哪几个
    updating: Vec<String>,
    /// 离开这一页几次了：全部更新到一半走开的，不再弹框
    went: usize,
    /// 读和改一个一个来：后点的不会先到
    order: Rc<Mutex<()>>,
    /// 有一次读排着，还没开始
    queued: bool,
    /// 照哪条连接、同步的情况变过几次时读的：变了就再读
    seen: Option<(Weak<Connection>, u64)>,
    at: At,
    /// 单个技能那一页上的内容，和它是哪一版的
    reader: Option<(String, Entity<Reader>)>,
    adding: add::Adding,
    /// 各台主机；自己就是别的主机的那一份时没有
    by: Option<ByHost<SkillsPage>>,
    _watch: Subscription,
}

impl SkillsPage {
    pub fn new(
        app: Entity<AppState>,
        key: &str,
        pick: Entity<HostPick>,
        cx: &mut Context<Self>,
    ) -> Self {
        let by = ByHost::new(&app, key, CAP_SKILL_LIB, pick, cx);
        let mut page = Self::on(app, key, cx);
        page.by = Some(by);
        page
    }

    /// 只有主机 `key` 上的。
    fn on(app: Entity<AppState>, key: &str, cx: &mut Context<Self>) -> Self {
        let watch = cx.observe(&app, |this: &mut Self, _, cx| this.follow(cx));
        let mut page = Self {
            app,
            key: key.to_string(),
            shelf: None,
            error: None,
            checking: false,
            updating: Vec::new(),
            went: 0,
            order: Rc::default(),
            queued: false,
            seen: None,
            at: At::List,
            reader: None,
            adding: add::Adding::default(),
            by: None,
            _watch: watch,
        };
        page.follow(cx);
        page
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    /// 左栏写的：几个、要人处理的（写在点上）。
    pub fn side(&self) -> Option<SkillSide> {
        self.shelf.as_ref().map(skills::side)
    }

    /// 回到清单。
    pub fn home(&mut self, cx: &mut Context<Self>) {
        self.at = At::List;
        self.reader = None;
        self.adding = add::Adding::default();
        for peer in self.by.iter().flat_map(ByHost::peers) {
            peer.update(cx, |peer, cx| peer.home(cx));
        }
        cx.notify();
    }

    /// 离开这一页：标着「新增」的看过了，不再标。
    pub fn left(&mut self, cx: &mut Context<Self>) {
        self.went += 1;
        let rows = self.shelf.iter().flat_map(|shelf| &shelf.skills);
        let names: Vec<String> = rows
            .filter(|row| row.skill.fresh)
            .map(|row| row.skill.name.clone())
            .collect();
        if names.is_empty() || !self.live(cx) {
            return;
        }
        let ask = self.call::<Shelf>(method::SEEN, json!({ "names": names }), cx);
        cx.spawn(async move |this, cx| {
            if let Ok(shelf) = ask.await {
                this.update(cx, |this, cx| {
                    this.put(shelf);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn show(&mut self, name: &str, cx: &mut Context<Self>) {
        self.at = At::One(name.to_string());
        self.reader = None;
        cx.notify();
    }

    fn live(&self, cx: &App) -> bool {
        self.app.read(cx).live_conn(&self.key).is_some()
    }

    /// 重新连上了、同步过来新的（会话里的 AI 加的也算）：再读一遍。
    fn follow(&mut self, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let Some(conn) = app.live_conn(&self.key) else {
            // 上面的按钮要变灰
            return cx.notify();
        };
        let turn = app.machine(&self.key).map_or(0, |own| own.store.sync);
        let now = std::sync::Arc::downgrade(&conn);
        let old = self.seen.as_ref();
        let same_conn = old.is_some_and(|(old, _)| old.ptr_eq(&now));
        if same_conn && old.is_some_and(|(_, at)| *at == turn) {
            return;
        }
        if !same_conn {
            self.reader = None;
        }
        self.seen = Some((now, turn));
        self.load(cx);
    }

    pub fn load(&mut self, cx: &mut Context<Self>) {
        if self.queued || !self.live(cx) {
            return;
        }
        self.queued = true;
        let order = self.order.clone();
        cx.spawn(async move |this, cx| {
            let one = order.lock().await;
            // 开始读了：这以后又变了的，另排一次
            let ask = this.update(cx, |this, cx| {
                this.queued = false;
                let conn = this.app.read(cx).live_conn(&this.key);
                conn.map(|conn| conn.mcp::<Shelf>(method::LIST, json!({})))
            });
            let Ok(Some(ask)) = ask else { return };
            let got = ask.await.map_err(|err| format!("{err:#}"));
            drop(one);
            this.update(cx, |this, cx| {
                match got {
                    Ok(shelf) => this.put(shelf),
                    Err(why) => this.error = Some(why),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 让主机做一件事。要连网的可能等很久，不排在里面；只看的也不用排。
    fn call<T: DeserializeOwned + Send + 'static>(
        &self,
        method: &'static str,
        params: Value,
        cx: &App,
    ) -> impl Future<Output = Result<T, String>> + 'static + use<T> {
        let conn = self.app.read(cx).live_conn(&self.key);
        let order = self.order.clone();
        async move {
            let conn = conn.ok_or_else(|| tr("主机未连接").to_string())?;
            let ordered = matches!(
                method,
                method::ADD
                    | method::SWITCH
                    | method::ALLOW
                    | method::REMOVE
                    | method::ADOPT
                    | method::DROP
                    | method::MEND
                    | method::SEEN
            );
            let _one = match ordered {
                true => Some(order.lock().await),
                false => None,
            };
            let got = conn.mcp(method, params).await;
            got.map_err(|err| format!("{err:#}"))
        }
    }

    /// 换上主机回的；看着的那个没了（在这里、别处删了）就回清单。
    fn put(&mut self, shelf: Shelf) {
        if let At::One(name) = &self.at
            && !shelf.skills.iter().any(|row| row.skill.name == *name)
        {
            self.at = At::List;
        }
        self.shelf = Some(shelf);
        self.error = None;
    }

    /// 一个改动的结果：没成的说原因，再读一遍。
    fn took(
        &mut self,
        got: Result<Shelf, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        cx.notify();
        match got {
            Ok(shelf) => {
                self.put(shelf);
                true
            }
            Err(why) => {
                window.push_notification(fr_ui::failure::from_text(&why), cx);
                self.load(cx);
                false
            }
        }
    }

    /// 做一个改动，完了做 `then`（成没成）。
    fn change(
        &mut self,
        method: &'static str,
        params: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let ask = self.call(method, params, cx);
        cx.spawn_in(window, async move |this, cx| {
            let got = ask.await;
            this.update_in(cx, |this, window, cx| {
                let done = this.took(got, window, cx);
                then(this, done, window, cx);
            })
            .ok();
        })
        .detach();
    }

    // ---------- 点了做什么 ----------

    /// 有没有新版：`names` 空着是全部。
    fn check(&mut self, names: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.checking = true;
        let ask = json!({ "names": names });
        self.change(method::CHECK, ask, window, cx, |this, _, _, _| {
            this.checking = false;
        });
        cx.notify();
    }

    /// 先确认，答应了做 `method`。
    fn ask(
        &self,
        ask: SkillAsk,
        danger: bool,
        method: &'static str,
        params: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = cx.entity().downgrade();
        ui::confirm_in(
            ask.title,
            ask.body,
            ask.action,
            danger,
            window,
            cx,
            move |window, cx| {
                let params = params.clone();
                page.update(cx, |page, cx| {
                    page.change(method, params, window, cx, |_, _, _, _| {})
                })
                .ok();
            },
        );
    }

    /// 点了一家的图标、开关；链接被人动过的先问怎么办。
    fn flip(&mut self, name: &str, seat: &SkillSeat, window: &mut Window, cx: &mut Context<Self>) {
        if seat.look == SkillLook::Lost {
            return self.mend_dialog(name, &seat.id, window, cx);
        }
        let ask = json!(Turn {
            name: name.to_string(),
            program: seat.id.clone(),
            on: !seat.on,
        });
        self.change(method::SWITCH, ask, window, cx, |_, _, _, _| {});
    }

    fn remove(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let also = fr_ui::sync::with_also(&self.app, &self.key, String::new(), cx);
        let shelf = self.shelf.as_ref();
        let Some(ask) = shelf.and_then(|shelf| skills::removal(shelf, name, &also)) else {
            return;
        };
        let params = json!({ "name": name });
        self.ask(ask, true, method::REMOVE, params, window, cx);
    }

    /// 状态旁边的按钮。
    fn act(&mut self, row: &SkillRow, window: &mut Window, cx: &mut Context<Self>) {
        let name = &row.name;
        match row.act {
            SkillAct::None => {}
            SkillAct::Allow => self.allow_dialog(name, window, cx),
            SkillAct::Update => self.update_one(name, window, cx),
            SkillAct::Changes => self.changes_dialog(name, window, cx),
            SkillAct::Mend => self.mend_dialog(name, &row.program, window, cx),
        }
    }

    // ---------- 小件 ----------

    fn act_button(
        &self,
        at: usize,
        row: &SkillRow,
        off: bool,
        cx: &mut Context<Self>,
    ) -> Option<Button> {
        if row.act == SkillAct::None {
            return None;
        }
        let busy = self.updating.contains(&row.name);
        let own = row.clone();
        Some(
            prefs::button(("skill-act", at), row.label.clone())
                .when(row.act == SkillAct::Allow, |button| button.primary())
                .flex_none()
                .loading(busy)
                .disabled(off || busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.act(&own, window, cx);
                })),
        )
    }

    /// 各家程序的图标，点一下是 `flip`。`all`：整组的，只开了几个的淡一些。
    fn seats(
        &self,
        id: String,
        seats: &[SkillSeat],
        all: bool,
        off: bool,
        cx: &mut Context<Self>,
        flip: impl Fn(&mut Self, &SkillSeat, &mut Window, &mut Context<Self>) + Clone + 'static,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let hover = theme.list_hover;
        let (link, warning) = (theme.link, theme.warning);
        let cells = seats.iter().map(|seat| {
            let shade = match seat.look {
                SkillLook::On if all && !seat.note.is_empty() => 0.55,
                SkillLook::On | SkillLook::Blocked | SkillLook::Fixed => 1.,
                SkillLook::Shared | SkillLook::Lost => 0.6,
                SkillLook::Off => 0.24,
                SkillLook::Absent => 0.1,
            };
            // 开关说的和实际不一样的，角上一个点
            let dot = match seat.look {
                SkillLook::Shared => Some(link),
                SkillLook::Blocked | SkillLook::Lost => Some(warning),
                _ => None,
            };
            let tip = SharedString::from(seat.tip.clone());
            let (flip, own) = (flip.clone(), seat.clone());
            // 没给用的去掉颜色
            let icon = logo(seat.logo.clone(), None, 15.).plain(!seat.on);
            div()
                .id(SharedString::from(format!("{id}-{}", seat.id)))
                .test_support()
                .aria_label(tip.clone())
                .aria_selected(seat.on)
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .size(px(28.))
                .rounded(px(7.))
                .opacity(shade)
                .child(icon)
                .children(dot.map(|color| {
                    let dot = div().absolute().right(px(3.)).top(px(3.)).bg(color);
                    dot.size(px(5.)).rounded_full()
                }))
                .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                .when(!off && !own::stuck(seat), |cell| {
                    cell.cursor_pointer()
                        .hover(|s| s.bg(hover).opacity(shade.max(0.7)))
                        .on_click(
                            cx.listener(move |this, _, window, cx| flip(this, &own, window, cx)),
                        )
                })
        });
        let cells: Vec<_> = cells.collect();
        h_flex()
            .id(SharedString::from(id.clone()))
            .flex_none()
            .gap(px(2.))
            // 点在图标之间、点不动的图标上：不打开这一行
            .on_click(|_, _, cx| cx.stop_propagation())
            .children(cells)
    }

    // ---------- 清单 ----------

    /// 还没读到时写什么。
    fn waiting(&self, off: bool, cx: &App) -> AnyElement {
        let text = match &self.error {
            Some(error) => error.clone(),
            None if off => tr("主机未连接").to_string(),
            None => tr("正在读取…").to_string(),
        };
        prefs::nothing(text, cx)
    }

    /// `inside`：在来源的那一组里，不再写从哪来。
    fn skill_row(
        &self,
        at: usize,
        row: &SkillRow,
        inside: bool,
        off: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = Look::of(cx);
        let name = row.name.clone();
        let act = self.act_button(at, row, off, cx);
        let seats = (!row.asked).then(|| {
            let name = name.clone();
            let id = format!("skill-seat-{at}");
            self.seats(
                id,
                &row.seats,
                false,
                off,
                cx,
                move |this, seat, window, cx| this.flip(&name, seat, window, cx),
            )
        });
        let from = if inside { "" } else { row.from.as_str() };
        let color = if row.warn { look.warning } else { look.muted };
        let state = (!row.state.is_empty()).then(|| {
            lay::cell(look)
                .id(("skill-state", at))
                .test_support()
                .aria_label(row.state.clone())
                .flex_shrink(1.)
                .max_w(px(260.))
                .text_color(color)
                .child(
                    ui::clipped(("skill-state-text", at), row.state.clone())
                        .min_w_0()
                        .flex_shrink(1.),
                )
        });
        prefs::list_row(("skill-row", at), cx)
            .test_support()
            .aria_label(row.name.clone())
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.show(&name, cx)))
            .child(tile(&row.mark, 28., cx))
            .child(named(
                ("skill-name", at),
                &row.name,
                &row.tags,
                from,
                &row.about,
                look,
            ))
            .children(state)
            .children(act)
            .children(seats)
            .into_any_element()
    }

    fn render_list(&mut self, off: bool, cx: &mut Context<Self>) -> Div {
        let page = self.shelf.as_ref().map(skills::page);
        let newer = page.as_ref().map_or(0, |page| page.newer);
        let all = (newer > 1).then(|| {
            let busy = !self.updating.is_empty();
            lay::aside("skill-update-all", tf!("全部更新 {n}", n = newer))
                .loading(busy)
                .disabled(off || busy)
                .on_click(cx.listener(|this, _, window, cx| this.update_all(window, cx)))
        });
        let buttons = h_flex()
            .flex_none()
            .gap(px(6.))
            .children(all)
            .child(
                lay::aside("skill-check", tr("检查更新"))
                    .loading(self.checking)
                    .disabled(off || self.checking || page.is_none())
                    .on_click(
                        cx.listener(|this, _, window, cx| this.check(Vec::new(), window, cx)),
                    ),
            )
            .child(
                lay::create("skill-add", tr("添加…"))
                    .disabled(off || page.is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.open_add(window, cx))),
            );
        let note = tr("由 Kuai 放入各程序的技能目录");
        let head = lay::page_head(tr("技能"), note, buttons, cx);
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut parts: Vec<AnyElement> = Vec::new();
        match &page {
            None => rows.push(self.waiting(off, cx)),
            Some(page) => {
                rows.extend((self.error.iter()).map(|why| prefs::nothing(why.clone(), cx)));
                if page.rows.is_empty() && page.groups.is_empty() {
                    rows.push(prefs::nothing(tr("暂无技能"), cx));
                }
                let all = page.rows.iter().enumerate();
                rows.extend(all.map(|(at, row)| self.skill_row(at, row, false, off, cx)));
            }
        }
        if !rows.is_empty() {
            parts.push(prefs::section(None, prefs::list(rows, cx), cx).into_any_element());
        }
        if let Some(page) = page {
            let mut first = page.rows.len();
            for (nth, group) in page.groups.iter().enumerate() {
                parts.push(self.render_group((nth, first), group, off, cx));
                first += group.rows.len();
            }
            parts.extend(self.render_hosts(cx));
            if !page.cost.is_empty() {
                let cost = div()
                    .id("skill-cost")
                    .test_support()
                    .aria_label(page.cost.clone())
                    .child(prefs::lead(page.cost, cx).mb_0());
                let title = tr("开始会话时占用").into();
                parts.push(prefs::section(Some(title), cost, cx).into_any_element());
            }
        }
        prefs::page("host-skills", head, prefs::WIDE, None, parts)
    }

    // ---------- 单个技能 ----------

    fn render_one(&mut self, one: SkillOne, off: bool, cx: &mut Context<Self>) -> Div {
        let look = Look::of(cx);
        let row = &one.row;
        let name = row.name.clone();
        let busy = self.updating.contains(&name);
        let check = (one.updatable && !row.asked).then(|| {
            let name = name.clone();
            lay::aside("skill-check", tr("检查更新"))
                .loading(self.checking)
                .disabled(off || self.checking || busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.check(vec![name.clone()], window, cx)
                }))
        });
        let update = (!one.update.is_empty()).then(|| {
            let name = name.clone();
            ui::page_button(
                Button::new("skill-update").primary().flex_none(),
                one.update.clone(),
            )
            .loading(busy)
            .disabled(off || busy)
            .on_click(cx.listener(move |this, _, window, cx| this.update_one(&name, window, cx)))
        });
        let buttons = h_flex()
            .flex_none()
            .gap(px(6.))
            .children(check)
            .children(update)
            .children(one.removable.then(|| self.more(&name, off, cx)));
        let head = lay::back_head(
            back("skill-back", cx, |this, cx| this.home(cx)),
            row.name.clone(),
            "",
            buttons,
            cx,
        );
        let mut parts: Vec<AnyElement> = Vec::new();
        for (at, text) in one.strips.iter().enumerate() {
            let icon = match row.asked {
                true => IconName::ShieldAlert,
                false => IconName::TriangleAlert,
            };
            let act = row.asked.then(|| self.act_button(0, row, off, cx));
            parts.push(
                lay::strip(icon, look.warning, cx)
                    .mb(px(16.))
                    .child(
                        div()
                            .id(("skill-strip", at))
                            .test_support()
                            .aria_label(text.clone())
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .child(text.clone()),
                    )
                    .children(act.flatten())
                    .into_any_element(),
            );
        }
        if row.act == SkillAct::Mend {
            let text = div()
                .id("skill-lost")
                .test_support()
                .aria_label(row.state.clone())
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .child(row.state.clone());
            let strip = lay::strip(IconName::TriangleAlert, look.warning, cx).mb(px(16.));
            let act = self.act_button(0, row, off, cx);
            parts.push(strip.child(text).children(act).into_any_element());
        }
        if !row.about.is_empty() {
            parts.push(prefs::lead(row.about.clone(), cx).into_any_element());
        }
        let facts = self.render_facts(&one, off, cx);
        parts.push(prefs::section(None, facts, cx).into_any_element());
        if !row.asked {
            let seats = self.render_seats(row, off, cx);
            let title = tr("由哪些程序使用").into();
            parts.push(prefs::section(Some(title), seats, cx).into_any_element());
        }
        let reader = self.reader_of(&name, cx);
        let title = trc("技能", "内容").into();
        parts.push(prefs::section(Some(title), reader, cx).into_any_element());
        prefs::page("host-skill-one", head, prefs::WIDE, None, parts)
    }

    /// 单个技能那一页上的内容：换了技能、换了版本重新读。
    fn reader_of(&mut self, name: &str, cx: &mut Context<Self>) -> Entity<Reader> {
        let shelf = self.shelf.as_ref();
        let row = shelf.and_then(|shelf| shelf.skills.iter().find(|row| row.skill.name == name));
        let mark = format!("{name}\n{}", row.map_or("", |row| row.digest.as_str()));
        if let Some((old, reader)) = &self.reader
            && *old == mark
        {
            return reader.clone();
        }
        let (app, key) = (self.app.clone(), self.key.clone());
        let reader = cx.new(|cx| Reader::new(app, &key, json!({ "name": name }), "", cx));
        self.reader = Some((mark, reader.clone()));
        reader
    }

    /// 来源、版本、改过的几处。
    fn render_facts(&self, one: &SkillOne, off: bool, cx: &mut Context<Self>) -> Div {
        let look = Look::of(cx);
        let from = code_text("skill-from", &one.row.from, look.muted)
            .test_support()
            .into_any_element();
        let site = (!one.site.is_empty()).then(|| {
            let site = one.site.clone();
            prefs::button("skill-site", tr("打开项目网页"))
                .flex_none()
                .on_click(move |_, _, cx| cx.open_url(&site))
        });
        let from = h_flex().min_w_0().gap(px(8.)).child(from).children(site);
        let mut rows = vec![prefs::line(tr("来源"), None, from, cx).into_any_element()];
        if !one.version.is_empty() {
            let version = code_text("skill-version", &one.version, look.muted);
            rows.push(prefs::line(tr("版本"), None, version, cx).into_any_element());
        }
        if !one.changed.is_empty() {
            let name = one.row.name.clone();
            let see = prefs::button("skill-changes", tr("查看更改"))
                .flex_none()
                .disabled(off)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.changes_dialog(&name, window, cx)),
                );
            let places = one.changed.join("\n");
            rows.push(
                prefs::line(tr("本地已修改"), Some(places.into()), see, cx).into_any_element(),
            );
        }
        prefs::card(rows, cx)
    }

    /// 各家程序一行，右边开关。
    fn render_seats(&self, row: &SkillRow, off: bool, cx: &mut Context<Self>) -> Div {
        let rows: Vec<AnyElement> = (row.seats.iter().enumerate())
            .map(|(at, seat)| {
                let (name, own) = (row.name.clone(), seat.clone());
                let control = Switch::new(("skill-program", at))
                    .small()
                    .accessibility_label(seat.name.clone())
                    .checked(seat.on)
                    .disabled(off || own::stuck(seat))
                    .on_click(cx.listener(move |this, _: &bool, window, cx| {
                        this.flip(&name, &own, window, cx)
                    }));
                let icon = logo(seat.logo.clone(), None, 16.).plain(!seat.on);
                let left = h_flex()
                    .min_w_0()
                    .gap(px(12.))
                    .child(div().when(!seat.on, |el| el.opacity(0.5)).child(icon))
                    .child(prefs::name(
                        seat.name.clone().into(),
                        Some(seat.note.clone().into()),
                        cx,
                    ));
                prefs::line_of(left, control).into_any_element()
            })
            .collect();
        prefs::card(rows, cx)
    }

    /// 「⋯」：删除，留在原处的是停止管理。
    fn more(&self, name: &str, off: bool, cx: &mut Context<Self>) -> AnyElement {
        let (page, name) = (cx.entity().downgrade(), name.to_string());
        let shelf = self.shelf.as_ref();
        let ask = shelf.and_then(|shelf| skills::removal(shelf, &name, ""));
        let text = SharedString::from(ask.map_or(String::new(), |ask| ask.action + "…"));
        lay::more("skill-more")
            .disabled(off)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let (page, name, text) = (page.clone(), name.clone(), text.clone());
                let remove = PopupMenuItem::element(move |_, cx| {
                    div()
                        .id("skill-remove")
                        .test_support()
                        .text_color(cx.theme().danger)
                        .child(text.clone())
                });
                menu.min_w(px(130.))
                    .item(remove.on_click(move |_, window, cx| {
                        page.update(cx, |page, cx| page.remove(&name, window, cx))
                            .ok();
                    }))
            })
            .into_any_element()
    }
}

impl Render for SkillsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let off = !self.live(cx);
        // 点开了别的主机上的一个
        let open = (self.by.as_ref()).and_then(|by| by.find(|page| page.at != At::List, cx));
        if let Some(peer) = open {
            return peer.into_any_element();
        }
        let page = match self.at.clone() {
            At::Add => self.render_add(off, cx),
            At::List => self.render_list(off, cx),
            At::One(name) => {
                let shelf = self.shelf.as_ref();
                match shelf.and_then(|shelf| skills::one(shelf, &name)) {
                    Some(one) => self.render_one(one, off, cx),
                    None => self.render_list(off, cx),
                }
            }
        };
        page.into_any_element()
    }
}

fn back(
    id: &'static str,
    cx: &mut Context<SkillsPage>,
    go: impl Fn(&mut SkillsPage, &mut Context<SkillsPage>) + 'static,
) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .icon(ui::icon(IconName::ArrowLeft))
        .tooltip(tr("返回"))
        .on_click(cx.listener(move |this, _, _, cx| go(this, cx)))
}

/// 一行里的名称、小标、从哪来，下面是说明。
fn named(
    (id, at): (&'static str, usize),
    name: &str,
    tags: &[String],
    from: &str,
    about: &str,
    look: Look,
) -> Div {
    let below = |part: &str| ElementId::NamedInteger(format!("{id}-{part}").into(), at as u64);
    v_flex()
        .flex_1()
        .min_w_0()
        .child(
            h_flex()
                .min_w_0()
                .gap(px(8.))
                .child(
                    ui::clipped((id, at), name.to_string())
                        .flex_shrink(1.)
                        .text_size(ui::text_px(13.5)),
                )
                .children(tags.iter().map(|tag| chip(tag.clone(), look)))
                .child(
                    ui::clipped(below("from"), from.to_string())
                        .flex_shrink(2.)
                        .text_size(ui::text_px(12.))
                        .text_color(look.muted),
                ),
        )
        .when(!about.is_empty(), |words| {
            words.child(
                ui::clipped(below("about"), about.to_string())
                    .text_size(ui::text_px(12.))
                    .text_color(look.muted),
            )
        })
}
