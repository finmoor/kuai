//! 选哪一家、哪个模型、想多深、多快的弹层。对话、新建会话、定时任务、写提交说明、整理记忆用的都是它：列什么、
//! 怎么退档由 [`fr_front::pick`] 算，这里画，点了什么交给主人（[`AiEvent`]）。
//!
//! 主人每次画之前把列哪几家、选着的（[`AiGive`]）和模型从哪读（[`AiRead`]）交进来（[`AiPick::give`]），再用
//! [`AiPick::popover`] 画按钮。

use std::sync::Arc;

use fr_channel::Connection;
use fr_core::i18n::tr;
use fr_core::oneshot::{Able, Setting};
use fr_core::tf;
use fr_front::pick::{
    AiKept, AiLook, AiNow, AiRule, AiSeat, AiSource, look, oneshot_seats, preset_of, settle,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Enter, InputEvent, InputState};
use gpui_kit::component::popover::PopoverState;
use gpui_kit::component::{ActiveTheme as _, Icon, Selectable, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::dropper::Dropper;
use crate::strip::{Card, Chosen, Strip};
use crate::{caps, fonts, logo, pick, presets, ui};

/// 弹层多宽
const WIDE: f32 = 392.;
/// 模型列表最高多高
const LIST: f32 = 156.;

/// 一家的模型读到哪了。
#[derive(Clone, Default)]
pub enum AiRead {
    #[default]
    Loading,
    Failed(String),
    Ready(AiSource),
    /// 还没读到，先列着常用的几个；没读成的带着原因
    Meanwhile(AiSource, Option<String>),
}

impl AiRead {
    fn source(&self) -> Option<&AiSource> {
        match self {
            AiRead::Ready(source) | AiRead::Meanwhile(source, _) => Some(source),
            AiRead::Loading | AiRead::Failed(_) => None,
        }
    }
}

/// 主人交进来的。
#[derive(Clone, Default)]
pub struct AiGive {
    pub seats: Vec<AiSeat>,
    pub now: AiNow,
    pub rule: AiRule,
    /// 换一家是转交：点了先看，按了「转交给」才算
    pub hand_off: bool,
    /// 各家以前选的；不给的只记弹层里换来换去的
    pub kept: Option<AiKept>,
    /// 头一行「沿用…」：写什么、正沿用着
    pub follow: Option<(SharedString, bool)>,
    /// 能重新读模型列表：悬停写的
    pub reload: Option<SharedString>,
    /// 最底下的一句
    pub note: Option<SharedString>,
}

pub enum AiEvent {
    /// 打开、关上了
    Open(bool),
    /// 换成这样
    Set(AiNow),
    HandOff(AiNow),
    Follow,
    /// 重新读这一家的模型
    Reload(AiSeat),
}

/// 写提交说明、整理记忆交进来的：主机上做得了的几个预设，`now` 是选着的。
pub fn oneshot(setting: &Setting, now: AiNow, machine: &str, cx: &App) -> AiGive {
    let all = presets::all(machine, cx);
    let used = |id: &str| {
        let preset = all.iter().find(|preset| preset.id == id)?;
        crate::quota_state::weekly_used(machine, &preset.name, cx)
    };
    AiGive {
        seats: oneshot_seats(setting, used),
        now,
        rule: AiRule::oneshot(),
        ..AiGive::default()
    }
}

/// 同 [`caps::read`]；这一家单独问一句时不能换速度的，不列速度。
pub fn read_oneshot(
    setting: &Setting,
    conn: Option<&Arc<Connection>>,
    machine: &str,
    seat: &AiSeat,
    cx: &mut App,
) -> AiRead {
    let mut read = caps::read(conn, machine, seat, cx);
    let own = |one: &&Able| one.preset == preset_of(&seat.id) && one.program == seat.program;
    let tiers = (setting.programs.iter()).any(|one| own(&one) && one.tiers);
    if let AiRead::Ready(AiSource::Caps { caps, .. }) = &mut read
        && !tiers
    {
        for model in &mut caps.models {
            model.tiers.clear();
        }
    }
    read
}

/// 在看的一家：选着什么，它的模型。
#[derive(Clone, Default)]
struct Side {
    now: AiNow,
    read: AiRead,
}

impl Side {
    fn new(
        now: &AiNow,
        rule: &AiRule,
        seats: &[AiSeat],
        read: &mut dyn FnMut(&AiSeat) -> AiRead,
    ) -> Self {
        let read = (seats.iter().find(|seat| seat.id == now.seat))
            .map_or(AiRead::Ready(AiSource::None), read);
        let now = match read.source() {
            Some(source) => settle(source, rule, now),
            None => now.clone(),
        };
        Self { now, read }
    }

    fn look(&self, rule: &AiRule, query: &str) -> AiLook {
        match self.read.source() {
            Some(source) => look(source, rule, &self.now, query),
            None => AiLook::default(),
        }
    }
}

/// 转交是另开一个会话：能不指定模型，照程序自己的设置。
fn fresh(rule: &AiRule) -> AiRule {
    AiRule {
        usual: true,
        ..rule.clone()
    }
}

pub struct AiPick {
    id: &'static str,
    give: AiGive,
    own: Side,
    /// 点了另一家、还没按「转交给」
    to: Option<Side>,
    kept: AiKept,
    strip: Entity<Strip>,
    query: Entity<InputState>,
    focus: FocusHandle,
    list: ScrollHandle,
    /// 露出选着的那一行
    reveal: bool,
    open: bool,
    popover: WeakEntity<PopoverState>,
    /// 换了几次、往哪边换：下面几节从那边滑进来
    turns: usize,
    way: f32,
    /// 上一帧有没有搜索框、里面提示什么
    searched: bool,
    hint: String,
    _subs: [Subscription; 2],
}

impl EventEmitter<AiEvent> for AiPick {}

impl AiPick {
    /// `id`：弹层的元素编号。
    pub fn new(id: &'static str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let strip = cx.new(|cx| Strip::cards("ai-seat", cx));
        let query = cx.new(|cx| InputState::new(window, cx));
        let _subs = [
            cx.subscribe_in(
                &strip,
                window,
                |this: &mut Self, _, Chosen(key), window, cx| this.turn(key.clone(), window, cx),
            ),
            cx.subscribe(&query, |this: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.list.set_offset(Point::default());
                    cx.notify();
                }
            }),
        ];
        Self {
            id,
            give: AiGive::default(),
            own: Side::default(),
            to: None,
            kept: AiKept::default(),
            strip,
            query,
            focus: cx.focus_handle(),
            list: ScrollHandle::new(),
            reveal: false,
            open: false,
            popover: WeakEntity::new_invalid(),
            turns: 0,
            way: 0.,
            searched: false,
            hint: String::new(),
            _subs,
        }
    }

    /// 开着。没开着的不用为它去读模型。
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// 画之前交进来。`read` 说一家的模型读到哪了，没读过的顺便去读；点了另一家还没转交的也问它。
    pub fn give(&mut self, give: AiGive, mut read: impl FnMut(&AiSeat) -> AiRead) {
        self.own = Side::new(&give.now, &give.rule, &give.seats, &mut read);
        let there = |now: &AiNow| {
            let own = now.seat == give.now.seat;
            give.hand_off && !own && give.seats.iter().any(|seat| seat.id == now.seat)
        };
        self.to = (self.to.take())
            .filter(|to| there(&to.now))
            .map(|to| Side::new(&to.now, &fresh(&give.rule), &give.seats, &mut read));
        self.give = give;
    }

    /// 选着的，退过档的。
    pub fn now(&self) -> &AiNow {
        &self.own.now
    }

    pub fn seat(&self) -> Option<&AiSeat> {
        self.find(&self.own.now.seat)
    }

    pub fn seat_of(&self, id: &str) -> Option<&AiSeat> {
        self.find(id)
    }

    /// 按钮上写的：输入框里的（「gpt-6.2-sol · 低」），和带上是哪一家的。还没读到有哪些模型时照记着的写。
    pub fn words(&self) -> (String, String) {
        let look = self.look();
        let seat = self.seat().map_or("", |seat| &seat.name);
        if look.models {
            return (look.short.clone(), look.full(seat));
        }
        if self.own.read.source().is_some() {
            return (seat.to_string(), seat.to_string());
        }
        let now = self.now();
        let mut short = match now.model.as_str() {
            "" => tr("默认模型").to_string(),
            model => model.to_string(),
        };
        if !now.effort.is_empty() {
            short = format!("{short} · {}", fr_core::task_text::effort(&now.effort));
        }
        let full = format!("{seat} · {short}");
        (short, full)
    }

    /// 按钮上写的照它。
    pub fn look(&self) -> AiLook {
        self.own.look(&self.give.rule, "")
    }

    /// 弹层里在看的这一家照哪几条规矩。
    fn rule(&self) -> AiRule {
        match self.to {
            Some(_) => fresh(&self.give.rule),
            None => self.give.rule.clone(),
        }
    }

    fn find(&self, seat: &str) -> Option<&AiSeat> {
        self.give.seats.iter().find(|one| one.id == seat)
    }

    /// 弹层里在看的。
    fn side(&self) -> &Side {
        self.to.as_ref().unwrap_or(&self.own)
    }

    fn turn(&mut self, seat: String, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.side().now.clone();
        let follows = matches!(self.give.follow, Some((_, true)));
        if was.seat == seat && !follows {
            return;
        }
        let place = |id: &str| self.give.seats.iter().position(|seat| seat.id == id);
        self.way = match place(&seat) > place(&was.seat) {
            true => 1.,
            false => -1.,
        };
        self.turns += 1;
        self.reveal = true;
        self.searched = false;
        self.query
            .update(cx, |query, cx| query.set_value("", window, cx));
        let mut next = self.kept.turn(&was, &seat);
        if let Some(kept) = &self.give.kept {
            next = (kept.0.get(&seat).cloned()).unwrap_or_default();
            next.seat = seat;
        }
        match self.give.hand_off {
            true if next.seat == self.give.now.seat => self.to = None,
            true => {
                self.to = Some(Side {
                    now: next,
                    read: AiRead::Loading,
                })
            }
            false => cx.emit(AiEvent::Set(next)),
        }
        cx.notify();
    }

    fn change(&mut self, edit: impl FnOnce(&mut AiNow), cx: &mut Context<Self>) {
        let side = self.side();
        let mut next = side.now.clone();
        edit(&mut next);
        if let Some(source) = side.read.source() {
            next = settle(source, &self.rule(), &next);
        }
        match &mut self.to {
            Some(to) => to.now = next,
            None if next != self.own.now || self.give.follow.is_some() => {
                cx.emit(AiEvent::Set(next))
            }
            None => {}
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

    fn opened(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open = open;
        self.to = None;
        self.turns = 0;
        self.reveal = open;
        self.query
            .update(cx, |query, cx| query.set_value("", window, cx));
        if open {
            self.strip.update(cx, |strip, _| strip.reopen());
        }
        cx.emit(AiEvent::Open(open));
        cx.notify();
    }

    /// 不在输入框里的按钮：标志，后面是 `said`；不给的写哪一家、模型、思考深度。
    pub fn button(&self, id: &'static str, said: Option<String>, cx: &App) -> Button {
        let full = said.unwrap_or_else(|| self.words().1);
        let mark = self.seat().map(|seat| logo::seat(seat, 14.));
        ui::field_button(Button::new(id), cx)
            .small()
            .min_w_0()
            .accessibility_label(full.clone())
            .child(
                h_flex()
                    .min_w_0()
                    .gap(px(7.))
                    .children(mark)
                    .child(ui::clipped((id, 0usize), full)),
            )
            .dropdown_caret(true)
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
        let focus = match (own.look().search, own.rowed()) {
            (true, _) => own.query.focus_handle(cx),
            (false, true) => own.strip.focus_handle(cx),
            (false, false) => own.focus.clone(),
        };
        let (opened, body) = (this.downgrade(), this.clone());
        shape(Dropper::new(own.id))
            .focus(focus)
            .on_open(move |open, window, cx| {
                opened
                    .update(cx, |this, cx| this.opened(open, window, cx))
                    .ok();
            })
            .build(
                trigger,
                move |popover, _, cx| {
                    body.update(cx, |this, _| this.popover = popover.clone());
                    body.clone().into_any_element()
                },
                window,
                cx,
            )
    }

    // ---------- 画 ----------

    /// 画不画第一排：对话里没有别的能转交的不画。
    fn rowed(&self) -> bool {
        let seats = self.give.seats.len();
        seats > usize::from(self.give.hand_off)
    }

    fn models(&self, look: &AiLook, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let head = pick::section_head(tr("模型"), cx).when_some(
            self.give.reload.clone().filter(|_| !self.loading()),
            |head, tip| {
                head.child(
                    div()
                        .id("ai-reload")
                        .test_support()
                        .aria_label(tr("重新读取"))
                        .cursor_pointer()
                        .hover(|s| s.text_color(cx.theme().foreground))
                        .child(Icon::new(IconName::RefreshCw).size(px(12.)))
                        .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                        .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                )
            },
        );
        let mut list = v_flex()
            .id("ai-models")
            .max_h(px(LIST))
            .overflow_y_scroll()
            .track_scroll(&self.list);
        match &self.side().read {
            AiRead::Loading | AiRead::Failed(_) => {}
            AiRead::Ready(_) | AiRead::Meanwhile(..) => {
                let mut group = "";
                for (at, row) in look.rows.iter().enumerate() {
                    if row.group != group && !row.group.is_empty() {
                        list = list.child(
                            div()
                                .px(px(10.))
                                .pt(px(6.))
                                .pb(px(2.))
                                .text_size(fonts::chat_px(12.))
                                .text_color(muted)
                                .child(row.group.clone()),
                        );
                    }
                    group = &row.group;
                    let (id, detail) = (row.id.clone(), row.detail.clone());
                    list = list.child(
                        pick::row(("ai-model", at), true, row.on, cx)
                            .flex_none()
                            .test_support()
                            .aria_label(row.name.clone())
                            .aria_selected(row.on)
                            .child(pick::model_line(row.name.clone(), &row.detail, cx))
                            .when(!detail.is_empty(), |el| {
                                el.tooltip(move |window, cx| ui::tip(detail.clone(), window, cx))
                            })
                            .when(row.on, |el| el.child(pick::check(cx)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change(|now| now.model = id.clone(), cx)
                            })),
                    );
                }
                if !look.custom.is_empty() {
                    list = list.child(
                        pick::row("ai-custom", true, false, cx)
                            .flex_none()
                            .test_support()
                            .aria_label(look.custom.clone())
                            .child(look.custom.clone())
                            .on_click(cx.listener(|this, _, window, cx| this.fill(window, cx))),
                    );
                }
                if !look.empty.is_empty() {
                    list = list.child(pick::empty(look.empty.clone(), cx));
                }
            }
        }
        let state = match &self.side().read {
            AiRead::Ready(_) => None,
            AiRead::Loading | AiRead::Meanwhile(_, None) => {
                Some(pick::empty(tr("正在读取模型列表…"), cx))
            }
            AiRead::Failed(why) | AiRead::Meanwhile(_, Some(why)) => {
                let text = tf!("模型列表读取失败：{err}", err = why.as_str());
                let again = ui::link_text("ai-again", tr("重试"), cx)
                    .test_support()
                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx)));
                Some(
                    pick::empty(text, cx)
                        .whitespace_normal()
                        .child(h_flex().pt(px(4.)).child(again)),
                )
            }
        };
        v_flex()
            .child(head)
            .when(look.search, |el| {
                el.child(pick::search_box(&self.query, cx).pb(px(4.)))
            })
            .child(list)
            .children(state)
    }

    fn loading(&self) -> bool {
        matches!(self.side().read, AiRead::Loading)
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if let Some(seat) = self.find(&self.side().now.seat) {
            cx.emit(AiEvent::Reload(seat.clone()));
        }
        cx.notify();
    }

    fn typed(&self, cx: &App) -> String {
        self.query.read(cx).value().trim().to_string()
    }

    /// 用搜索框里的字当模型。
    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.typed(cx);
        self.query
            .update(cx, |query, cx| query.set_value("", window, cx));
        self.reveal = true;
        self.change(|now| now.model = model, cx);
    }

    /// 搜索框里按回车：选头一个，关上。点了另一家还没转交的不关。
    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.typed(cx);
        let look = self.side().look(&self.rule(), &typed);
        match (typed.is_empty(), look.rows.first()) {
            (true, _) => {}
            (false, Some(row)) => {
                let id = row.id.clone();
                self.change(|now| now.model = id, cx);
            }
            (false, None) if !look.custom.is_empty() => self.fill(window, cx),
            (false, None) => return,
        }
        if self.to.is_none() {
            self.close(window, cx);
        }
    }

    /// 思考深度：标题右边写现在的一档，下面一条能点的刻度，左边快、右边深。
    fn efforts(&self, look: &AiLook, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (fg, muted, primary) = (theme.foreground, theme.muted_foreground, theme.primary);
        let track = fg.opacity(0.14);
        let at = usize::try_from(look.effort_at).ok();
        let last = look.efforts.len().saturating_sub(1);
        let stops =
            look.efforts.iter().enumerate().map(|(n, level)| {
                let half = |shown: bool, used: bool| {
                    div()
                        .flex_1()
                        .h(px(4.))
                        .when(shown, |el| el.bg(if used { primary } else { track }))
                };
                let (id, name) = (level.id.clone(), SharedString::from(level.name.clone()));
                div()
                    .id(SharedString::from(format!("ai-effort-{id}")))
                    .test_support()
                    .aria_label(name.clone())
                    .aria_selected(at == Some(n))
                    .relative()
                    .flex_1()
                    .h(px(26.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .child(half(n > 0, at.is_some_and(|at| n <= at)))
                    .child(half(n < last, at.is_some_and(|at| n < at)))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(match at == Some(n) {
                                true => div().size(px(16.)).rounded_full().bg(primary),
                                false => div().size(px(7.)).rounded_full().bg(match at {
                                    Some(at) if n < at => primary,
                                    _ => muted.opacity(0.55),
                                }),
                            }),
                    )
                    .tooltip(move |window, cx| ui::tip(name.clone(), window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change(|now| now.effort = id.clone(), cx)
                    }))
            });
        let stops: Vec<_> = stops.collect();
        let small = |text: &'static str| {
            div()
                .text_size(fonts::chat_px(12.))
                .text_color(muted)
                .child(text)
        };
        let head = pick::section_head(tr("思考深度"), cx)
            .when(look.effort_back, |head| {
                head.child(
                    ui::link_text("ai-effort-", tr("默认"), cx)
                        .test_support()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.change(|now| now.effort = String::new(), cx)
                        })),
                )
            })
            .child(
                div()
                    .id("ai-effort-now")
                    .test_support()
                    .aria_label(look.effort.clone())
                    .when(!stops.is_empty(), |el| el.text_color(fg))
                    .child(look.effort.clone()),
            );
        v_flex().child(head).when(!stops.is_empty(), |el| {
            el.child(h_flex().px(px(4.)).children(stops)).child(
                h_flex()
                    .justify_between()
                    .px(px(10.))
                    .pb(px(6.))
                    .child(small(tr("更快")))
                    .child(small(tr("更聪明"))),
            )
        })
    }

    fn speeds(&self, look: &AiLook, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let segs: Vec<_> = (look.tiers.iter())
            .map(|tier| {
                let on = tier.id == look.tier;
                let (id, detail) = (tier.id.clone(), tier.detail.clone());
                ui::seg(
                    SharedString::from(format!("ai-tier-{id}")),
                    tier.name.clone(),
                    on,
                    cx,
                )
                .test_support()
                .aria_label(tier.name.clone())
                .aria_selected(on)
                .when(!tier.usable, |el| el.opacity(0.42).cursor_default())
                .when(!detail.is_empty(), |el| {
                    el.tooltip(move |window, cx| ui::tip(detail.clone(), window, cx))
                })
                .when(tier.usable && !on, |el| {
                    el.on_click(cx.listener(move |this, _, _, cx| {
                        this.change(|now| now.tier = id.clone(), cx)
                    }))
                })
            })
            .collect();
        h_flex()
            .pl(px(10.))
            .pr(px(6.))
            .py(px(6.))
            .gap(px(10.))
            .child(
                div()
                    .flex_1()
                    .text_size(fonts::chat_px(12.))
                    .text_color(muted)
                    .child(tr("速度")),
            )
            .child(ui::segs(cx).children(segs))
    }

    /// 点了另一家：要按这里才转。
    fn hand_off(&self, to: &Side, cx: &mut Context<Self>) -> Div {
        let name = self.find(&to.now.seat).map_or("", |seat| &seat.name);
        h_flex()
            .gap(px(12.))
            .mx(px(4.))
            .mt(px(6.))
            .mb(px(4.))
            .pt(px(9.))
            .pb(px(2.))
            .pl(px(6.))
            .pr(px(4.))
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .text_size(fonts::chat_px(12.))
                    .line_height(relative(1.45))
                    .text_color(cx.theme().muted_foreground)
                    .child(tr("新会话读取此对话后继续，原会话保留。")),
            )
            .child(
                Button::new("ai-hand-off")
                    .primary()
                    .small()
                    .max_w(px(180.))
                    .label(tf!("转交给 {name}", name))
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Some(to) = &this.to {
                            cx.emit(AiEvent::HandOff(to.now.clone()));
                            this.close(window, cx);
                        }
                    })),
            )
    }

    fn follow(&self, text: SharedString, on: bool, cx: &mut Context<Self>) -> impl IntoElement {
        pick::row("ai-follow", true, on, cx)
            .test_support()
            .aria_label(text.clone())
            .aria_selected(on)
            .child(div().flex_1().min_w_0().truncate().child(text))
            .when(on, |row| row.child(pick::check(cx)))
            .on_click(cx.listener(|this, _, window, cx| {
                cx.emit(AiEvent::Follow);
                this.close(window, cx);
            }))
    }
}

impl Render for AiPick {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let typed = self.typed(cx);
        let look = self.side().look(&self.rule(), &typed);
        let hint = match look.search_hint.is_empty() {
            true => tr("搜索模型").to_string(),
            false => look.search_hint.clone(),
        };
        if self.hint != hint {
            self.hint = hint.clone();
            self.query
                .update(cx, |query, cx| query.set_placeholder(hint, window, cx));
        }
        // 读到了才知道要搜索框：打开、点了一家就能打字；用方向键换过来的还停在那一排
        let typing = self.turns == 0 || !window.last_input_was_keyboard();
        if self.open && look.search && !self.searched && typing {
            self.query.focus_handle(cx).focus(window, cx);
        }
        self.searched = look.search;
        if self.reveal
            && let Some(at) = look.rows.iter().position(|row| row.on)
        {
            self.reveal = false;
            let heads = (look.rows[..=at].iter().enumerate())
                .filter(|(n, row)| {
                    let before = n.checked_sub(1).map_or("", |n| &look.rows[n].group);
                    !row.group.is_empty() && row.group != before
                })
                .count();
            self.list.scroll_to_item(at + heads);
        }
        let on = self.side().now.seat.clone();
        let cards = (self.give.seats.iter())
            .map(|seat| Card {
                key: seat.id.clone(),
                name: seat.name.clone().into(),
                tip: match seat.why.is_empty() {
                    true => seat.tip.clone().into(),
                    false => format!("{} · {}", seat.name, seat.why).into(),
                },
                logo: Some(logo::seat(seat, 20.)),
                off: !seat.why.is_empty() && seat.id != on,
                ..Card::default()
            })
            .collect();
        self.strip.update(cx, |strip, _| strip.give(cards, &on));
        // 只开终端的、认不出的没有下面几节
        let known = look.models || self.side().read.source().is_none();
        let ready = look.models;
        let way = self.way * 14.;
        let body = known.then(|| {
            v_flex()
                .relative()
                .child(self.models(&look, cx))
                .when(ready, |el| el.child(self.efforts(&look, cx)))
                .when(!look.tiers.is_empty(), |el| {
                    el.child(self.speeds(&look, cx))
                })
                .with_animation(
                    ("ai-body", self.turns),
                    Animation::new(std::time::Duration::from_millis(240))
                        .with_easing(ease_out_quint()),
                    move |el, at| match way == 0. {
                        true => el,
                        false => el.opacity(at).left(px(way * (1. - at))),
                    },
                )
        });
        let follow = self.give.follow.clone();
        let follow = follow.map(|(text, on)| self.follow(text, on, cx).into_any_element());
        let to = self.to.as_ref().map(|to| self.hand_off(to, cx));
        let note = (self.give.note.clone()).filter(|_| self.to.is_none());
        let row = self.rowed();
        let none = (self.give.seats.is_empty()).then(|| pick::empty(tr("没有可用的程序"), cx));
        v_flex()
            .id("ai-pick")
            .test_support()
            .track_focus(&self.focus)
            .w(px(WIDE))
            .p(px(5.))
            .overflow_hidden()
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                cx.stop_propagation();
                this.enter(window, cx);
            }))
            .children(follow)
            .when(row, |el| {
                el.child(div().px(px(2.)).pt(px(2.)).child(self.strip.clone()))
            })
            .children(none)
            .children(body)
            .children(note.map(|note| {
                div()
                    .px(px(10.))
                    .pt(px(4.))
                    .pb(px(6.))
                    .text_size(fonts::chat_px(12.))
                    .text_color(cx.theme().muted_foreground)
                    .child(note)
            }))
            .children(to)
    }
}
