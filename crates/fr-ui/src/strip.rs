//! 横着的一排：选预设的卡片、工作区的标签。放不下的横着滑，滑到边上的收成一摞；选中的框滑过去。画在哪由
//! [`fr_front::deck::Strip`] 算，这里照它画，把拖、滚轮、方向键交给它。

use std::time::Instant;

use fr_front::deck;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::logo::Logo;
use crate::{fonts, ui};

/// 排里的一个。
#[derive(Clone, Default, PartialEq)]
pub struct Card {
    pub key: String,
    pub name: SharedString,
    /// 标签后面的数；空的不写
    pub count: SharedString,
    /// 悬停写的；空的不写
    pub tip: SharedString,
    pub logo: Option<Logo>,
    /// 灰着，点不了
    pub off: bool,
}

/// 选了一个：它的 [`Card::key`]。
pub struct Chosen(pub String);

pub struct Strip {
    /// 各个的元素编号：`(id, 第几个)`
    id: &'static str,
    /// 标签：各照自己的宽度；不是的是卡片，放得下就均分
    tabs: bool,
    cards: Vec<Card>,
    on: Option<usize>,
    deck: deck::Strip,
    /// `deck` 选到哪了
    told: Option<usize>,
    /// 标签各多宽，照多大的字量的
    wide: Option<(f32, Vec<f32>)>,
    /// 上一帧什么时候，停稳了是 None
    last: Option<Instant>,
    moved: Instant,
    /// 刚拖过：松手不算点
    dragged: bool,
    focus: FocusHandle,
}

impl EventEmitter<Chosen> for Strip {}

impl Focusable for Strip {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// 这一帧怎么走：回真的接着要下一帧。系统关了动画的直接到位。
pub(crate) fn tick(
    last: &mut Option<Instant>,
    still: bool,
    step: impl FnOnce(Option<f32>) -> bool,
) -> bool {
    let now = Instant::now();
    if still {
        *last = None;
        step(None);
        return false;
    }
    let past = last.map_or(1. / 60., |last| (now - last).as_secs_f32());
    let moving = step(Some(past.min(1. / 20.)));
    *last = moving.then_some(now);
    moving
}

/// 缩放的字号分成几档：一点一点变的话，每一帧都要重新画一遍字形。
pub(crate) fn steady(scale: f32) -> f32 {
    (scale * 40.).round() / 40.
}

/// 托起来 `lift` 的底色、边线和影子；`back` 是下面垫着的颜色。
pub(crate) fn lifted(
    back: Hsla,
    lift: f32,
    (tint, line, shade): (f32, f32, f32),
    cx: &App,
) -> (Hsla, Vec<BoxShadow>) {
    let fg = cx.theme().foreground;
    let shadows = match lift > 0. {
        false => Vec::new(),
        true => vec![
            BoxShadow::new(px(0.), px(3.), black().opacity(lift * shade)).blur_radius(px(12.)),
            BoxShadow::new(px(0.), px(0.), fg.opacity(lift * line)).spread_radius(px(1.)),
        ],
    };
    (back.blend(fg.opacity(lift * tint)), shadows)
}

impl Strip {
    pub fn cards(id: &'static str, cx: &mut Context<Self>) -> Self {
        Self::new(id, false, cx)
    }

    pub fn tabs(id: &'static str, cx: &mut Context<Self>) -> Self {
        Self::new(id, true, cx)
    }

    fn new(id: &'static str, tabs: bool, cx: &mut Context<Self>) -> Self {
        Self {
            id,
            tabs,
            cards: Vec::new(),
            on: None,
            deck: deck::Strip::new(),
            told: None,
            wide: None,
            last: None,
            moved: Instant::now(),
            dragged: false,
            focus: cx.focus_handle(),
        }
    }

    /// 列哪几个、选着哪个。画之前交进来。
    pub fn give(&mut self, cards: Vec<Card>, on: &str) {
        let at = cards.iter().position(|card| card.key == on);
        if self.cards != cards {
            self.cards = cards;
            self.wide = None;
        }
        self.on = at;
    }

    /// 重新打开了：从一摞里展开。
    pub fn reopen(&mut self) {
        self.deck = deck::Strip::new();
        self.told = None;
        self.last = None;
    }

    fn high(&self) -> f32 {
        if self.tabs { 32. } else { 66. }
    }

    /// 旁边能选的下一个。
    fn beside(&self, way: isize) -> Option<usize> {
        let mut at = self.on? as isize + way;
        loop {
            let card = self.cards.get(usize::try_from(at).ok()?)?;
            if !card.off {
                return Some(at as usize);
            }
            at += way;
        }
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let way = match event.keystroke.key.as_str() {
            "left" => -1,
            "right" => 1,
            _ => return,
        };
        cx.stop_propagation();
        if let Some(at) = self.beside(way) {
            cx.emit(Chosen(self.cards[at].key.clone()));
        }
    }

    /// 一张里面写的；`scale` 是缩成几分之几。
    fn face(&self, card: &Card, scale: f32) -> Div {
        let logo = |size: f32| card.logo.clone().map(|logo| logo.size(size * scale));
        match self.tabs {
            true => h_flex()
                .gap(px(6. * scale))
                .px(px(12. * scale))
                .text_size(ui::text_px(12.5 * scale))
                .whitespace_nowrap()
                .children(logo(13.))
                .child(div().max_w(px(190.)).truncate().child(card.name.clone()))
                .when(!card.count.is_empty(), |tab| {
                    tab.child(div().opacity(0.6).child(card.count.clone()))
                }),
            false => v_flex()
                .items_center()
                .gap(px(6. * scale))
                .text_size(fonts::chat_px(11.5 * scale))
                .line_height(px(16. * scale))
                .children(logo(20.))
                .child(
                    div()
                        .max_w_full()
                        .px(px(2. * scale))
                        .truncate()
                        .child(card.name.clone()),
                ),
        }
    }

    /// 标签各要多宽。
    fn widths(&mut self, window: &mut Window, cx: &mut App) -> Vec<f32> {
        let size = f32::from(window.rem_size());
        if let Some((_, wide)) = (self.wide.as_ref()).filter(|(own, _)| *own == size) {
            return wide.clone();
        }
        let free = gpui_kit::size(AvailableSpace::MaxContent, AvailableSpace::MinContent);
        let wide: Vec<f32> = (self.cards.iter())
            .map(|card| {
                let mut face = self.face(card, 1.).into_any_element();
                // 两边各空 3；多一点，字不被截
                f32::from(face.layout_as_root(free, window, cx).width).ceil() + 7.
            })
            .collect();
        self.wide = Some((size, wide.clone()));
        wide
    }

    /// 量好了宽度：走一帧，摆好各张，从底下往上。
    fn lay(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<(AnyElement, Bounds<Pixels>)> {
        let width = f32::from(bounds.size.width);
        match self.tabs {
            true => {
                let wide = self.widths(window, cx);
                self.deck.fit_sizes(wide, width);
            }
            false => self.deck.fit_cards(self.cards.len() as u32, width),
        }
        if let Some(on) = self.on.filter(|on| self.told != Some(*on)) {
            self.deck.select(on as u32);
        }
        self.told = self.on;
        let deck = &mut self.deck;
        let moving = tick(&mut self.last, cx.reduce_motion(), |past| match past {
            Some(past) => deck.step(past),
            None => {
                deck.settle();
                false
            }
        });
        if moving {
            window.request_animation_frame();
        }

        let high = self.high() - if self.tabs { 2. } else { 4. };
        let place = |at: &deck::Place| {
            let tall = high * at.scale;
            let top = (self.high() - tall) / 2.;
            Bounds::new(
                bounds.origin + point(px(at.start), px(top)),
                size(px(at.size), px(tall)),
            )
        };
        let mut all: Vec<(i32, AnyElement, Bounds<Pixels>)> = (self.deck.cells().iter())
            .filter(|cell| cell.alpha > 0.02)
            .map(|cell| (cell.z, self.card(cell, window, cx), place(cell)))
            .collect();
        if self.on.is_some() {
            let ring = self.deck.ring();
            all.push((ring.z, self.ring(&ring, cx), place(&ring)));
        }
        all.sort_by_key(|(z, ..)| *z);
        (all.into_iter()).map(|(_, one, at)| (one, at)).collect()
    }

    /// 四周空出来的
    fn inset(&self, scale: f32) -> (Pixels, Pixels) {
        let side = if self.tabs { 3. } else { 2. };
        (px(side * scale), px(2. * scale))
    }

    fn round(&self, scale: f32) -> Pixels {
        px(if self.tabs { 13. } else { 11. } * scale)
    }

    fn card(&self, cell: &deck::Place, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let at = cell.index as usize;
        let card = &self.cards[at];
        let on = self.on == Some(at);
        let theme = cx.theme();
        let (muted, act, primary) = (theme.muted_foreground, theme.link, theme.primary);
        let popover = theme.popover;
        let (tint, base) = if self.tabs { (0.06, 0.05) } else { (0.07, 0.) };
        let back = popover.blend(theme.foreground.opacity(base));
        let (mut back, mut shadows) = lifted(back, cell.lift, (tint, 0.13, 0.3), cx);
        if on {
            back = popover.blend(primary.opacity(0.24));
        }
        if on && self.focus.is_focused(window) && window.last_input_was_keyboard() {
            let line = BoxShadow::new(px(0.), px(0.), primary);
            shadows.push(line.spread_radius(px(2.)));
        }
        let scale = steady(cell.scale);
        let (x, y) = self.inset(cell.scale);
        let (tip, key) = (card.tip.clone(), card.key.clone());
        div()
            .id((self.id, at))
            .test_support()
            .aria_label(card.name.clone())
            .aria_selected(on)
            .size_full()
            .px(x)
            .py(y)
            .opacity(cell.alpha)
            .child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(self.round(cell.scale))
                    // 没托起来、没选着的卡片不铺底：下面就是弹层
                    .when(self.tabs || on || cell.lift > 0., |el| el.bg(back))
                    .shadow(shadows)
                    .text_color(if on { act } else { muted })
                    .child(
                        self.face(card, scale)
                            .max_w_full()
                            .opacity(cell.ink * if card.off { 0.42 } else { 1. }),
                    ),
            )
            .when(!tip.is_empty(), |el| {
                el.tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
            })
            .when(!card.off, |el| {
                el.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !std::mem::take(&mut this.dragged) {
                            cx.emit(Chosen(key.clone()));
                        }
                    }))
            })
            .into_any_element()
    }

    fn ring(&self, ring: &deck::Place, cx: &App) -> AnyElement {
        let (x, y) = self.inset(ring.scale);
        div()
            .size_full()
            .px(x)
            .py(y)
            .opacity(ring.alpha)
            .child(
                div()
                    .size_full()
                    .rounded(self.round(ring.scale))
                    .shadow(ui::inner_line(1.5, cx.theme().primary)),
            )
            .into_any_element()
    }

    /// 在这一排里按下、按着移、松开、滚。
    fn listen(this: &Entity<Self>, hitbox: Hitbox, window: &mut Window) {
        let (own, over) = (this.downgrade(), hitbox.clone());
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture
                && event.button == MouseButton::Left
                && over.is_hovered(window)
            {
                own.update(cx, |this, _| {
                    this.dragged = false;
                    this.moved = Instant::now();
                    this.deck.press(f32::from(event.position.x));
                })
                .ok();
            }
        });
        let own = this.downgrade();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase != DispatchPhase::Capture || !event.dragging() {
                return;
            }
            own.update(cx, |this, cx| {
                let past = std::mem::replace(&mut this.moved, Instant::now()).elapsed();
                if this
                    .deck
                    .drag(f32::from(event.position.x), past.as_secs_f32())
                {
                    this.dragged = true;
                    cx.notify();
                }
            })
            .ok();
        });
        let own = this.downgrade();
        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture {
                own.update(cx, |this, cx| {
                    if this.deck.release() {
                        cx.notify();
                    }
                })
                .ok();
            }
        });
        let own = this.downgrade();
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !hitbox.should_handle_scroll(window) {
                return;
            }
            let by = event.delta.pixel_delta(px(20.));
            let by = if by.x.abs() > by.y.abs() { by.x } else { by.y };
            let took = own.update(cx, |this, cx| {
                let took = this.deck.wheel(-f32::from(by));
                if took {
                    cx.notify();
                }
                took
            });
            if took.unwrap_or(false) {
                cx.stop_propagation();
            }
        });
    }
}

impl Render for Strip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let own = this.clone();
        let body = canvas(
            move |bounds, window, cx| {
                let laid = own.update(cx, |this, cx| this.lay(bounds, window, cx));
                let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                let cells: Vec<AnyElement> = (laid.into_iter())
                    .map(|(mut one, at)| {
                        let room = at.size.map(AvailableSpace::Definite);
                        one.prepaint_as_root(at.origin, room, window, cx);
                        one
                    })
                    .collect();
                (hitbox, cells)
            },
            move |_, (hitbox, cells), window, cx| {
                for mut one in cells {
                    one.paint(window, cx);
                }
                Self::listen(&this, hitbox, window);
            },
        );
        div()
            .track_focus(&self.focus)
            .tab_index(0)
            .on_key_down(cx.listener(Self::key))
            .w_full()
            .h(px(self.high()))
            .rounded(px(if self.tabs { 14. } else { 12. }))
            .overflow_hidden()
            .child(body.size_full())
    }
}
