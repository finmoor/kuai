//! 点开的弹层：下面放不下就往上开，不盖住按钮；里面变高了重新放。焦点、点外面和 Esc 关掉都是组件库的
//! [`Popover`] 管，这里只定往哪边开。

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::Selectable;
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 离窗口的边、按钮留多少
const ROOM: f32 = 12.;
/// 展开多久
const ENTER: Duration = Duration::from_millis(180);

type Body = Rc<dyn Fn(&WeakEntity<PopoverState>, &mut Window, &mut App) -> AnyElement>;
type Opened = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// 开着的往哪边开。
#[derive(Default)]
struct Spot {
    /// 按钮在哪、里面多高
    button: Cell<Bounds<Pixels>>,
    high: Cell<Pixels>,
    /// 往上开；还没量好的是 None，先不露出来
    up: Cell<Option<bool>>,
    /// 什么时候露出来的
    since: Cell<Option<Instant>>,
}

impl Spot {
    /// 量好了，窗口 `tall` 高：现在的这边还放得下就不换。变了回真。
    fn settle(&self, tall: Pixels) -> bool {
        let button = self.button.get();
        let room = |up: bool| match up {
            true => button.top() - px(ROOM),
            false => tall - button.bottom() - px(ROOM),
        };
        let fits = |up: bool| self.high.get() <= room(up);
        let now = self.up.get();
        let up = match now {
            Some(up) if fits(up) => up,
            _ if fits(false) => false,
            _ => room(true) > room(false),
        };
        self.up.set(Some(up));
        if now.is_none() {
            self.since.set(Some(Instant::now()));
        }
        now != Some(up)
    }

    /// 露出来多少（0～1）。
    fn shown(&self, still: bool) -> f32 {
        match (self.up.get(), self.since.get()) {
            (Some(_), Some(since)) if !still => {
                let at = since.elapsed().as_secs_f32() / ENTER.as_secs_f32();
                1. - (1. - at.min(1.)).powi(3)
            }
            (Some(_), _) => 1.,
            (None, _) => 0.,
        }
    }
}

pub struct Dropper {
    id: ElementId,
    right: bool,
    center: bool,
    fill: bool,
    focus: Option<FocusHandle>,
    on_open: Option<Opened>,
    keep: Option<Rc<Cell<Bounds<Pixels>>>>,
}

impl Dropper {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            right: false,
            center: false,
            fill: false,
            focus: None,
            on_open: None,
            keep: None,
        }
    }

    /// 和按钮的右边对齐。
    pub fn right(mut self) -> Self {
        self.right = true;
        self
    }

    /// 和按钮的中间对齐。
    pub fn center(mut self) -> Self {
        self.center = true;
        self
    }

    /// 点在 `region` 里不算点到外面：和弹层联动的那一块（点了它，弹层里的跟着换，不关）。
    pub fn keep(mut self, region: Rc<Cell<Bounds<Pixels>>>) -> Self {
        self.keep = Some(region);
        self
    }

    /// 按钮占满那一格的宽度。
    pub fn fill(mut self) -> Self {
        self.fill = true;
        self
    }

    /// 打开时焦点放在哪。
    pub fn focus(mut self, focus: FocusHandle) -> Self {
        self.focus = Some(focus);
        self
    }

    /// 打开（真）、关上时叫。
    pub fn on_open(mut self, call: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_open = Some(Rc::new(call));
        self
    }

    /// `body` 画里面的，交给它的能关掉弹层。
    pub fn build<T>(
        self,
        trigger: T,
        body: impl Fn(&WeakEntity<PopoverState>, &mut Window, &mut App) -> AnyElement + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> Div
    where
        T: Selectable + IntoElement + 'static,
    {
        let spot =
            window.use_keyed_state((self.id.clone(), "spot"), cx, |_, _| Rc::<Spot>::default());
        let spot: Rc<Spot> = spot.read(cx).clone();
        let anchor = match (spot.up.get().unwrap_or(false), self.right, self.center) {
            (false, _, true) => Anchor::TopCenter,
            (true, _, true) => Anchor::BottomCenter,
            (false, false, _) => Anchor::TopLeft,
            (false, true, _) => Anchor::TopRight,
            (true, false, _) => Anchor::BottomLeft,
            (true, true, _) => Anchor::BottomRight,
        };
        let body: Body = Rc::new(body);
        let (measured, closed) = (spot.clone(), spot.clone());
        let on_open = self.on_open.clone();
        let shown = spot.shown(cx.reduce_motion());
        if spot.up.get().is_some() && shown < 1. {
            window.request_animation_frame();
        }
        // 从按钮那边长出来
        let keep = self.keep;
        let popover = Popover::new(self.id)
            .anchor(anchor)
            // 有联动的那一块时自己管点外面关
            .overlay_closable(keep.is_none())
            .offset(px(4. - 6. * (1. - shown)))
            .opacity(shown)
            .p_0()
            .when_some(self.focus, |popover, focus| popover.track_focus(&focus))
            .on_open_change(move |open, window, cx| {
                closed.up.set(None);
                closed.since.set(None);
                if let Some(call) = &on_open {
                    call(*open, window, cx);
                }
            })
            .trigger_style(match self.fill {
                true => StyleRefinement::default().w_full(),
                false => StyleRefinement::default().min_w_0(),
            })
            .trigger(trigger)
            .content(move |_, window, cx| {
                let state = cx.entity().downgrade();
                let spot = measured.clone();
                let measure = canvas(
                    move |bounds: Bounds<Pixels>, window, _| {
                        spot.high.set(bounds.size.height);
                        if spot.settle(window.viewport_size().height) {
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                );
                let outside = keep.clone().map(|keep| {
                    let popover = cx.entity().downgrade();
                    move |event: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                        if !keep.get().contains(&event.position) {
                            popover
                                .update(cx, |popover, cx| popover.dismiss(window, cx))
                                .ok();
                        }
                    }
                });
                div()
                    .relative()
                    .when_some(outside, |el, outside| el.on_mouse_down_out(outside))
                    .child(body(&state, window, cx))
                    .child(measure.absolute().inset_0())
            });
        let button = spot;
        div()
            .relative()
            .map(|el| match self.fill {
                true => el.w_full(),
                false => el.min_w_0(),
            })
            .child(popover)
            .child(
                canvas(
                    move |bounds, _, _| button.button.set(bounds),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
    }
}

/// 拿一块 `div` 当按钮；`open` 改点开着时的样子。
pub fn face<E: IntoElement + 'static>(el: E, open: fn(E, &App) -> E) -> Face<E> {
    Face {
        el,
        open,
        on: false,
    }
}

#[derive(IntoElement)]
pub struct Face<E: IntoElement + 'static> {
    el: E,
    open: fn(E, &App) -> E,
    on: bool,
}

impl<E: IntoElement + 'static> Selectable for Face<E> {
    fn selected(mut self, on: bool) -> Self {
        self.on = on;
        self
    }

    fn is_selected(&self) -> bool {
        self.on
    }
}

impl<E: IntoElement + 'static> RenderOnce for Face<E> {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        match self.on {
            true => (self.open)(self.el, cx),
            false => self.el,
        }
    }
}

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use gpui_kit::{Bounds, point, px, size};

    use super::Spot;

    #[test]
    fn 下面放不下就往上开_放得下的那边不换() {
        let spot = Spot::default();
        let at = |top: f32| Bounds::new(point(px(0.), px(top)), size(px(80.), px(28.)));
        spot.button.set(at(500.));
        spot.high.set(px(200.));
        assert!(spot.settle(px(800.)) && spot.up.get() == Some(false));
        // 变高了，上面放得下
        spot.high.set(px(400.));
        assert!(spot.settle(px(800.)) && spot.up.get() == Some(true));
        // 又变矮了：还在上面
        spot.high.set(px(100.));
        assert!(!spot.settle(px(800.)) && spot.up.get() == Some(true));
        // 两边都放不下：宽敞的那边
        spot.button.set(at(300.));
        spot.high.set(px(700.));
        assert!(spot.settle(px(800.)) && spot.up.get() == Some(false));
    }
}
