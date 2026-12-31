//! 界面上放子窗口的一块区域：每画一帧，在它显示出来之后照这一帧摆一次（[`settle`]）。跟着区域走；菜单、弹层、
//! 提示盖住几块的，在子窗口上挖洞，它照样活着；对话框这种整块盖住的，换成一张照片（见 [`Show`]）。
//!
//! 用它的视图实现 [`Staged`]，存一个 [`Stage`]，画的时候放一个 [`Area`]。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use fr_ui::{floating, win};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use crate::layout::{self, Cover, Frame};

/// 对话框淡出的时长。
const FADE: Duration = Duration::from_millis(160);
/// 洞填上以后等系统画出来再拍照。
const REFILL: Duration = Duration::from_millis(30);
/// 子窗口重新露出来要几十毫秒才画好，照片先垫着。
const PICTURE_LINGERS: Duration = Duration::from_millis(300);
/// 拖着东西进来这么深才算在它上面：分隔条贴着边走。
const DRAG_DEPTH: Pixels = px(24.);

/// 一个子窗口。
pub trait Native: 'static {
    /// 主窗口是不是还是它（界面挪到别的窗口去了就不是）。
    fn belongs_to(&self, parent: win::Hwnd) -> bool;
    fn place(&self, frame: &Frame, scale: f32);
    fn show(&self);
    fn hide(&self);
    fn is_shown(&self) -> bool;
    /// 现在的样子，在后台线程上拍。
    fn picture(&self) -> Box<dyn FnOnce() -> Option<RenderImage> + Send>;
    /// 鼠标在它露着的地方时，在主窗口里的位置。
    fn pointer(&self) -> Option<Point<Pixels>>;
}

#[cfg(windows)]
impl crate::child::Child {
    /// [`Native::picture`]
    pub fn boxed_picture(&self) -> Box<dyn FnOnce() -> Option<RenderImage> + Send> {
        Box::new(self.picture())
    }
}

/// 里面放着子窗口的视图。
pub trait Staged: Sized + 'static {
    type Native: Native;

    fn stage(&self) -> &Stage<Self::Native>;
    fn stage_mut(&mut self) -> &mut Stage<Self::Native>;
    /// 这一帧画着它：没建的建。能露出来了才给。
    fn ready(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Rc<Self::Native>>;
    /// 刚露出来：藏着的窗口接不了焦点，等着焦点的这时再给。
    fn revealed(&self, window: &Window);
}

/// 建好的子窗口；元素不画了要马上藏它，所以和 [`Guard`] 共用。
type Slot<N> = Rc<RefCell<Option<Rc<N>>>>;

pub struct Stage<N> {
    slot: Slot<N>,
    corners: Corners<Pixels>,
    /// 这块区域在画面上
    present: Rc<Cell<bool>>,
    /// 这块区域不在画面上了。不在更新界面的过程里叫
    gone: Rc<dyn Fn()>,
    show: Show,
    /// 子窗口上挖着洞
    holed: bool,
    picture: Option<Picture>,
    /// 不用了的照片，下一帧以后从显存里去掉
    spent: Vec<Arc<RenderImage>>,
    clearing: Option<Task<()>>,
}

/// 子窗口和盖在上面的东西怎么摆。
enum Show {
    /// 它自己露着，被盖住的几块挖了洞
    Live,
    /// 整块被盖住了，正在拍照，它还露着
    Taking { _task: Task<()> },
    /// 它藏了，底下垫着照片
    Still { leaving: Leaving },
}

/// 整块盖住的走了，剩下的一块多半是对话框正在淡出，等它走完再露出来。
enum Leaving {
    No,
    Waiting { _task: Task<()> },
    Done,
}

/// 子窗口的照片。
struct Picture {
    image: Arc<RenderImage>,
    /// 在这块区域里的位置
    bounds: Bounds<Pixels>,
}

/// 这一帧画在哪。
struct Place {
    bounds: Bounds<Pixels>,
    mask: Bounds<Pixels>,
    hitbox: Hitbox,
}

impl<N: Native> Stage<N> {
    pub fn new(gone: impl Fn() + 'static) -> Self {
        Self {
            slot: Slot::default(),
            corners: Corners::default(),
            present: Rc::default(),
            gone: Rc::new(gone),
            show: Show::Live,
            holed: false,
            picture: None,
            spent: Vec::new(),
            clearing: None,
        }
    }

    pub fn native(&self) -> Option<Rc<N>> {
        self.slot.borrow().clone()
    }

    pub fn put(&self, native: Rc<N>) {
        *self.slot.borrow_mut() = Some(native);
    }

    /// 这块区域在画面上。
    pub fn present(&self) -> bool {
        self.present.get()
    }

    /// 四个角的圆角：贴着圆角框的边放时，和框里侧的一样。画它的那一页画之前给。
    pub fn set_corners(&mut self, corners: Corners<Pixels>) {
        self.corners = corners;
    }

    /// 回到刚开始的样子。返回原来的那个：丢掉它可能带出别的窗口消息，由调用方挑时候。
    pub fn clear<V: Staged>(&mut self, cx: &mut Context<V>) -> Option<Rc<N>> {
        self.reset(cx);
        self.slot.borrow_mut().take()
    }

    /// 不画了以后：再露出来时从头来。
    pub fn reset<V: Staged>(&mut self, cx: &mut Context<V>) {
        self.show = Show::Live;
        self.holed = false;
        self.drop_picture(cx);
    }

    /// 视图释放时：照片从显存里去掉。
    pub fn release(&mut self, window: &mut Window, cx: &mut App) {
        let picture = self.picture.take().map(|picture| picture.image);
        for image in self.spent.drain(..).chain(picture) {
            cx.drop_image(image, Some(window));
        }
    }

    fn drop_picture<V: 'static>(&mut self, cx: &mut Context<V>) {
        if let Some(picture) = self.picture.take() {
            self.spent.push(picture.image);
            cx.notify();
        }
    }
}

/// 照刚显示出来的这一帧摆。返回要补给 GPUI 的鼠标位置。
fn settle<V: Staged>(
    view: &mut V,
    place: Place,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Option<Point<Pixels>> {
    let stage = view.stage_mut();
    stage.present.set(true);
    for image in stage.spent.drain(..) {
        cx.drop_image(image, Some(window));
    }
    let native = view.ready(window, cx)?;

    let area = place.bounds.intersect(&place.mask);
    let mouse = window.mouse_position();
    // 拖着东西进来：要看得见拖的是什么
    let dragged = cx.has_active_drag() && area.inset(DRAG_DEPTH).contains(&mouse);
    let covered = layout::cover(area, |at| !place.hitbox.is_hovered_at(at, window));
    let floats = match covered {
        Cover::Parts(parts) if !dragged => {
            let noted = floating::noted(window, cx);
            Some(layout::floats(area, &parts, noted, cx.theme().radius))
        }
        _ => None,
    };
    let scale = window.scale_factor();
    let holes = floats.as_deref().unwrap_or_default();
    let corners = view.stage().corners;
    let Some(frame) = Frame::new(place.bounds, place.mask, holes, corners, scale) else {
        // 整块滚出去了
        native.hide();
        return None;
    };
    native.place(&frame, scale);
    let stage = view.stage_mut();
    match (&stage.show, floats) {
        (Show::Live | Show::Taking { .. }, Some(_)) => {
            stage.show = Show::Live;
            stage.holed = !frame.holes.is_empty();
            reveal(view, &native, window);
        }
        // 还没露过面，没什么可拍的
        (Show::Live, None) if !native.is_shown() => {
            stage.show = Show::Still {
                leaving: Leaving::No,
            };
        }
        (Show::Live, None) => {
            let at = Bounds::new(area.origin - place.bounds.origin, area.size);
            take_picture(view, &native, at, window, cx);
        }
        (Show::Taking { .. }, None) => {}
        // 照片已经画出来了
        (Show::Still { .. }, None) => {
            stage.show = Show::Still {
                leaving: Leaving::No,
            };
            native.hide();
        }
        (Show::Still { leaving }, Some(floats)) => {
            if floats.is_empty() || matches!(leaving, Leaving::Done) {
                stage.show = Show::Live;
                stage.holed = !frame.holes.is_empty();
                reveal(view, &native, window);
                clear_picture_soon(view, cx);
            } else if matches!(leaving, Leaving::No) {
                wait_for_fade(view, cx);
            }
        }
    }
    // 鼠标进了子窗口，GPUI 收不到移动，还以为它停在原处：悬停的样子、提示不会收走
    match !window.is_window_hovered() && !area.contains(&mouse) {
        true => native.pointer(),
        false => None,
    }
}

fn reveal<V: Staged>(view: &V, native: &V::Native, window: &Window) {
    if !native.is_shown() {
        native.show();
        view.revealed(window);
    }
}

fn take_picture<V: Staged>(
    view: &mut V,
    native: &V::Native,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let take = native.picture();
    let holed = std::mem::take(&mut view.stage_mut().holed);
    let task = cx.spawn_in(window, async move |this, cx| {
        if holed {
            cx.background_executor().timer(REFILL).await;
        }
        let image = cx.background_spawn(async move { take() }).await;
        let _ = this.update(cx, |this, cx| {
            let stage = this.stage_mut();
            stage.drop_picture(cx);
            stage.clearing = None;
            stage.picture = image.map(|image| Picture {
                image: Arc::new(image),
                bounds,
            });
            stage.show = Show::Still {
                leaving: Leaving::No,
            };
            cx.notify();
        });
    });
    view.stage_mut().show = Show::Taking { _task: task };
}

fn wait_for_fade<V: Staged>(view: &mut V, cx: &mut Context<V>) {
    let task = cx.spawn(async move |this, cx| {
        cx.background_executor().timer(FADE).await;
        let _ = this.update(cx, |this, cx| {
            this.stage_mut().show = Show::Still {
                leaving: Leaving::Done,
            };
            cx.notify();
        });
    });
    view.stage_mut().show = Show::Still {
        leaving: Leaving::Waiting { _task: task },
    };
}

fn clear_picture_soon<V: Staged>(view: &mut V, cx: &mut Context<V>) {
    if view.stage().picture.is_none() {
        return;
    }
    let task = cx.spawn(async move |this, cx| {
        cx.background_executor().timer(PICTURE_LINGERS).await;
        let _ = this.update(cx, |this, cx| this.stage_mut().drop_picture(cx));
    });
    view.stage_mut().clearing = Some(task);
}

// ---------- 画面上的那一块 ----------

/// 占满放它的框。
pub struct Area<V>(pub Entity<V>);

/// 跟着元素走的记号：哪一帧里没有画这块区域，它就被丢掉，子窗口马上藏起来。
struct Guard<N: Native> {
    slot: Slot<N>,
    present: Rc<Cell<bool>>,
    gone: Rc<dyn Fn()>,
}

impl<N: Native> Drop for Guard<N> {
    fn drop(&mut self) {
        self.present.set(false);
        if let Some(native) = &*self.slot.borrow() {
            native.hide();
        }
        (self.gone)();
    }
}

impl<V: Staged> IntoElement for Area<V> {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl<V: Staged> Element for Area<V> {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some("web-area".into())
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
        let style = Style {
            size: Size::full(),
            ..Default::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        floating::watch(window, cx);
        // 鼠标归子窗口，底下的都收不到；问有没有盖住时也不用再往下找
        window.insert_hitbox(bounds, HitboxBehavior::BlockMouse)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        let stage = self.0.read(cx).stage();
        let (slot, present) = (stage.slot.clone(), stage.present.clone());
        let (gone, corners) = (stage.gone.clone(), stage.corners);
        // 洞的边上会露出一线，照浮层的样子配：不用里面的底色
        let ground = cx.theme().background;
        let picture = (stage.picture.as_ref()).map(|it| (it.image.clone(), it.bounds));
        if let Some(id) = id {
            window.with_element_state(id, |guard: Option<Guard<V::Native>>, _| {
                // 不能用 unwrap_or：多造出来的那个丢掉时会把子窗口藏了
                let new = || Guard {
                    slot,
                    present,
                    gone,
                };
                ((), guard.unwrap_or_else(new))
            });
        }
        window.paint_quad(fill(bounds, ground).corner_radii(corners));
        if let Some((image, at)) = picture {
            let at = Bounds::new(bounds.origin + at.origin, at.size);
            if let Err(err) = window.paint_image(at, at, corners, image, 0, false) {
                log::warn!("Could not render page snapshot: {err}");
            }
        }
        let place = Place {
            bounds,
            mask: window.content_mask().bounds,
            hitbox: hitbox.clone(),
        };
        let view = self.0.clone();
        // 这一帧显示出来以后才摆：盖在上面的那些这时才都画完
        window.defer(cx, move |window, cx| {
            let moved = view.update(cx, |view, cx| settle(view, place, window, cx));
            if let Some(position) = moved {
                let moved = MouseMoveEvent {
                    position,
                    pressed_button: None,
                    modifiers: window.modifiers(),
                };
                window.dispatch_event(PlatformInput::MouseMove(moved), cx);
            }
        });
    }
}
