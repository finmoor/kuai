//! 选项目：筛选框、一排工作区标签、会动的列表。列什么、全选怎么算在 [`fr_front::pick`]，各行画在哪由
//! [`fr_front::deck::Rows`] 算，这里照它画。单选点了就关；多选的有「全选」一行，选好的画成小牌（[`Names`]）。

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use fr_core::i18n::{tr, trc};
use fr_core::tf;
use fr_front::deck;
use fr_front::pick::{PickItem, flip_all, groups, shown, tally};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Enter, InputEvent, InputState};
use gpui_kit::component::popover::PopoverState;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Selectable, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app_state::AppState;
use crate::dropper::Dropper;
use crate::machines::{WorkspaceKey, machine_of};
use crate::settings::RepoEntry;
use crate::strip::{Card, Chosen, Strip, lifted, steady, tick};
use crate::ui;

/// 一行多高
const ROW: f32 = 34.;
/// 弹层、对话框多宽，里面的列表多高
const DROP: (f32, f32) = (380., 238.);
const DIALOG: (f32, f32) = (460., 272.);
/// 勾画多久；全选时各行的勾依次画，最多错开几个
const DRAW: f32 = 0.2;
const STAGGER: Duration = Duration::from_millis(22);
const STAGGERED: usize = 12;
/// 「不选」那一行的键
const NONE: &str = "\0";

/// 主人交进来的。
#[derive(Clone, Default)]
pub struct RepoGive {
    pub items: Vec<PickItem>,
    /// 各组：编号、名字
    pub named: Vec<(String, String)>,
    pub chosen: Vec<String>,
    /// 只选一个
    pub one: bool,
    /// 单选的头一行：不选
    pub none: Option<SharedString>,
    /// 列表下面的按钮
    pub more: Option<(IconName, SharedString)>,
    /// 照外面选好的哪一组列（[`fr_front::pick::shown`] 的编号）：弹层里不摆那一排；搜索时不分组，不在里面的
    /// 名称后面写是哪个组
    pub within: Option<String>,
    /// 名称前面画什么；编号是空的是「不选」那一行
    pub pic: Option<Pic>,
}

/// 名称前面画的小图。
pub type Pic = Rc<dyn Fn(&str, &App) -> AnyElement>;

pub enum RepoEvent {
    Open(bool),
    Set(Vec<String>),
    /// 换了一组
    Group(String),
    More,
}

/// 一个勾：从什么时候开始画、擦。
#[derive(Clone, Copy)]
struct Tick {
    on: bool,
    since: Instant,
}

impl Tick {
    /// 画出来多少。
    fn at(&self, still: bool) -> f32 {
        let past = Instant::now().saturating_duration_since(self.since);
        let past = match still {
            true => 1.,
            false => (past.as_secs_f32() / DRAW).min(1.),
        };
        if self.on { past } else { 1. - past }
    }

    fn moving(&self) -> bool {
        self.since.elapsed().as_secs_f32() < DRAW
    }
}

pub struct RepoPick {
    id: &'static str,
    give: RepoGive,
    group: String,
    query: Entity<InputState>,
    /// 筛选框里提示的
    hint: &'static str,
    tabs: Entity<Strip>,
    rows: deck::Rows,
    /// `rows` 里现在是哪些：全部的键、显示着其中哪几个
    laid: (Vec<String>, Vec<u32>),
    scroll: ScrollHandle,
    last: Option<Instant>,
    /// 指着、键盘停在显示着的第几行
    at: Option<u32>,
    ticks: HashMap<String, Tick>,
    /// 「已选」的数，刚才是变大了还是变小了
    count: (u32, f32),
    high: f32,
    open: bool,
    fresh: bool,
    popover: WeakEntity<PopoverState>,
    _subs: [Subscription; 2],
}

impl EventEmitter<RepoEvent> for RepoPick {}

impl RepoPick {
    /// `id`：弹层的元素编号。
    pub fn new(id: &'static str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx));
        let tabs = cx.new(|cx| Strip::tabs("repo-space", cx));
        let _subs = [
            cx.subscribe(&query, |this: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.at = None;
                    this.scroll.set_offset(Point::default());
                    cx.notify();
                }
            }),
            cx.subscribe_in(
                &tabs,
                window,
                |this: &mut Self, _, Chosen(key), window, cx| {
                    this.group = key.clone();
                    this.at = None;
                    this.scroll.set_offset(Point::default());
                    // 用方向键换过来的还停在那一排，点的接着能打字
                    if !window.last_input_was_keyboard() {
                        this.query.focus_handle(cx).focus(window, cx);
                    }
                    cx.emit(RepoEvent::Group(key.clone()));
                    cx.notify();
                },
            ),
        ];
        Self {
            id,
            give: RepoGive::default(),
            group: String::new(),
            query,
            hint: "",
            tabs,
            rows: deck::Rows::new(ROW),
            laid: Default::default(),
            scroll: ScrollHandle::new(),
            last: None,
            at: None,
            ticks: HashMap::new(),
            count: (0, 1.),
            high: DROP.1,
            open: false,
            fresh: true,
            popover: WeakEntity::new_invalid(),
            _subs,
        }
    }

    /// 放进别的对话框里：列表和自己的对话框一样高。
    pub fn tall(mut self) -> Self {
        self.high = DIALOG.1;
        self
    }

    /// 开着弹层。没开着的不用算列哪些。
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// 外面换了工作区（[`RepoGive::within`]）：筛的字清掉，列表回到顶上。
    pub fn regrouped(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query
            .update(cx, |query, cx| query.set_value("", window, cx));
        self.at = None;
        self.scroll.set_offset(Point::default());
        cx.notify();
    }

    /// 打开着的接着能打字。
    pub fn focus_query(&self, window: &mut Window, cx: &mut App) {
        self.query.focus_handle(cx).focus(window, cx);
    }

    /// 换到哪一组。
    pub fn set_group(&mut self, group: String) {
        self.group = group;
    }

    /// 画之前交进来。
    pub fn give(&mut self, give: RepoGive) {
        let now = Instant::now();
        let was = &self.give.chosen;
        if !self.fresh && *was != give.chosen {
            // 一起变的（全选）依次画
            let changed = (give.items.iter())
                .map(|item| &item.id)
                .filter(|id| was.contains(id) != give.chosen.contains(id));
            for (n, id) in changed.enumerate() {
                let tick = Tick {
                    on: give.chosen.contains(id),
                    since: now + STAGGER * n.min(STAGGERED) as u32,
                };
                self.ticks.insert(id.clone(), tick);
            }
        }
        self.give = give;
    }

    fn typed(&self, cx: &App) -> String {
        self.query.read(cx).value().trim().to_string()
    }

    /// 现在筛的是哪一组：没有这一组了当作没筛。
    fn group(&self) -> &str {
        let named = |key: &str| {
            key == fr_front::pick::LOOSE || self.give.named.iter().any(|(one, _)| one == key)
        };
        if named(&self.group) { &self.group } else { "" }
    }

    /// 单选的头一行「不选」。
    fn bare(&self) -> Option<&SharedString> {
        self.give.none.as_ref().filter(|_| self.give.one)
    }

    /// 显示哪几个（`give.items` 里的），头上有没有「不选」一行。
    fn listed(&self, cx: &App) -> (Vec<u32>, bool) {
        let typed = self.typed(cx);
        let (group, bare) = match &self.give.within {
            // 搜索不分组；「不选」总在，打了字的要对得上
            Some(within) => {
                let group = if typed.is_empty() {
                    within.as_str()
                } else {
                    ""
                };
                let typed = typed.to_lowercase();
                let hit = |bare: &SharedString| bare.to_lowercase().contains(&typed);
                (group, self.bare().is_some_and(hit))
            }
            None => {
                let group = self.group();
                let bare = self.bare().is_some() && group.is_empty() && typed.is_empty();
                (group, bare)
            }
        };
        (shown(&self.give.items, group, &typed, ""), bare)
    }

    /// 不在外面选的那一组里的：名称后面写的组名。
    fn elsewhere(&self, item: &PickItem) -> Option<SharedString> {
        let within = self.give.within.as_deref().filter(|key| !key.is_empty())?;
        let inside = match within {
            fr_front::pick::LOOSE => item.groups.is_empty(),
            key => item.groups.iter().any(|one| one == key),
        };
        if inside {
            return None;
        }
        let name = |id: &String| {
            let named = self.give.named.iter().find(|(key, _)| key == id);
            named.map(|(_, name)| name.clone())
        };
        let first = item.groups.first().and_then(name);
        Some(first.map_or_else(|| tr("未加入工作区").into(), Into::into))
    }

    /// 选着的是 `id`；`None` 是「不选」。
    fn pick(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let mut chosen = self.give.chosen.clone();
        match (id, self.give.one) {
            (None, _) => chosen.clear(),
            (Some(id), true) => chosen = vec![id],
            (Some(id), false) => match chosen.iter().position(|one| *one == id) {
                Some(at) => drop(chosen.remove(at)),
                None => chosen.push(id),
            },
        }
        cx.emit(RepoEvent::Set(chosen));
        if self.give.one {
            self.close(window, cx);
        }
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let popover = self.popover.clone();
        // 正在画它、正在改它的时候不能再动
        window.defer(cx, move |window, cx| {
            popover
                .update(cx, |popover, cx| popover.dismiss(window, cx))
                .ok();
        });
    }

    /// 显示着的第 `at` 行是哪一个。
    fn id_at(&self, at: u32, (list, bare): &(Vec<u32>, bool)) -> Option<Option<String>> {
        let at = at as usize;
        match at.checked_sub(usize::from(*bare)) {
            None => Some(None),
            Some(at) => {
                let item = self.give.items.get(*list.get(at)? as usize)?;
                Some(Some(item.id.clone()))
            }
        }
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (list, bare) = self.listed(cx);
        let count = list.len() as u32 + u32::from(bare);
        let down = match event.keystroke.key.as_str() {
            "down" => true,
            "up" => false,
            _ => return,
        };
        cx.stop_propagation();
        if count == 0 {
            return;
        }
        // 照外面的组列时，从选着的那一行起
        let from = self.at.or_else(|| {
            let id = self.give.chosen.first();
            let picked = self.give.within.is_some() && self.give.one;
            match id {
                Some(id) if picked => (list.iter())
                    .position(|at| self.give.items[*at as usize].id == *id)
                    .map(|at| at as u32 + u32::from(bare)),
                None if picked && bare => Some(0),
                _ => None,
            }
        });
        let at = match (from, down) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(at), true) => (at + 1).min(count - 1),
            (Some(at), false) => at.saturating_sub(1),
        };
        self.at = Some(at);
        let to = self.rows.reveal(at);
        self.scroll.set_offset(point(px(0.), px(-to)));
        cx.notify();
    }

    /// 回车：选停着的那一行；打了字还没挑的，单选的选头一个。
    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let listed = self.listed(cx);
        let first = (self.give.one && !self.typed(cx).is_empty()).then_some(0);
        if let Some(id) = (self.at.or(first)).and_then(|at| self.id_at(at, &listed)) {
            self.pick(id, window, cx);
        }
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query
            .update(cx, |query, cx| query.set_value("", window, cx));
        self.tabs.update(cx, |tabs, _| tabs.reopen());
        self.rows = deck::Rows::new(ROW);
        self.laid = Default::default();
        self.at = None;
        self.last = None;
        self.ticks.clear();
        self.fresh = true;
        self.scroll.set_offset(Point::default());
    }

    /// 按钮加弹层。
    pub fn popover<T>(
        this: &Entity<Self>,
        trigger: T,
        shape: impl FnOnce(Dropper) -> Dropper,
        window: &mut Window,
        cx: &mut App,
    ) -> Div
    where
        T: Selectable + IntoElement + 'static,
    {
        let own = this.read(cx);
        let focus = own.query.focus_handle(cx);
        let (opened, body) = (this.downgrade(), this.clone());
        shape(Dropper::new(own.id))
            .focus(focus)
            .on_open(move |open, window, cx| {
                opened
                    .update(cx, |this, cx| {
                        this.open = open;
                        this.high = DROP.1;
                        this.reset(window, cx);
                        cx.emit(RepoEvent::Open(open));
                        cx.notify();
                    })
                    .ok();
            })
            .build(
                trigger,
                move |popover, _, cx| {
                    body.update(cx, |this, _| this.popover = popover.clone());
                    div()
                        .w(px(DROP.0))
                        .pt(px(10.))
                        .px(px(12.))
                        .pb(px(8.))
                        .child(body.clone())
                        .into_any_element()
                },
                window,
                cx,
            )
    }

    /// 开成对话框，底下一个「完成」。`give` 每次画之前叫一次：主人的数据变了跟着变。
    pub fn dialog(
        this: &Entity<Self>,
        title: impl Into<SharedString>,
        give: impl Fn(&mut App) -> RepoGive + 'static,
        window: &mut Window,
        cx: &mut App,
    ) {
        let title = title.into();
        this.update(cx, |this, cx| {
            this.high = DIALOG.1;
            this.reset(window, cx);
        });
        ui::cancel_pending_tip(window, cx);
        let (body, focus) = (this.clone(), this.read(cx).query.focus_handle(cx));
        window.open_dialog(cx, move |dialog, _, cx| {
            let given = give(cx);
            body.update(cx, |this, _| this.give(given));
            dialog
                .title(title.clone())
                .w(px(DIALOG.0))
                .child(body.clone())
                .footer(
                    h_flex().w_full().justify_end().child(
                        Button::new("repo-done")
                            .primary()
                            .label(tr("完成"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
                )
        });
        // 对话框打开的那一刻焦点会被它拿走
        window.defer(cx, move |window, cx| focus.focus(window, cx));
    }

    // ---------- 画 ----------

    fn all_row(&mut self, list: &[u32], cx: &mut Context<Self>) -> impl IntoElement {
        let tally = tally(&self.give.items, list, &self.give.chosen);
        let shown = if tally.on > 0 { tally.on } else { tally.total };
        if self.count.0 != shown {
            self.count = (shown, if shown > self.count.0 { 1. } else { -1. });
        }
        let text = match tally.on {
            0 => tf!("{n} 个项目", n = tally.total),
            n => tf!("已选 {n}/{total}", n, total = tally.total),
        };
        let whole = tally.total > 0 && tally.on == tally.total;
        let state = match (whole, tally.on) {
            (true, _) => Some(true),
            (false, 0) => Some(false),
            _ => None,
        };
        let theme = cx.theme();
        let (muted, line) = (theme.muted_foreground, theme.border);
        h_flex()
            .id("repo-all")
            .test_support()
            .aria_label(tr("全选"))
            .aria_selected(whole)
            .w_full()
            .h(px(ROW))
            .px(px(10.))
            .gap(px(10.))
            .border_b_1()
            .border_color(line)
            .text_size(ui::text_px(13.))
            .child(check(
                if state == Some(false) { 0. } else { 1. },
                state.is_none(),
                cx,
            ))
            .child(tr("全选"))
            .child(
                h_flex()
                    .id("repo-count")
                    .test_support()
                    .aria_label(text.clone())
                    .ml_auto()
                    .text_size(ui::text_px(12.5))
                    .text_color(muted)
                    .child(rolled(&text, self.count)),
            )
            .map(|row| match tally.total {
                0 => row.opacity(0.5),
                _ => row.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                    let (list, _) = this.listed(cx);
                    let next = flip_all(&this.give.items, &list, &this.give.chosen);
                    cx.emit(RepoEvent::Set(next));
                    cx.notify();
                })),
            })
    }

    /// 走一帧，摆好看得见的各行，从底下往上。
    fn lay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<(AnyElement, f32, f32, f32)> {
        let still = cx.reduce_motion();
        let scroll = -f32::from(self.scroll.offset().y);
        self.rows.scrolled(self.high, scroll);
        self.rows.hover(self.at);
        let rows = &mut self.rows;
        let moving = tick(&mut self.last, still, |past| match past {
            Some(past) => rows.step(past),
            None => {
                rows.settle();
                false
            }
        });
        if moving || (!still && self.ticks.values().any(Tick::moving)) {
            window.request_animation_frame();
        }
        let mut all: Vec<(i32, AnyElement, f32, f32, f32)> = (self.rows.cells().iter())
            .map(|cell| {
                let one = self.row(cell, still, cx);
                (cell.z, one, cell.start, cell.size, cell.scale)
            })
            .collect();
        let theme = cx.theme();
        let (hover, primary) = (theme.list_hover, theme.primary);
        for (place, ring) in [(self.rows.plate(), false), (self.rows.ring(), true)] {
            if place.alpha < 0.02 {
                continue;
            }
            let mark =
                div()
                    .size_full()
                    .rounded(px(9.))
                    .opacity(place.alpha)
                    .map(|el| match ring {
                        true => el
                            .bg(primary.opacity(0.18))
                            .shadow(ui::inner_line(1., primary.opacity(0.6))),
                        false => el.bg(hover),
                    });
            let mark = mark.into_any_element();
            all.push((place.z, mark, place.start, place.size, place.scale));
        }
        all.sort_by_key(|(z, ..)| *z);
        (all.into_iter())
            .map(|(_, one, start, size, scale)| (one, start, size, scale))
            .collect()
    }

    fn row(&self, cell: &deck::Place, still: bool, cx: &mut Context<Self>) -> AnyElement {
        let skip = usize::from(self.bare().is_some());
        let item = (cell.index as usize)
            .checked_sub(skip)
            .and_then(|at| self.give.items.get(at));
        let place = (self.laid.1.iter())
            .position(|at| *at == cell.index)
            .map(|at| at as u32);
        let one = self.give.one;
        let on = match item {
            Some(item) => self.give.chosen.contains(&item.id),
            None => self.give.chosen.is_empty(),
        };
        let theme = cx.theme();
        let (muted, act) = (theme.muted_foreground, theme.link);
        // 行要盖得住叠在下面的，底色跟着所在的弹层或对话框
        let ground = match self.popover.upgrade() {
            Some(_) => theme.popover,
            None => theme.background,
        };
        let (back, shadows) = lifted(ground, cell.lift, (0.06, 0.12, 0.25), cx);
        let scale = steady(cell.scale);
        let name: SharedString = match item {
            Some(item) => item.name.clone().into(),
            None => self.give.none.clone().unwrap_or_default(),
        };
        let note = item.map_or(String::new(), |item| item.note.clone());
        let tick = (!one).then(|| {
            let id = item.map_or("", |item| &item.id);
            let own = self.ticks.get(id).filter(|tick| tick.on == on);
            let drawn = own.map_or(f32::from(u8::from(on)), |tick| tick.at(still));
            check(drawn, false, cx)
        });
        let id = item.map(|item| item.id.clone());
        let pic = (self.give.pic.as_ref()).map(|pic| pic(item.map_or("", |item| &item.id), cx));
        let tag = item.and_then(|item| self.elsewhere(item));
        let tag = tag.map(|text| {
            div()
                .flex_none()
                .px(px(6.))
                .rounded(px(5.))
                .bg(muted.opacity(0.14))
                .text_size(ui::text_px(11.5 * scale))
                .text_color(muted)
                .child(text)
        });
        let row = h_flex()
            .id(("repo-row", place.unwrap_or(u32::MAX) as usize))
            .size_full()
            .px(px(10. * scale))
            .gap(px(10. * scale))
            .rounded(px(9.))
            .opacity(cell.alpha)
            .bg(back)
            .shadow(shadows)
            .text_size(ui::text_px(13. * scale))
            .child(
                h_flex()
                    .size_full()
                    .gap(px(10. * scale))
                    .opacity(cell.ink)
                    .children(tick)
                    .children(pic)
                    .child(
                        div()
                            .flex_none()
                            .max_w(relative(0.62))
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .when(one && on, |el| el.text_color(act))
                            .child(name.clone()),
                    )
                    .children(tag)
                    .when(!note.is_empty(), |el| {
                        el.child(
                            div()
                                .min_w_0()
                                .ml_auto()
                                .truncate()
                                .text_size(ui::text_px(12.5 * scale))
                                .text_color(muted)
                                .child(note.clone()),
                        )
                    }),
            );
        let Some(place) = place else {
            // 正淡出去的
            return row.into_any_element();
        };
        row.test_support()
            .aria_label(name)
            .aria_selected(on)
            .cursor_pointer()
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.at != Some(place) {
                    this.at = Some(place);
                    cx.notify();
                }
            }))
            .when(!note.is_empty(), |el| {
                el.tooltip(move |window, cx| ui::tip(note.clone(), window, cx))
            })
            .on_click(cx.listener(move |this, _, window, cx| this.pick(id.clone(), window, cx)))
            .into_any_element()
    }
}

impl Render for RepoPick {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 换过界面语言的跟着换
        let hint = tr("筛选项目");
        if std::mem::replace(&mut self.hint, hint) != hint {
            self.query
                .update(cx, |query, cx| query.set_placeholder(hint, window, cx));
        }
        let tabs = match self.give.within {
            Some(_) => Vec::new(),
            None => groups(&self.give.named, &self.give.items),
        };
        let group = self.group().to_string();
        let grouped = !tabs.is_empty();
        let cards = (tabs.into_iter())
            .map(|one| Card {
                key: one.key,
                name: one.name.into(),
                count: one.count.to_string().into(),
                ..Card::default()
            })
            .collect();
        self.tabs.update(cx, |tabs, _| tabs.give(cards, &group));

        let (list, bare) = self.listed(cx);
        let skip = u32::from(self.bare().is_some());
        let keys: Vec<String> = (self.bare().map(|_| NONE.to_string()).into_iter())
            .chain(self.give.items.iter().map(|item| item.id.clone()))
            .collect();
        let show: Vec<u32> = (bare.then_some(0).into_iter())
            .chain(list.iter().map(|at| at + skip))
            .collect();
        if self.laid.0 != keys || self.laid.1 != show {
            self.rows.show(&keys, &show);
            self.laid = (keys, show);
        }
        let picked = self.give.one.then(|| match self.give.chosen.first() {
            Some(id) => (list.iter())
                .position(|at| self.give.items[*at as usize].id == *id)
                .map(|at| at as u32 + u32::from(bare)),
            None => bare.then_some(0),
        });
        self.rows.pick(picked.flatten());
        if std::mem::take(&mut self.fresh)
            && let Some(at) = picked.flatten()
        {
            self.rows.scrolled(self.high, 0.);
            let to = self.rows.reveal(at);
            self.scroll.set_offset(point(px(0.), px(-to)));
        }

        let typed = self.typed(cx);
        let empty = (list.is_empty() && !bare).then(|| match typed.is_empty() {
            true => trc("仓库", "暂无项目").to_string(),
            false => tf!("未找到「{query}」", query = typed),
        });
        let muted = cx.theme().muted_foreground;
        let all = (!self.give.one).then(|| self.all_row(&list, cx).into_any_element());
        let (own, high) = (cx.entity(), self.high);
        let body = canvas(
            move |bounds, window, cx| {
                let laid = own.update(cx, |this, cx| this.lay(window, cx));
                let top = bounds.top() - own.read(cx).scroll.offset().y;
                let mut cells = Vec::new();
                for (mut one, start, tall, scale) in laid {
                    let wide = bounds.size.width * scale;
                    let left = bounds.left() + (bounds.size.width - wide) / 2.;
                    let room = size(wide, px(tall)).map(AvailableSpace::Definite);
                    one.prepaint_as_root(point(left, top + px(start)), room, window, cx);
                    cells.push(one);
                }
                cells
            },
            |_, cells, window, cx| {
                for mut one in cells {
                    one.paint(window, cx);
                }
            },
        );
        let more = self.give.more.clone();
        v_flex()
            .id("repo-pick")
            .test_support()
            .w_full()
            .capture_key_down(cx.listener(Self::key))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                cx.stop_propagation();
                this.enter(window, cx);
            }))
            .child(ui::search_field(&self.query, cx))
            .when(grouped, |el| {
                el.child(div().pt(px(8.)).pb(px(4.)).child(self.tabs.clone()))
            })
            .children(all)
            .child(
                div()
                    .relative()
                    .mt(px(if grouped { 2. } else { 6. }))
                    .h(px(high))
                    .child(
                        div()
                            .id("repo-rows")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                if !hovered && this.at.take().is_some() {
                                    cx.notify();
                                }
                            }))
                            .child(body.w_full().h(px(self.rows.length()))),
                    )
                    .children(empty.map(|text| {
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .px(px(10.))
                            .py(px(8.))
                            .text_size(ui::text_px(13.))
                            .text_color(muted)
                            .child(text)
                    }))
                    .vertical_scrollbar(&self.scroll),
            )
            .children(more.map(|(icon, text)| {
                h_flex().pt(px(6.)).child(
                    Button::new("repo-more")
                        .ghost()
                        .small()
                        .icon(ui::icon(icon))
                        .label(text)
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.emit(RepoEvent::More);
                            this.close(window, cx);
                        })),
                )
            }))
    }
}

/// 勾选框；`drawn`：勾画出来多少。`part` 是只选了一部分的一横。
fn check(drawn: f32, part: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let (primary, ink, edge) = (theme.primary, theme.primary_foreground, theme.input);
    let points: &[(f32, f32)] = match part {
        true => &[(4.5, 8.), (11.5, 8.)],
        false => &[(3.8, 8.4), (6.5, 11.1), (12.1, 5.1)],
    };
    div()
        .flex_none()
        .relative()
        .size(px(16.))
        .rounded(px(5.))
        .map(|el| match drawn > 0. {
            true => el.bg(primary.opacity((drawn * 3.).min(1.))),
            false => el.border(px(1.5)).border_color(edge),
        })
        .when(drawn > 0., |el| {
            el.child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let at = |(x, y): (f32, f32)| bounds.origin + point(px(x), px(y));
                        if let Some(path) = stroke(points, drawn, at) {
                            window.paint_path(path, ink);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
        })
}

/// 折线 `points` 画到 `drawn`（0～1）为止。
fn stroke(
    points: &[(f32, f32)],
    drawn: f32,
    at: impl Fn((f32, f32)) -> Point<Pixels>,
) -> Option<Path<Pixels>> {
    let far = |a: (f32, f32), b: (f32, f32)| (b.0 - a.0).hypot(b.1 - a.1);
    let total: f32 = points.windows(2).map(|two| far(two[0], two[1])).sum();
    let mut left = total * drawn;
    let mut line = PathBuilder::stroke(px(1.8));
    line.move_to(at(*points.first()?));
    for two in points.windows(2) {
        let (from, to) = (two[0], two[1]);
        let long = far(from, to);
        let part = (left / long).min(1.);
        if part <= 0. {
            break;
        }
        line.line_to(at((
            from.0 + (to.0 - from.0) * part,
            from.1 + (to.1 - from.1) * part,
        )));
        left -= long;
    }
    line.build().ok()
}

/// 数字变了滚一下：变大从下往上，变小从上往下。
fn rolled(text: &str, (n, way): (u32, f32)) -> Div {
    let digits = n.to_string();
    let Some((before, after)) = text.split_once(&digits) else {
        return div().child(text.to_string());
    };
    let said = |text: &str| (!text.is_empty()).then(|| div().child(text.to_string()));
    let number = div().relative().child(digits).with_animation(
        ("repo-roll", n as usize),
        Animation::new(Duration::from_millis(240)).with_easing(ease_out_quint()),
        move |el, at| el.opacity(at).top(px(way * 9. * (1. - at))),
    );
    h_flex()
        .whitespace_nowrap()
        .overflow_hidden()
        .children(said(before))
        .child(number)
        .children(said(after))
}

// ---------- 仓库 ----------

/// 仓库在 [`PickItem::id`] 里的写法。
pub fn id_of(entry: &RepoEntry) -> String {
    format!("{}\0{}", machine_of(entry), entry.path)
}

/// 仓库在不在工作区 `key` 里（子仓库跟着它所在的仓库算）。
pub fn inside(app: &AppState, key: &WorkspaceKey, entry: &RepoEntry) -> bool {
    app.members(key)
        .iter()
        .any(|member| member.same_repo(entry) || member.contains(entry))
}

/// 主机 `host` 上的工作区：给 [`RepoGive::named`]。
pub fn spaces(app: &AppState, host: &str) -> Vec<(String, String)> {
    (app.workspaces_on(host).unwrap_or_default().into_iter())
        .map(|(key, name, _)| (key.id, name))
        .collect()
}

/// 仓库在 `host` 的哪几个工作区里。
pub fn spaces_of(app: &AppState, host: &str, entry: &RepoEntry) -> Vec<String> {
    (app.workspaces_on(host).unwrap_or_default().into_iter())
        .filter(|(key, ..)| inside(app, key, entry))
        .map(|(key, ..)| key.id)
        .collect()
}

/// 主机 `host` 上的这些仓库照工作区分：各组，一个仓库一项。
pub fn of_repos(
    app: &AppState,
    host: &str,
    entries: &[RepoEntry],
) -> (Vec<(String, String)>, Vec<PickItem>) {
    let one = |entry: &RepoEntry| PickItem {
        id: id_of(entry),
        name: app.repo_name(entry).to_string(),
        note: entry.path.clone(),
        groups: spaces_of(app, host, entry),
        ..PickItem::default()
    };
    (spaces(app, host), entries.iter().map(one).collect())
}

// ---------- 选好的小牌 ----------

/// 点了一个小牌的叉：它的编号。
pub struct Dropped(pub String);

#[derive(Default)]
struct Plate {
    /// 排在哪（相对整块）
    at: Option<Point<Pixels>>,
    /// 从哪滑过来、什么时候开始
    slid: Option<(Point<Pixels>, Instant)>,
    /// 什么时候来的；一开始就有的没有
    born: Option<Instant>,
}

/// 选好的几个，一个一个小牌：新来的弹进来，少了一个其余的补位。
pub struct Names {
    /// 编号、名字
    list: Vec<(String, String)>,
    /// 一个都没有时写的；真：是没选全，要人补
    empty: (SharedString, bool),
    off: bool,
    plates: HashMap<String, Plate>,
    first: bool,
}

impl EventEmitter<Dropped> for Names {}

const SLIDE: f32 = 0.28;
const POP: f32 = 0.26;

fn eased(since: Instant, long: f32) -> f32 {
    let past = Instant::now().saturating_duration_since(since);
    1. - (1. - (past.as_secs_f32() / long).min(1.)).powi(3)
}

impl Names {
    pub fn new(empty: impl Into<SharedString>, bad: bool) -> Self {
        Self {
            list: Vec::new(),
            empty: (empty.into(), bad),
            off: false,
            plates: HashMap::new(),
            first: true,
        }
    }

    /// 换一句空着时写的。
    pub fn say(&mut self, empty: impl Into<SharedString>, bad: bool) {
        self.empty = (empty.into(), bad);
    }

    /// `off`：灰着，去不掉。
    pub fn give(&mut self, list: Vec<(String, String)>, off: bool) {
        self.off = off;
        let first = std::mem::take(&mut self.first);
        if self.list == list && !first {
            return;
        }
        let now = Instant::now();
        let mut old = std::mem::take(&mut self.plates);
        let mut late = 0;
        for (id, _) in &list {
            let plate = old.remove(id).unwrap_or_else(|| {
                late += 1;
                Plate {
                    born: (!first).then(|| now + STAGGER * late.min(8)),
                    ..Plate::default()
                }
            });
            self.plates.insert(id.clone(), plate);
        }
        self.list = list;
    }

    /// 小牌 `id` 排到了 `at`：还要挪多少才在它原来的地方。
    fn slide(&mut self, id: &str, at: Point<Pixels>) -> Point<Pixels> {
        let Some(plate) = self.plates.get_mut(id) else {
            return Point::default();
        };
        let left = |plate: &Plate| match plate.slid {
            Some((from, since)) => from * (1. - eased(since, SLIDE)),
            None => Point::default(),
        };
        if let Some(was) = plate.at.filter(|was| *was != at) {
            plate.slid = Some((was + left(plate) - at, Instant::now()));
        }
        plate.at = Some(at);
        left(plate)
    }

    fn moving(&self) -> bool {
        let fresh = |since: Instant, long: f32| since.elapsed().as_secs_f32() < long;
        (self.plates.values()).any(|plate| {
            plate.slid.is_some_and(|(_, since)| fresh(since, SLIDE))
                || plate.born.is_some_and(|since| fresh(since, POP))
        })
    }
}

impl Render for Names {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let still = cx.reduce_motion();
        if !still && self.moving() {
            window.request_animation_frame();
        }
        let theme = cx.theme();
        let (muted, warn, hover, fg) = (
            theme.muted_foreground,
            theme.warning,
            theme.list_hover,
            theme.foreground,
        );
        let origin: Rc<std::cell::Cell<Point<Pixels>>> = Rc::default();
        let corner = origin.clone();
        let (off, own) = (self.off, cx.entity());
        let plates: Vec<_> = (self.list.iter().enumerate())
            .map(|(at, (id, name))| {
                let born = self.plates.get(id).and_then(|plate| plate.born);
                let shown = match born {
                    Some(since) if !still => eased(since, POP),
                    _ => 1.,
                };
                let gone = id.clone();
                let plate = h_flex()
                    .id(("name", at))
                    .test_support()
                    .aria_label(name.clone())
                    .relative()
                    .top(px(6. * (1. - shown)))
                    .opacity(shown)
                    .h(px(26.))
                    .max_w_full()
                    .pl(px(10.))
                    .pr(px(if off { 10. } else { 4. }))
                    .gap(px(4.))
                    .rounded(px(7.))
                    .bg(hover)
                    .text_size(ui::text_px(12.5))
                    .child(ui::clipped(("name-text", at), name.clone()).flex_shrink(1.))
                    .when(!off, |el| {
                        el.child(
                            div()
                                .id(("name-drop", at))
                                .test_support()
                                .aria_label(tf!("移除 {name}", name))
                                .flex_none()
                                .size(px(20.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(5.))
                                .cursor_pointer()
                                .text_color(muted)
                                .hover(|s| s.bg(hover).text_color(fg))
                                .child(Icon::new(IconName::X).size(px(11.)))
                                .tooltip(|window, cx| ui::tip(tr("移除"), window, cx))
                                .on_click(
                                    cx.listener(move |_, _, _, cx| cx.emit(Dropped(gone.clone()))),
                                ),
                        )
                    });
                Shift {
                    child: plate.into_any_element(),
                    id: id.clone(),
                    names: own.clone(),
                    origin: origin.clone(),
                    still,
                }
            })
            .collect();
        let (empty, bad) = self.empty.clone();
        h_flex()
            .relative()
            .w_full()
            .flex_wrap()
            .gap(px(6.))
            .child(
                canvas(
                    move |bounds, _, _| corner.set(bounds.origin),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .when(plates.is_empty() && !empty.is_empty(), |el| {
                el.child(
                    div()
                        .id("names-empty")
                        .test_support()
                        .aria_label(empty.clone())
                        .text_size(ui::text_px(12.5))
                        .text_color(if bad { warn } else { muted })
                        .child(empty),
                )
            })
            .children(plates)
    }
}

/// 照 [`Names::slide`] 挪开一点画的一块。
struct Shift {
    child: AnyElement,
    id: String,
    names: Entity<Names>,
    origin: Rc<std::cell::Cell<Point<Pixels>>>,
    still: bool,
}

impl IntoElement for Shift {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Shift {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let at = bounds.origin - self.origin.get();
        let off = self.names.update(cx, |names, _| names.slide(&self.id, at));
        let off = if self.still { Point::default() } else { off };
        if off != Point::default() {
            window.request_animation_frame();
        }
        window.with_element_offset(off, |window| self.child.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use gpui_kit::{point, px};

    use super::{Names, stroke};

    #[test]
    fn 勾画到一半停在折线中间() {
        let at = |(x, y): (f32, f32)| point(px(x), px(y));
        let points = [(0., 0.), (10., 0.), (10., 10.)];
        let far = |drawn: f32| stroke(&points, drawn, at).unwrap().bounds;
        assert!(far(0.25).right() < px(7.) && far(0.25).bottom() < px(2.));
        assert!(far(1.).bottom() >= px(10.));
    }

    #[test]
    fn 小牌_头一次的不弹_后来的弹_补位的从原处滑() {
        let mut names = Names::new("", false);
        let list = |ids: &[&str]| {
            ids.iter()
                .map(|id| (id.to_string(), id.to_string()))
                .collect()
        };
        names.give(list(&["a", "b"]), false);
        assert!(!names.moving());
        names.slide("a", point(px(0.), px(0.)));
        names.slide("b", point(px(50.), px(0.)));
        names.give(list(&["b", "c"]), false);
        assert!(names.plates["c"].born.is_some() && !names.plates.contains_key("a"));
        let off = names.slide("b", point(px(0.), px(0.)));
        assert!(off.x > px(45.), "{off:?}");
    }
}
