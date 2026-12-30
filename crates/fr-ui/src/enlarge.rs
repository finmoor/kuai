//! 看大图：盖住整个窗口（同网页 `web/src/enlarge.tsx`）。滚轮、捏合、加减号缩放，拖着挪，左右转；双击图在适应
//! 窗口和原始大小之间换，单击、按 Esc 关掉。几张的左右键、两边的箭头换一张。
//!
//! 文件页里的图片也用它（[`Enlarge::inline`]）：放在页面里，占满所在的框，工具条浮在下面，没有关闭，单击图就换大小。
//!
//! 转方向：GPUI 画图时不能转，转的是像素（[`rotated`]，在后台），转好以前照旧画着原来的。照片的 EXIF 方向 GPUI
//! 解图时已经转正，这里转的是转正以后的。

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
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
/// 单击图以后等这么久没有第二下，才关掉
const TWICE: Duration = Duration::from_millis(300);
/// 放在页面里的：图往上让这么多，别压着下面的工具条
const LIFT: f32 = 22.;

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
type Rotate = Rc<dyn Fn(u8, &mut Window, &mut App)>;

/// 按着鼠标：从哪按下的、上次在哪、挪过没有、按在图上没有。
struct Press {
    from: Point<Pixels>,
    last: Point<Pixels>,
    slid: bool,
    image: bool,
    /// 刚单击过图，这是第二下
    again: bool,
}

/// 转好了的图：哪张转的、顺时针转了几个 90°。
struct Turned {
    of: ImageId,
    turns: u8,
    image: Arc<RenderImage>,
}

/// 看着的这张放大了多少、挪到了哪。不画了就没了。
struct Look {
    /// 几张里的第几张：换了一张从头来
    page: usize,
    place: Option<Place>,
    /// 正画着的图和它的大小；还没解开的是 None
    image: Option<Arc<RenderImage>>,
    size: Option<Sides>,
    /// 占着窗口里的哪一块
    area: Bounds<Pixels>,
    lift: f32,
    /// 顺时针转了几个 90°：用它的那一页不管的自己记着
    turns: u8,
    turned: Option<Turned>,
    turning: Option<(ImageId, u8, Task<()>)>,
    press: Option<Press>,
    /// 单击了图，在等有没有第二下
    closing: Option<Task<()>>,
    close: Option<Close>,
    turn: Option<Turn>,
    _keys: Option<Subscription>,
}

impl Look {
    fn new(inline: bool, window: &mut Window, cx: &mut Context<Look>) -> Look {
        let (look, handle) = (cx.weak_entity(), window.window_handle());
        // 盖住整个窗口的，焦点多半还在输入框里：先于它拿到这几个键
        let keys = (!inline).then(|| {
            cx.intercept_keystrokes(move |event, window, cx| {
                if window.window_handle() == handle
                    && let Some(look) = look.upgrade()
                    && Look::key(&look, &event.keystroke, window, cx)
                {
                    cx.stop_propagation();
                }
            })
        });
        // 转好的图是自己造的，没人看了就从显存里去掉
        cx.on_release(|look, cx| {
            if let Some(turned) = look.turned.take() {
                cx.defer(move |cx| cx.drop_image(turned.image, None));
            }
        })
        .detach();
        Look {
            page: 0,
            place: None,
            image: None,
            size: None,
            area: Bounds::default(),
            lift: if inline { LIFT } else { 0. },
            turns: 0,
            turned: None,
            turning: None,
            press: None,
            closing: None,
            close: None,
            turn: None,
            _keys: keys,
        }
    }

    fn key(this: &Entity<Look>, key: &Keystroke, window: &mut Window, cx: &mut App) -> bool {
        let bare = !key.modifiers.modified();
        let sized = !key.modifiers.alt && !key.modifiers.platform;
        match key.key.as_str() {
            "escape" if bare => {
                let Some(close) = this.read(cx).close.clone() else {
                    return false;
                };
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
        let room = |side: Pixels, less: f32| (f32::from(side) - EDGE * 2. - less).max(1.);
        let size = self.area.size;
        (room(size.width, 0.), room(size.height, self.lift * 2.))
    }

    fn scale(&self) -> f32 {
        let fit = self.size.map_or(1., |size| fitted(size, self.room()));
        self.place.map_or(fit, |place| place.scale)
    }

    /// 图不挪时的中心。
    fn center(&self) -> Point<Pixels> {
        self.area.center() - point(px(0.), px(self.lift))
    }

    /// 窗口里的一点离它多远。
    fn from_center(&self, at: Point<Pixels>) -> Sides {
        let gone = at - self.center();
        (f32::from(gone.x), f32::from(gone.y))
    }

    /// 要画的图：`source` 转了 `turns` 下的。还没转好的留着正画着的，在后台转。
    fn turned(
        &mut self,
        source: Arc<RenderImage>,
        turns: u8,
        window: &mut Window,
        cx: &mut Context<Look>,
    ) -> Option<Arc<RenderImage>> {
        let want = (source.id, turns);
        if turns == 0 {
            self.turning = None;
            return Some(source);
        }
        if let Some(turned) = &self.turned
            && (turned.of, turned.turns) == want
        {
            return Some(turned.image.clone());
        }
        if self.turning.as_ref().map(|(of, turns, _)| (*of, *turns)) != Some(want) {
            let work = cx.background_spawn(async move { rotated(&source, turns) });
            let task = cx.spawn_in(window, async move |this, cx| {
                let image = work.await.map(Arc::new);
                let _ = this.update_in(cx, |this, window, cx| {
                    let Some(image) = image else { return };
                    let (of, turns) = want;
                    let new = Turned { of, turns, image };
                    if let Some(old) = this.turned.replace(new) {
                        // 现在这一帧还画着它
                        window.on_next_frame(move |window, _| {
                            window.on_next_frame(move |window, cx| {
                                cx.drop_image(old.image, Some(window));
                            });
                        });
                    }
                    cx.notify();
                });
            });
            self.turning = Some((want.0, want.1, task));
        }
        self.image.clone()
    }

    /// 单击了图：没有第二下就关掉。
    fn close_soon(&mut self, close: Close, window: &mut Window, cx: &mut Context<Look>) {
        self.closing = Some(cx.spawn_in(window, async move |_, cx| {
            cx.background_executor().timer(TWICE).await;
            let _ = cx.update(|window, cx| close(window, cx));
        }));
    }

    /// 缩放成现在的 `times` 倍。
    fn zoom(&mut self, times: f32, at: Sides, cx: &mut Context<Look>) {
        self.closing = None;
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

/// 顺时针转 `turns` 个 90°，动图每一帧都转。
fn rotated(image: &RenderImage, turns: u8) -> Option<RenderImage> {
    let side = |side: DevicePixels| u32::try_from(i32::from(side)).ok();
    let frames = (0..image.frame_count()).map(|at| {
        let size = image.size(at);
        let bytes = image.as_bytes(at)?.to_vec();
        let frame = image::RgbaImage::from_raw(side(size.width)?, side(size.height)?, bytes)?;
        let frame = match turns % 4 {
            1 => image::imageops::rotate90(&frame),
            2 => image::imageops::rotate180(&frame),
            3 => image::imageops::rotate270(&frame),
            _ => frame,
        };
        Some(image::Frame::from_parts(frame, 0, 0, image.delay(at)))
    });
    Some(RenderImage::new(frames.collect::<Option<Vec<_>>>()?))
}

/// 看一张大图；`turn` 有的是几张里的一张。
#[derive(IntoElement)]
pub struct Enlarge {
    id: ElementId,
    source: Option<ImageSource>,
    /// 图还没来、取不到时写什么
    body: Option<AnyElement>,
    pages: (usize, usize),
    turn: Option<Turn>,
    close: Option<Close>,
    /// 放在页面里的：它的焦点
    inline: Option<FocusHandle>,
    turns: Option<(u8, Rotate)>,
    /// 不让转（正在存）
    still: bool,
    tools: Option<AnyElement>,
}

impl Enlarge {
    pub fn new(
        id: impl Into<ElementId>,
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
        id: impl Into<ElementId>,
        body: AnyElement,
        close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Enlarge {
        Enlarge {
            id: id.into(),
            source: None,
            body: Some(body),
            pages: (0, 1),
            turn: None,
            close: Some(Rc::new(close)),
            inline: None,
            turns: None,
            still: false,
            tools: None,
        }
    }

    /// 放在页面里，占满所在的框：没有关闭，焦点在它上面才认键。
    pub fn inline(
        id: impl Into<ElementId>,
        source: impl Into<ImageSource>,
        focus: &FocusHandle,
    ) -> Enlarge {
        Enlarge {
            close: None,
            inline: Some(focus.clone()),
            ..Enlarge::new(id, source, |_, _| {})
        }
    }

    /// 转了几个 90° 由用它的那一页记着；`rotate`：转成了几个。
    pub fn turns(
        mut self,
        turns: u8,
        rotate: impl Fn(u8, &mut Window, &mut App) + 'static,
    ) -> Enlarge {
        self.turns = Some((turns % 4, Rc::new(rotate)));
        self
    }

    /// 先不让转。
    pub fn still(mut self, still: bool) -> Enlarge {
        self.still = still;
        self
    }

    /// 工具条后面再放的。
    pub fn tools(mut self, tools: Option<AnyElement>) -> Enlarge {
        self.tools = tools;
        self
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

/// 工具条：左右转，缩小、现在多大、放大。盖住整个窗口的在右上角，后面是关闭；放在页面里的浮在下面，后面是
/// 适应窗口和那一页自己的（保存）。
struct Bar {
    look: Entity<Look>,
    inline: bool,
    still: bool,
    rotate: Rotate,
    turns: u8,
    close: Option<Close>,
    tools: Option<AnyElement>,
}

impl Bar {
    fn render(self, cx: &App) -> Div {
        let (state, theme, inline) = (self.look.read(cx), cx.theme(), self.inline);
        let (hover, line) = match inline {
            true => (theme.list_hover, theme.border),
            false => (white().opacity(0.16), white().opacity(0.18)),
        };
        let button = |id: &'static str, tip: &'static str| {
            div()
                .id(id)
                .test_support()
                .flex_none()
                .h(px(if inline { 30. } else { 28. }))
                .min_w(px(30.))
                .map(|el| match inline {
                    true => el.rounded(px(8.)),
                    false => el.rounded_full(),
                })
                .flex()
                .items_center()
                .justify_center()
                .hover(|s| s.bg(hover))
                .tooltip(move |window, cx| ui::tip(tip, window, cx))
        };
        let icon = |icon: IconName| Icon::new(icon).size(px(16.));
        let gap = || {
            div()
                .flex_none()
                .w(px(1.))
                .h(px(if inline { 18. } else { 16. }))
                .mx(px(5.))
                .bg(line)
        };
        let on = |act: fn(&mut Look, &mut Context<Look>)| {
            let look = self.look.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| look.update(cx, act)
        };
        let sized = state.size.is_some();
        let swap = match state.place {
            Some(_) => tr("适应窗口"),
            None => tr("原始大小"),
        };
        let scale = format!("{}%", (state.scale() * 100.).round());
        let turn = |id: &'static str, tip: &'static str, glyph: IconName, by: u8| {
            let (rotate, look) = (self.rotate.clone(), self.look.clone());
            let next = (self.turns + by) % 4;
            button(id, tip)
                .child(icon(glyph))
                .when(self.still, |el| el.opacity(0.4))
                .when(!self.still, |el| {
                    el.on_click(move |_, window, cx| {
                        // 转了的回到适应窗口
                        look.update(cx, |look, cx| {
                            look.place = None;
                            cx.notify();
                        });
                        rotate(next, window, cx)
                    })
                })
        };
        let (close, tools) = (self.close.clone(), self.tools);
        let bar = div()
            .flex()
            .items_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(sized, |el| {
                el.child(turn("zoom-left", tr("向左旋转"), IconName::RotateCcw, 3))
                    .child(turn("zoom-right", tr("向右旋转"), IconName::RotateCw, 1))
                    .child(gap())
                    .child(
                        button("zoom-out", tr("缩小"))
                            .child(icon(IconName::Minus))
                            .on_click(on(|look, cx| look.zoom(1. / STEP, (0., 0.), cx))),
                    )
                    .child(
                        button("zoom-scale", swap)
                            .w(px(50.))
                            .text_size(ui::text_px(12.5))
                            .aria_label(scale.clone())
                            .child(scale)
                            .on_click(on(|look, cx| look.swap((0., 0.), cx))),
                    )
                    .child(
                        button("zoom-in", trc("图片", "放大"))
                            .child(icon(IconName::Plus))
                            .on_click(on(|look, cx| look.zoom(STEP, (0., 0.), cx))),
                    )
                    .when(inline, |el| {
                        el.child(gap()).child(
                            button("zoom-fit", tr("适应窗口"))
                                .child(icon(IconName::Scan))
                                .on_click(on(|look, cx| {
                                    look.place = None;
                                    cx.notify();
                                })),
                        )
                    })
            })
            .when_some(tools, |el, tools| el.child(gap()).child(tools))
            .when_some(close, |el, close| {
                el.child(
                    button("zoom-close", tr("关闭"))
                        .child(icon(IconName::Close))
                        .on_click(move |_, window, cx| close(window, cx)),
                )
            });
        match inline {
            true => div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(18.))
                .flex()
                .justify_center()
                .child(
                    bar.h(px(40.))
                        .px(px(6.))
                        .gap(px(2.))
                        .rounded(px(12.))
                        .bg(theme.popover)
                        .text_color(theme.popover_foreground)
                        .border_1()
                        .border_color(ui::tones(cx).line_strong)
                        .shadow_lg(),
                ),
            false => bar
                .absolute()
                .top(px(14.))
                .right(px(16.))
                .h(px(36.))
                .px(px(4.))
                .rounded_full()
                .bg(rgb(0x262523))
                .border_1()
                .border_color(white().opacity(0.14))
                .text_color(white()),
        }
    }
}

impl RenderOnce for Enlarge {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let full = window.viewport_size();
        let inline = self.inline.clone();
        let source = (self.source.as_ref()).and_then(|source| drawn(source, window, cx));
        // 矢量图按两倍解的
        let double = matches!(&self.source, Some(ImageSource::Image(image)) if image.format == ImageFormat::Svg);
        let look = window.use_keyed_state(self.id.clone(), cx, |window, cx| {
            Look::new(inline.is_some(), window, cx)
        });
        let (page, turns) = (self.pages.0, self.turns.as_ref().map(|(turns, _)| *turns));
        look.update(cx, |look, cx| {
            if look.page != page {
                (look.page, look.place, look.press) = (page, None, None);
                look.closing = None;
                (look.image, look.size, look.turns) = (None, None, 0);
            }
            if inline.is_none() {
                look.area = Bounds::new(Point::default(), full);
            }
            let image = match source {
                Some(source) => look.turned(source, turns.unwrap_or(look.turns), window, cx),
                // 换了内容、还没解开的：先画着原来的，不闪
                None => look.image.clone().filter(|_| inline.is_some()),
            };
            let size = image.as_ref().map(|image| {
                let size = image.size(0);
                let side =
                    |side: DevicePixels| i32::from(side) as f32 / if double { 2. } else { 1. };
                (side(size.width).max(1.), side(size.height).max(1.))
            });
            if look.size != size {
                look.place = None;
            }
            (look.image, look.size) = (image, size);
            (look.close, look.turn) = (self.close.clone(), self.turn.clone());
        });
        let state = look.read(cx);
        let (scale, place, held) = (state.scale(), state.place, state.press.is_some());
        let image = state.image.clone();
        let (area, center) = (state.area, state.center());
        let turns = turns.unwrap_or(state.turns);
        // 放在页面里的，画过一次才知道多大
        let size = state.size.filter(|_| area.size.width > px(0.));

        let bounds = size.map(|(w, h)| {
            let (w, h) = (w * scale, h * scale);
            let (x, y) = place.map_or((0., 0.), |place| (place.x, place.y));
            Bounds::new(
                center + point(px(x - w / 2.), px(y - h / 2.)),
                gpui_kit::size(px(w), px(h)),
            )
        });
        let cursor = match (place.is_some(), held) {
            (false, _) => CursorStyle::PointingHand,
            (true, false) => CursorStyle::OpenHand,
            (true, true) => CursorStyle::ClosedHand,
        };
        let picture = image.zip(bounds).map(|(image, at)| {
            let from = at.origin - area.origin;
            div()
                .id("zoom-image")
                .test_support()
                .absolute()
                .left(from.x)
                .top(from.y)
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
        let own = look.clone();
        let bar = Bar {
            look: look.clone(),
            inline: inline.is_some(),
            still: self.still,
            rotate: match &self.turns {
                Some((_, rotate)) => rotate.clone(),
                None => Rc::new(move |turns, _, cx| {
                    own.update(cx, |look, cx| {
                        look.turns = turns;
                        cx.notify();
                    })
                }),
            },
            turns,
            close: self.close.clone(),
            tools: self.tools.take(),
        };
        let (close, focus) = (self.close.clone(), inline.clone());
        let stage = div()
            .id(self.id.clone())
            .relative()
            .occlude()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                cx.stop_propagation();
                if let Some(focus) = &focus {
                    focus.focus(window, cx);
                }
                down.update(cx, |look, cx| {
                    look.press = Some(Press {
                        from: event.position,
                        last: event.position,
                        slid: false,
                        image: on_image(event.position),
                        again: look.closing.take().is_some(),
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
                let Some(press) = press.filter(|press| !press.slid) else {
                    return;
                };
                // 双击缩略图打开的，第二下落在这里，不算
                if event.click_count > 1 && !press.again {
                    return;
                }
                match (press.image, &close) {
                    (true, Some(close)) if !press.again => up.update(cx, |look, cx| {
                        look.close_soon(close.clone(), window, cx);
                    }),
                    (true, _) => up.update(cx, |look, cx| {
                        look.swap(look.from_center(event.position), cx);
                    }),
                    (false, Some(close)) => close(window, cx),
                    (false, None) => {}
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
            .child(bar.render(cx))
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
        let Some(focus) = inline else {
            let cover = stage.w(full.width).h(full.height).bg(black().opacity(0.72));
            // 盖住整个窗口，不只是它所在的那一块
            return deferred(anchored().position(Point::default()).child(cover))
                .with_priority(2)
                .into_any_element();
        };
        let keys = look.clone();
        let measure = canvas(
            move |bounds, window, cx| {
                if look.read(cx).area != bounds {
                    look.update(cx, |look, _| look.area = bounds);
                    window.on_next_frame(move |_, cx| look.update(cx, |_, cx| cx.notify()));
                }
            },
            |_, _, _, _| {},
        );
        stage
            .size_full()
            .track_focus(&focus)
            .on_key_down(move |event, window, cx| {
                if Look::key(&keys, &event.keystroke, window, cx) {
                    cx.stop_propagation();
                }
            })
            .child(measure.absolute().inset_0())
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use std::sync::Arc;

    use gpui_kit::{RenderImage, size};

    use super::{Place, fitted, moved, rotated, zoomed};

    #[test]
    fn 转方向_每一帧都转() {
        // 三宽两高，一个像素一个数
        let frame = |from: u8| {
            let bytes = (0..6).flat_map(|at| [from + at, 0, 0, 255]).collect();
            image::Frame::new(image::RgbaImage::from_raw(3, 2, bytes).unwrap())
        };
        let image = Arc::new(RenderImage::new(vec![frame(0), frame(10)]));
        let read = |image: &RenderImage, at: usize| {
            let bytes = image.as_bytes(at).unwrap();
            bytes.iter().step_by(4).copied().collect::<Vec<u8>>()
        };
        let right = rotated(&image, 1).unwrap();
        assert_eq!(right.size(1), size(2.into(), 3.into()));
        assert_eq!(read(&right, 0), [3, 0, 4, 1, 5, 2]);
        assert_eq!(read(&right, 1), [13, 10, 14, 11, 15, 12]);
        assert_eq!(read(&rotated(&image, 2).unwrap(), 0), [5, 4, 3, 2, 1, 0]);
        assert_eq!(read(&rotated(&image, 3).unwrap(), 0), [2, 5, 1, 4, 0, 3]);
    }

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
