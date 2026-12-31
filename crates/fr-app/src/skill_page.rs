//! 「管理此主机 → 技能」（同网页 `ManageSkills.tsx`）：由 Kuai 存一份、放进各程序目录的技能。清单、单个技能在这里，
//! 添加页在 `add`，看内容的在 `reader`，确认、更改、更新的对话框在 `dialogs`。
//!
//! 写什么字、点了是什么都由 [`fr_front::skills`] 定，这里只画、只调接口：改动都回改完以后的整份 [`Shelf`]，整个换掉。

use std::rc::Rc;
use std::sync::Weak;

use fr_channel::Connection;
use fr_core::i18n::{tr, trc};
use fr_core::ledger::Class;
use fr_core::skills::{Shelf, Switch as Turn, method};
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

use crate::mcp_page::{code_text, counted};

mod add;
mod dialogs;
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
    _watch: Subscription,
}

impl SkillsPage {
    pub fn new(app: Entity<AppState>, key: &str, cx: &mut Context<Self>) -> Self {
        let watch = cx.observe(&app, |this: &mut Self, _, cx| this.follow(cx));
        let mut page = Self {
            app,
            key: key.to_string(),
            shelf: None,
            error: None,
            checking: false,
            updating: Vec::new(),
            order: Rc::default(),
            queued: false,
            seen: None,
            at: At::List,
            reader: None,
            adding: add::Adding::default(),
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
        cx.notify();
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
                method::ADD | method::SWITCH | method::ALLOW | method::REMOVE | method::ADOPT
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

    fn flip(&mut self, name: &str, seat: &SkillSeat, window: &mut Window, cx: &mut Context<Self>) {
        let ask = json!(Turn {
            name: name.to_string(),
            program: seat.id.clone(),
            on: !seat.on,
        });
        self.change(method::SWITCH, ask, window, cx, |_, _, _, _| {});
    }

    fn remove(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let key = skills::sync_key(name);
        let also = fr_ui::sync::with_also(&self.app, &self.key, &key, String::new(), cx);
        let shelf = self.shelf.as_ref();
        let Some(ask) = shelf.and_then(|shelf| skills::removal(shelf, name, &also)) else {
            return;
        };
        let params = json!({ "name": name });
        self.ask(ask, true, method::REMOVE, params, window, cx);
    }

    fn adopt(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let shelf = self.shelf.as_ref();
        let Some(ask) = shelf.and_then(|shelf| skills::adoption(shelf, path)) else {
            return;
        };
        let params = json!({ "path": path });
        self.ask(ask, false, method::ADOPT, params, window, cx);
    }

    /// 状态旁边的按钮。
    fn act(&mut self, name: &str, act: SkillAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            SkillAct::None => {}
            SkillAct::Allow => self.allow_dialog(name, window, cx),
            SkillAct::Update => self.update_one(name, window, cx),
            SkillAct::Changes => self.changes_dialog(name, window, cx),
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
        let (name, act) = (row.name.clone(), row.act);
        let busy = self.updating.contains(&name);
        Some(
            prefs::button(("skill-act", at), row.label.clone())
                .when(act == SkillAct::Allow, |button| button.primary())
                .flex_none()
                .loading(busy)
                .disabled(off || busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.act(&name, act, window, cx);
                })),
        )
    }

    /// 各家程序的图标，点一下开、关。
    fn seats(&self, at: usize, row: &SkillRow, off: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let hover = theme.list_hover;
        let (link, warning) = (theme.link, theme.warning);
        let seats = row.seats.iter().map(|seat| {
            let shade = match seat.look {
                SkillLook::On | SkillLook::Blocked => 1.,
                SkillLook::Shared => 0.6,
                SkillLook::Off => 0.24,
                SkillLook::Absent => 0.1,
            };
            // 开关说的和实际不一样的，角上一个点
            let dot = match seat.look {
                SkillLook::Shared => Some(link),
                SkillLook::Blocked => Some(warning),
                _ => None,
            };
            let tip = SharedString::from(seat.tip.clone());
            let (name, own) = (row.name.clone(), seat.clone());
            // 没给用的去掉颜色
            let icon = logo(seat.logo.clone(), None, 15.).plain(shade < 1.);
            div()
                .id(SharedString::from(format!("skill-seat-{at}-{}", seat.id)))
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
                .when(!off && seat.look != SkillLook::Absent, |cell| {
                    cell.cursor_pointer()
                        .hover(|s| s.bg(hover).opacity(shade.max(0.7)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.flip(&name, &own, window, cx)
                        }))
                })
        });
        let seats: Vec<_> = seats.collect();
        h_flex()
            .id(("skill-seats", at))
            .flex_none()
            .gap(px(2.))
            // 点在图标之间、点不动的图标上：不打开这一行
            .on_click(|_, _, cx| cx.stop_propagation())
            .children(seats)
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

    fn skill_row(
        &self,
        at: usize,
        row: &SkillRow,
        off: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = Look::of(cx);
        let name = row.name.clone();
        let act = self.act_button(at, row, off, cx);
        let seats = (!row.asked).then(|| self.seats(at, row, off, cx));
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
                &row.from,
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
        let sync = fr_ui::sync::pill(&self.app, &self.key, Class::Skills, cx);
        let buttons = h_flex()
            .flex_none()
            .gap(px(6.))
            .children(sync)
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
                if page.rows.is_empty() {
                    rows.push(prefs::nothing(tr("暂无技能"), cx));
                }
                let all = page.rows.iter().enumerate();
                rows.extend(all.map(|(at, row)| self.skill_row(at, row, off, cx)));
            }
        }
        parts.push(prefs::section(None, prefs::list(rows, cx), cx).into_any_element());
        if let Some(page) = page {
            if !page.own.is_empty() {
                parts.push(self.render_own(&page.own, off, cx));
            }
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

    /// 各程序目录里、不归 Kuai 管的：只看，能收进来。
    fn render_own(&self, own: &[SkillOwn], off: bool, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let rows: Vec<AnyElement> = (own.iter().enumerate())
            .map(|(at, one)| {
                let small = |id: &'static str, text: &str, mono: bool| {
                    (!text.is_empty()).then(|| {
                        ui::clipped((id, at), text.to_string())
                            .text_size(ui::text_px(12.))
                            .text_color(look.muted)
                            .when(mono, |el| el.font_family(fr_ui::fonts::mono()))
                    })
                };
                let words = v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        ui::clipped(("skill-own-name", at), one.name.clone())
                            .text_size(ui::text_px(13.5)),
                    )
                    .children(small("skill-own-about", &one.about, false))
                    .children(small("skill-own-path", &one.path, true))
                    .children(small("skill-own-link", &one.link, true));
                let by = lay::cell(look).flex_shrink(1.).max_w(px(260.)).child(
                    ui::clipped(("skill-own-by", at), one.by.clone())
                        .min_w_0()
                        .flex_shrink(1.),
                );
                let path = one.path.clone();
                let adopt = one.movable.then(|| {
                    prefs::button(("skill-adopt", at), tr("由 Kuai 管理…"))
                        .flex_none()
                        .disabled(off)
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.adopt(&path, window, cx)),
                        )
                });
                prefs::list_row(("skill-own", at), cx)
                    .test_support()
                    .aria_label(one.name.clone())
                    .child(tile(&one.mark, 28., cx))
                    .child(words)
                    .child(by)
                    .children(adopt)
                    .into_any_element()
            })
            .collect();
        v_flex()
            .w_full()
            .mb(px(18.))
            .child(counted(tr("各程序自有"), own.len(), cx))
            .child(prefs::list(rows, cx))
            .into_any_element()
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
                    .disabled(off || seat.look == SkillLook::Absent)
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

    /// 「⋯」：删除。
    fn more(&self, name: &str, off: bool, cx: &mut Context<Self>) -> AnyElement {
        let (page, name) = (cx.entity().downgrade(), name.to_string());
        Button::new("skill-more")
            .ghost()
            .small()
            .size(px(30.))
            .rounded(px(8.))
            .icon(ui::icon(IconName::Ellipsis))
            .tooltip(tr("更多"))
            .disabled(off)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let (page, name) = (page.clone(), name.clone());
                let remove = PopupMenuItem::element(move |_, cx| {
                    div()
                        .id("skill-remove")
                        .test_support()
                        .text_color(cx.theme().danger)
                        .child(tr("删除…"))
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
        match self.at.clone() {
            At::Add => self.render_add(off, cx),
            At::List => self.render_list(off, cx),
            At::One(name) => {
                let shelf = self.shelf.as_ref();
                match shelf.and_then(|shelf| skills::one(shelf, &name)) {
                    Some(one) => self.render_one(one, off, cx),
                    None => self.render_list(off, cx),
                }
            }
        }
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

/// 一行里的名称、从哪来，下面是说明。
fn named((id, at): (&'static str, usize), name: &str, from: &str, about: &str, look: Look) -> Div {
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
