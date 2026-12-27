//! 看大图：盖住整个窗口（同网页 `web/src/enlarge.tsx`）。滚轮、捏合、加减号缩放，拖着挪；单击图在适应窗口和
//! 原始大小之间换，单击空白处、按 Esc 关掉。几张的左右键、两边的箭头换一张。

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::ui;
use fr_core::i18n::{tr, trc};

/// 四周留的空
const EDGE: f32 = 24.;
/// 比原始大小最多放大几倍。小图能一直放到铺满
const MOST: f32 = 8.;
/// 按一次加减号、按钮放大几倍
const STEP: f32 = 1.25;
/// 滚轮滚一格放大几倍
const NOTCH: f32 = 1.2;
/// 挪了这么多就不算单击
const SLOP: f32 = 4.;

/// 图画多大、中心离窗口中心多远。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    scale: f32,
    x: f32,
    y: f32,
}

type Sides = (f32, f32);

/// 适应窗口时画多大：放不下的缩小，不放大。
fn fitted(size: Sides, room: Sides) -> f32 {
    (room.0 / size.0).min(room.1 / size.1).min(1.)
}

/// 从 `from` 缩放成 `scale`，`at`（离窗口中心多远）底下的那一点不动。回到适应窗口的是 None。
fn zoomed(from: Option<Place>, scale: f32, at: Sides, size: Sides, room: Sides) -> Option<Place> {
    let fit = fitted(size, room);
    let now = from.unwrap_or(Place {
        scale: fit,
        x: 0.,
        y: 0.,
    });
    let most = MOST.max(room.0 / size.0).max(room.1 / size.1);
    let scale = scale.min(most);
    if scale <= fit * 1.001 {
        return None;
    }
    let times = scale / now.scale;
    let place = Place {
        scale,
        x: at.0 - (at.0 - now.x) * times,
        y: at.1 - (at.1 - now.y) * times,
    };
    Some(moved(place, (0., 0.), size, room))
}

/// 挪一段；边不离开窗口的边。
fn moved(from: Place, by: Sides, size: Sides, room: Sides) -> Place {
    let keep = |value: f32, side: f32, room: f32| {
        let over = ((side * from.scale - room) / 2.).max(0.);
        value.clamp(-over, over)
    };
    Place {
        x: keep(from.x + by.0, size.0, room.0),
        y: keep(from.y + by.1, size.1, room.1),
        ..from
    }
}

type Close = Rc<dyn Fn(&mut Window, &mut App)>;
type Turn = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// 按着鼠标：从哪按下的、上次在哪、挪过没有、按在图上没有。
struct Press {
    from: Point<Pixels>,
    last: Point<Pixels>,
    slid: bool,
    image: bool,
}

/// 看着的这张放大了多少、挪到了哪。不画了就没了。
struct Look {
    /// 哪张图：换了一张从头来
    of: u64,
    place: Option<Place>,
    /// 图的原始大小；还没解开的是 None
    size: Option<Sides>,
    window: Sides,
    press: Option<Press>,
    close: Close,
    turn: Option<Turn>,
    _keys: Subscription,
}

impl Look {
    fn new(close: Close, window: &mut Window, cx: &mut Context<Look>) -> Look {
        let (look, handle) = (cx.weak_entity(), window.window_handle());
        // 焦点多半还在输入框里：先于它拿到这几个键
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() == handle
                && let Some(look) = look.upgrade()
                && Look::key(&look, &event.keystroke, window, cx)
            {
                cx.stop_propagation();
            }
        });
        Look {
            of: 0,
            place: None,
            size: None,
            window: (1., 1.),
            press: None,
            close,
            turn: None,
            _keys: keys,
        }
    }

    fn key(this: &Entity<Look>, key: &Keystroke, window: &mut Window, cx: &mut App) -> bool {
        let bare = !key.modifiers.modified();
        let sized = !key.modifiers.alt && !key.modifiers.platform;
        match key.key.as_str() {
            "escape" if bare => {
                let close = this.read(cx).close.clone();
                close(window, cx);
            }
            side @ ("left" | "right") if bare => {
                let Some(turn) = this.read(cx).turn.clone() else {
                    return false;
                };
                turn(side == "right", window, cx);
            }
            "+" | "=" if sized => this.update(cx, |look, cx| look.zoom(STEP, (0., 0.), cx)),
            "-" if sized => this.update(cx, |look, cx| look.zoom(1. / STEP, (0., 0.), cx)),
            "0" if sized => this.update(cx, |look, cx| {
                look.place = None;
                cx.notify();
            }),
            _ => return false,
        }
        true
    }

    fn room(&self) -> Sides {
        let room = |side: f32| (side - EDGE * 2.).max(1.);
        (room(self.window.0), room(self.window.1))
    }

    fn scale(&self) -> f32 {
        let fit = self.size.map_or(1., |size| fitted(size, self.room()));
        self.place.map_or(fit, |place| place.scale)
    }

    /// 窗口里的一点离窗口中心多远。
    fn from_center(&self, at: Point<Pixels>) -> Sides {
        let (x, y) = (f32::from(at.x), f32::from(at.y));
        (x - self.window.0 / 2., y - self.window.1 / 2.)
    }

    /// 缩放成现在的 `times` 倍。
    fn zoom(&mut self, times: f32, at: Sides, cx: &mut Context<Look>) {
        if let Some(size) = self.size {
            self.place = zoomed(self.place, self.scale() * times, at, size, self.room());
            cx.notify();
        }
    }

    /// 适应窗口、原始大小之间换；本来就放得下的放大一倍。
    fn swap(&mut self, at: Sides, cx: &mut Context<Look>) {
        let Some(size) = self.size else { return };
        let room = self.room();
        self.place = match (self.place, fitted(size, room) < 0.999) {
            (Some(_), _) => None,
            (None, small) => zoomed(None, if small { 1. } else { 2. }, at, size, room),
        };
        cx.notify();
    }

    fn drag(&mut self, at: Point<Pixels>, cx: &mut Context<Look>) {
        let Some(press) = &mut self.press else { return };
        let gone = at - press.from;
        press.slid |= f32::from(gone.x).hypot(f32::from(gone.y)) > SLOP;
        let step = at - std::mem::replace(&mut press.last, at);
        if press.slid
            && let (Some(place), Some(size)) = (self.place, self.size)
        {
            let by = (f32::from(step.x), f32::from(step.y));
            self.place = Some(moved(place, by, size, self.room()));
        }
        cx.notify();
    }
}

/// 解开了的图；没有的是还没解开、解不开。
fn drawn(source: &ImageSource, window: &mut Window, cx: &mut App) -> Option<Arc<RenderImage>> {
    match source {
        ImageSource::Render(image) => Some(image.clone()),
        ImageSource::Image(image) => image.clone().use_render_image(window, cx),
        ImageSource::Resource(resource) => {
            (window.use_asset::<ImgResourceLoader>(resource, cx)).and_then(|image| image.ok())
        }
        ImageSource::Custom(load) => load(window, cx).and_then(|image| image.ok()),
    }
}

/// 看一张大图；`turn` 有的是几张里的一张。
#[derive(IntoElement)]
pub struct Enlarge {
    id: &'static str,
    source: Option<ImageSource>,
    /// 图还没来、取不到时写什么
    body: Option<AnyElement>,
    pages: (usize, usize),
    turn: Option<Turn>,
    close: Close,
}

impl Enlarge {
    pub fn new(
        id: &'static str,
        source: impl Into<ImageSource>,
        close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Enlarge {
        Enlarge {
            source: Some(source.into()),
            ..Enlarge::empty(id, div().into_any_element(), close)
        }
    }

    /// 图还没来、取不到的。
    pub fn empty(
        id: &'static str,
        body: AnyElement,
        close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Enlarge {
        Enlarge {
            id,
            source: None,
            body: Some(body),
            pages: (0, 1),
            turn: None,
            close: Rc::new(close),
        }
    }

    /// 几张里的第几张；`turn`：换到后一张（true）、前一张。
    pub fn pages(
        mut self,
        at: usize,
        count: usize,
        turn: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> Enlarge {
        self.pages = (at, count);
        self.turn = Some(Rc::new(turn));
        self
    }

    /// 换前一张、后一张的箭头。
    fn arrow(&self, forward: bool) -> Option<Div> {
        let turn = self.turn.clone()?;
        let (at, count) = self.pages;
        if (forward && at + 1 >= count) || (!forward && at == 0) {
            return None;
        }
        let (id, icon) = match forward {
            true => ("zoom-next", IconName::ChevronRight),
            false => ("zoom-prev", IconName::ChevronLeft),
        };
        let button = div()
            .id(id)
            .test_support()
            .size(px(40.))
            .rounded_full()
            .bg(black().opacity(0.5))
            .hover(|s| s.bg(black().opacity(0.8)))
            .text_color(white())
            .flex()
            .items_center()
            .justify_center()
            .child(Icon::new(icon).size(px(20.)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, window, cx| turn(forward, window, cx));
        let side = div()
            .absolute()
            .top_0()
            .bottom_0()
            .flex()
            .items_center()
            .child(button);
        Some(match forward {
            true => side.right(px(16.)),
            false => side.left(px(16.)),
        })
    }
}

/// 右上角：缩小、现在多大、放大、关掉。
fn bar(look: &Entity<Look>, close: Close, cx: &App) -> Div {
    let state = look.read(cx);
    let button = |id: &'static str, tip: &'static str| {
        div()
            .id(id)
            .test_support()
            .h(px(28.))
            .min_w(px(30.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .hover(|s| s.bg(white().opacity(0.16)))
            .tooltip(move |window, cx| ui::tip(tip, window, cx))
    };
    let icon = |icon: IconName| Icon::new(icon).size(px(16.));
    let on = |act: fn(&mut Look, &mut Context<Look>)| {
        let look = look.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| look.update(cx, act)
    };
    let sized = state.size.is_some();
    let swap = match state.place {
        Some(_) => tr("适应窗口"),
        None => tr("原始大小"),
    };
    let scale = format!("{}%", (state.scale() * 100.).round());
    div()
        .absolute()
        .top(px(14.))
        .right(px(16.))
        .h(px(36.))
        .px(px(4.))
        .flex()
        .items_center()
        .rounded_full()
        .bg(rgb(0x262523))
        .border_1()
        .border_color(white().opacity(0.14))
        .text_color(white())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .when(sized, |el| {
            el.child(
                button("zoom-out", tr("缩小"))
                    .child(icon(IconName::Minus))
                    .on_click(on(|look, cx| look.zoom(1. / STEP, (0., 0.), cx))),
            )
            .child(
                button("zoom-scale", swap)
                    .w(px(50.))
                    .text_size(px(12.5))
                    .aria_label(scale.clone())
                    .child(scale)
                    .on_click(on(|look, cx| look.swap((0., 0.), cx))),
            )
            .child(
                button("zoom-in", trc("图片", "放大"))
                    .child(icon(IconName::Plus))
                    .on_click(on(|look, cx| look.zoom(STEP, (0., 0.), cx))),
            )
        })
        .child(
            button("zoom-close", tr("关闭"))
                .child(icon(IconName::Close))
                .on_click(move |_, window, cx| close(window, cx)),
        )
}

impl RenderOnce for Enlarge {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let full = window.viewport_size();
        let image = (self.source.as_ref()).and_then(|source| drawn(source, window, cx));
        // 矢量图按两倍解的
        let double = matches!(&self.source, Some(ImageSource::Image(image)) if image.format == ImageFormat::Svg);
        let size = image.as_ref().map(|image| {
            let size = image.size(0);
            let side = |side: DevicePixels| i32::from(side) as f32 / if double { 2. } else { 1. };
            (side(size.width).max(1.), side(size.height).max(1.))
        });
        let mut of = DefaultHasher::new();
        self.pages.0.hash(&mut of);
        image.as_ref().map(|image| image.id).hash(&mut of);
        let of = of.finish();

        let close = self.close.clone();
        let look = {
            let close = close.clone();
            window.use_keyed_state(self.id, cx, |window, cx| Look::new(close, window, cx))
        };
        look.update(cx, |look, _| {
            if look.of != of {
                (look.of, look.place, look.press) = (of, None, None);
            }
            look.size = size;
            look.window = (f32::from(full.width), f32::from(full.height));
            (look.close, look.turn) = (close.clone(), self.turn.clone());
        });
        let state = look.read(cx);
        let (scale, place, held) = (state.scale(), state.place, state.press.is_some());

        let bounds = size.map(|(w, h)| {
            let (w, h) = (w * scale, h * scale);
            let (x, y) = place.map_or((0., 0.), |place| (place.x, place.y));
            Bounds::new(
                point(
                    px((state.window.0 - w) / 2. + x),
                    px((state.window.1 - h) / 2. + y),
                ),
                gpui_kit::size(px(w), px(h)),
            )
        });
        let cursor = match (place.is_some(), held) {
            (false, _) => CursorStyle::PointingHand,
            (true, false) => CursorStyle::OpenHand,
            (true, true) => CursorStyle::ClosedHand,
        };
        let picture = image.zip(bounds).map(|(image, at)| {
            div()
                .id("zoom-image")
                .test_support()
                .absolute()
                .left(at.origin.x)
                .top(at.origin.y)
                .w(at.size.width)
                .h(at.size.height)
                .cursor(cursor)
                .child(img(image).size_full().object_fit(ObjectFit::Fill))
        });
        let body = self.body.take().filter(|_| self.source.is_none());

        let on_image = move |at: Point<Pixels>| bounds.is_some_and(|bounds| bounds.contains(&at));
        let (down, drag, up, wheel, pinch) = (
            look.clone(),
            look.clone(),
            look.clone(),
            look.clone(),
            look.clone(),
        );
        let (at, count) = self.pages;
        let cover = div()
            .id(self.id)
            .relative()
            .w(full.width)
            .h(full.height)
            .occlude()
            .overflow_hidden()
            .bg(black().opacity(0.72))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                cx.stop_propagation();
                down.update(cx, |look, cx| {
                    look.press = Some(Press {
                        from: event.position,
                        last: event.position,
                        slid: false,
                        image: on_image(event.position),
                    });
                    cx.notify();
                })
            })
            .on_mouse_move(move |event, _, cx| {
                drag.update(cx, |look, cx| match event.pressed_button {
                    Some(MouseButton::Left) => look.drag(event.position, cx),
                    // 在窗口外面松开的
                    _ if look.press.take().is_some() => cx.notify(),
                    _ => {}
                })
            })
            .on_mouse_up(MouseButton::Left, move |event, window, cx| {
                let press = up.update(cx, |look, cx| {
                    cx.notify();
                    look.press.take()
                });
                // 双击缩略图打开的，第二下落在这里，不算
                let Some(press) = press.filter(|press| !press.slid && event.click_count < 2) else {
                    return;
                };
                match press.image {
                    true => up.update(cx, |look, cx| {
                        look.swap(look.from_center(event.position), cx);
                    }),
                    false => close(window, cx),
                }
            })
            .on_scroll(move |event, _, cx| {
                cx.stop_propagation();
                let notches = match event.delta {
                    ScrollDelta::Lines(lines) => lines.y / 3.,
                    ScrollDelta::Pixels(gone) => f32::from(gone.y) / 100.,
                };
                let times = NOTCH.powf(notches).clamp(0.6, 1.7);
                wheel.update(cx, |look, cx| {
                    look.zoom(times, look.from_center(event.position), cx);
                })
            })
            .on_pinch(move |event, _, cx| {
                pinch.update(cx, |look, cx| {
                    let at = look.from_center(event.position);
                    look.zoom((1. + event.delta).clamp(0.6, 1.7), at, cx);
                })
            })
            .children(picture)
            .children(body)
            .children(self.arrow(false))
            .children(self.arrow(true))
            .child(bar(&look, self.close.clone(), cx))
            .when(count > 1, |el| {
                let page = div()
                    .px(px(10.))
                    .py(px(3.))
                    .rounded_full()
                    .bg(black().opacity(0.5))
                    .text_size(px(12.5))
                    .text_color(white())
                    .child(format!("{} / {count}", at + 1));
                el.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(px(16.))
                        .flex()
                        .justify_center()
                        .child(page),
                )
            });
        // 盖住整个窗口，不只是它所在的那一块
        deferred(anchored().position(Point::default()).child(cover)).with_priority(2)
    }
}

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use super::{Place, fitted, moved, zoomed};

    #[test]
    fn 缩放_指着的那一点不动_边不离开窗口() {
        let (size, room) = ((2000., 1000.), (1000., 800.));
        assert_eq!(fitted(size, room), 0.5);
        assert_eq!(fitted((100., 50.), room), 1., "小图不放大");

        // 指着中心左边 200 的一点放到原始大小：那一点还在原来的地方
        let at = (-200., 0.);
        let place = zoomed(None, 1., at, size, room).unwrap();
        assert_eq!(place.scale, 1.);
        let under = |place: Place, at: f32| (at - place.x) / place.scale;
        assert_eq!(under(place, -200.), -200. / 0.5);
        // 高度放得下的方向不挪
        assert_eq!(place.y, 0.);

        // 拖到头：边贴着窗口的边
        let far = moved(place, (5000., 5000.), size, room);
        assert_eq!((far.x, far.y), (500., 100.));

        // 缩回适应窗口就不记着了；最多放大几倍，小图能放到铺满
        assert_eq!(zoomed(Some(place), 0.3, at, size, room), None);
        assert_eq!(zoomed(None, 99., at, size, room).unwrap().scale, 8.);
        let tiny = zoomed(None, 999., (0., 0.), (16., 16.), room).unwrap();
        assert_eq!(tiny.scale, 62.5);
    }
}
