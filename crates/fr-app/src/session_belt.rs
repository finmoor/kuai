//! 新建会话页最上面的转台：K 用两根筷子夹着选中的仓库，别的排在两边。点、拖、滚轮、← → 换。
//!
//! 画在哪、多大、多淡，弹簧怎么走都由 [`fr_front::belt`] 算（网页、手机照同一份），这里照它逐帧画。
//! 一圈的先后在同一批里不变：同一批只跟着改名称、颜色、选着的；换了一批（换工作区、仓库名单变了）从中间展开。
//! 筷子是能转的图标：GPUI 绕图标框的中心转，框做成两倍高、只画下半截，轴就在筷子上端。

use std::collections::HashMap;
use std::time::Instant;

use fr_front::belt::{Belt, Tile};
use fr_ui::ui;
use fr_ui::ui::Faces as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 整块多高；矮窗口收起 K 和筷子以后的
pub(super) const HIGH: f32 = 254.;
pub(super) const HIGH_COMPACT: f32 = 146.;
/// 方块最大的边长、底边离顶上多远
const TILE: f32 = 112.;
const TOP: f32 = 120.;
const TOP_COMPACT: f32 = 10.;
/// K 的边长、筷子的轴离顶上多远
const LOGO: f32 = 66.;
const PIVOT: f32 = 52.;
/// 筷子的颜色（同标志），左边那根在前面、长一点
const STICK: u32 = 0x6249c6;
const STICKS: [f32; 2] = [78., 74.];

pub(super) enum BeltEvent {
    /// 选了一个（临时会话是空的）；`keyed`：在转台上按键换的，焦点留在这里
    Pick { key: String, keyed: bool },
}

pub(super) struct BeltView {
    belt: Belt,
    tiles: Vec<Tile>,
    /// 各个悬停写的
    tips: HashMap<String, SharedString>,
    batch: String,
    compact: bool,
    /// 上一帧什么时候，停稳了是 None
    last: Option<Instant>,
    /// 刚拖过：松手不算点
    dragged: bool,
    moved: Instant,
    /// 上次滚轮什么时候
    wheeled: Instant,
    focus: FocusHandle,
}

impl EventEmitter<BeltEvent> for BeltView {}

/// `#rrggbb`。
pub(super) fn color(text: &str) -> Hsla {
    let value = u32::from_str_radix(text.trim_start_matches('#'), 16).unwrap_or_default();
    rgb(value).into()
}

/// 方块：两色渐变、圆角，字号跟着边长；临时会话用底色画对话的图标。`near`：离正中间多近，影子、淡光照它。
/// `low`：上面没有地方（矮窗口），淡光收在方块下面，不然在顶上切出一条边。
fn face(tile: &Tile, size: f32, near: f32, low: bool, cx: &App) -> Div {
    let base = div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(size * 0.26));
    let shade = BoxShadow::new(px(0.), px(6.), black().opacity(near * 0.24)).blur_radius(px(16.));
    if tile.top.is_empty() {
        let glyph = Icon::new(IconName::MessageCircle).size(px(size * 0.39));
        return base.field_face(cx).text_color(cx.theme().link).child(glyph);
    }
    let (top, bottom) = (color(&tile.top), color(&tile.bottom));
    let blur = if low { 26. } else { 52. };
    let glow = BoxShadow::new(px(0.), px(20.), bottom.opacity(near * 0.78))
        .blur_radius(px(blur))
        .spread_radius(px(-8.));
    base.bg(linear_gradient(
        160.,
        linear_color_stop(top, 0.),
        linear_color_stop(bottom, 1.),
    ))
    .border_1()
    .border_color(white().opacity(0.15))
    .shadow(vec![shade, glow])
    .text_color(white())
    .text_size(px(size * 0.34))
    .line_height(px(size * 0.4))
    .font_weight(FontWeight::SEMIBOLD)
    .child(SharedString::from(tile.mono.clone()))
}

/// 一根筷子：上粗下尖，画在两倍高的框的下半截。
fn stick_svg(long: f32) -> String {
    let (end, shoulder) = (long * 2., long * 2. - 3.);
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 12 {end}\"><path fill=\"#000\" \
         d=\"M1 {long}H11L8.6 {shoulder}Q8.4 {end} 6 {end}Q3.6 {end} 3.4 {shoulder}Z\"/></svg>"
    )
}

impl BeltView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            belt: Belt::new(false),
            tiles: Vec::new(),
            tips: HashMap::new(),
            batch: String::new(),
            compact: false,
            last: None,
            dragged: false,
            moved: Instant::now(),
            wheeled: Instant::now(),
            focus: cx.focus_handle().tab_stop(true),
        }
    }

    /// 有几个能换。
    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    /// 画之前交进来：`batch` 是哪一批，`on` 是选着的。
    pub fn give(
        &mut self,
        batch: String,
        tiles: Vec<Tile>,
        tips: HashMap<String, SharedString>,
        on: &str,
        compact: bool,
        cx: &mut Context<Self>,
    ) {
        let changed = self.compact != compact;
        (self.compact, self.tips) = (compact, tips);
        let same = batch == self.batch
            && tiles.len() == self.tiles.len()
            && (tiles.iter()).all(|new| self.tiles.iter().any(|own| own.path == new.path));
        let at = |list: &[Tile]| list.iter().position(|tile| tile.path == on);
        if !same {
            let first = at(&tiles).unwrap_or(0);
            self.belt.fill(tiles.len() as u32, first as u32);
            (self.batch, self.tiles) = (batch, tiles);
            self.last = None;
            cx.notify();
            return;
        }
        for own in &mut self.tiles {
            if let Some(new) = tiles.iter().find(|new| new.path == own.path) {
                own.clone_from(new);
            }
        }
        if let Some(at) = at(&self.tiles).map(|at| at as u32)
            && at != self.belt.at()
        {
            self.belt.select(at);
            cx.notify();
        } else if changed {
            cx.notify();
        }
    }

    fn picked(&mut self, at: u32, keyed: bool, cx: &mut Context<Self>) {
        if let Some(tile) = self.tiles.get(at as usize) {
            let key = tile.path.clone();
            cx.emit(BeltEvent::Pick { key, keyed });
        }
        cx.notify();
    }

    /// 往右（`by` 正的）、往左换。
    pub fn turn(&mut self, by: i32, keyed: bool, cx: &mut Context<Self>) {
        let was = self.belt.at();
        let now = self.belt.turn(by);
        if now != was {
            self.picked(now, keyed, cx);
        }
    }

    /// 走一帧，摆好看得见的各样。画的先后：后面那根筷子、方块和名称（越近中间越靠上）、前面那根、K。
    fn lay(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<(AnyElement, Bounds<Pixels>)> {
        self.belt.resize(f32::from(bounds.size.width));
        let belt = &mut self.belt;
        let moving = fr_ui::strip::tick(&mut self.last, cx.reduce_motion(), |past| match past {
            Some(past) => belt.step(past),
            None => {
                belt.settle();
                false
            }
        });
        if moving {
            window.request_animation_frame();
        }
        let center = bounds.origin.x + bounds.size.width / 2.;
        let top = if self.compact { TOP_COMPACT } else { TOP };
        let place = |x: f32, y: f32, wide: f32, high: f32| {
            Bounds::new(
                point(center + px(x), bounds.origin.y + px(y)),
                size(px(wide), px(high)),
            )
        };
        let mut spots = self.belt.spots();
        spots.retain(|spot| spot.alpha > 0.);
        spots.sort_by_key(|spot| spot.z);
        let sticks = self.belt.sticks();
        let stick = |index: usize| {
            let (one, long) = (sticks[index], STICKS[index]);
            let turn = one.turn.to_radians();
            let (sin, cos) = turn.sin_cos();
            // 沿着斜过去的筷子缩上去、伸下来
            let shift = point(px(-one.y * sin), px(one.y * cos));
            let turned = Transformation::rotate(radians(turn)).with_translation(shift);
            let art = svg()
                .data(stick_svg(long).as_bytes())
                .size_full()
                .text_color(rgb(STICK))
                .with_transformation(turned);
            let at = place(one.x - 6., PIVOT - long, 12., long * 2.);
            (art.into_any_element(), at)
        };
        let mut all = Vec::new();
        if !self.compact {
            all.push(stick(1));
        }
        let selected = self.belt.at();
        let ring = self.focus.is_focused(window) && window.last_input_was_keyboard();
        let muted = cx.theme().muted_foreground;
        for spot in spots {
            let Some(tile) = self.tiles.get(spot.index as usize) else {
                continue;
            };
            let (index, on) = (spot.index, spot.index == selected);
            let name: SharedString = tile.name.clone().into();
            let tip = (self.tips.get(&tile.path).cloned()).unwrap_or_else(|| name.clone());
            let pick =
                move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                    if std::mem::take(&mut this.dragged) {
                        return;
                    }
                    this.belt.select(index);
                    this.picked(index, false, cx);
                };
            let body = face(tile, spot.size, spot.near, self.compact, cx)
                .relative()
                .when(!on, |el| el.group_hover("belt-tile", |s| s.top(px(-7.))))
                .when(on && ring, |el| {
                    el.child(
                        div()
                            .absolute()
                            .top(px(-5.))
                            .bottom(px(-5.))
                            .left(px(-5.))
                            .right(px(-5.))
                            .rounded(px(spot.size * 0.26 + 4.))
                            .border(px(2.5))
                            .border_color(cx.theme().primary),
                    )
                });
            let square = div()
                .id(("belt-tile", index as usize))
                .test_support()
                .aria_label(name.clone())
                .aria_selected(on)
                .group("belt-tile")
                .size_full()
                .cursor_pointer()
                .opacity(spot.alpha)
                .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                .on_click(cx.listener(pick))
                .child(body);
            let at = place(
                spot.x - spot.size / 2.,
                top + TILE - spot.up - spot.size,
                spot.size,
                spot.size,
            );
            all.push((square.into_any_element(), at));
            // 中间那个的名称写在下面的大字里，越靠中间越淡
            let ink = spot.alpha * (1. - spot.near * 2.5).max(0.);
            if ink > 0.02 {
                let label = div()
                    .id(("belt-name", index as usize))
                    .size_full()
                    .cursor_pointer()
                    .opacity(ink)
                    .text_center()
                    .truncate()
                    .text_size(ui::text_px(12.))
                    .line_height(px(16.))
                    .text_color(muted)
                    .on_click(cx.listener(pick))
                    .child(name);
                let at = place(spot.x - spot.label / 2., top + TILE + 8., spot.label, 18.);
                all.push((label.into_any_element(), at));
            }
        }
        if !self.compact {
            all.push(stick(0));
            let dark = Hsla::from(rgb(0x180c46)).opacity(0.34);
            let shadow = BoxShadow::new(px(0.), px(6.), dark).blur_radius(px(14.));
            let logo = div()
                .size_full()
                .rounded(px(15.))
                .shadow(vec![shadow])
                .child(img(crate::workspace::kuai_logo()).size_full());
            all.push((logo.into_any_element(), place(-LOGO / 2., 0., LOGO, LOGO)));
        }
        all
    }

    /// 在转台上按下、按着移、松开、滚。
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
                    this.belt.press(f32::from(event.position.x));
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
                if (this.belt).drag(f32::from(event.position.x), past.as_secs_f32()) {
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
                    if let Some(at) = this.belt.release() {
                        this.picked(at, false, cx);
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
            own.update(cx, |this, cx| {
                // 关了动画的不走帧：「离上一次多久」要在这里补上
                let still = cx.reduce_motion();
                let past = std::mem::replace(&mut this.wheeled, Instant::now()).elapsed();
                if still {
                    this.belt.step(past.as_secs_f32());
                }
                let at = this.belt.wheel(-f32::from(by));
                if still {
                    this.belt.settle();
                }
                if let Some(at) = at {
                    this.picked(at, false, cx);
                }
            })
            .ok();
            cx.stop_propagation();
        });
    }
}

impl Render for BeltView {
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
            .id("new-belt")
            .test_support()
            .track_focus(&self.focus)
            .flex_none()
            .w_full()
            .h(px(if self.compact { HIGH_COMPACT } else { HIGH }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let by = match event.keystroke.key.as_str() {
                    "left" => -1,
                    "right" => 1,
                    _ => return,
                };
                cx.stop_propagation();
                this.turn(by, true, cx);
            }))
            .child(body.size_full())
    }
}
