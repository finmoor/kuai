//! 主机页、工作区页、会话页左边那一栏右边的分隔条。
//!
//! 这三页左边那一栏和仓库页的侧栏一样宽，用的是设置里同一个数（见 [`sidebar_open`]）：
//! 会话页的画面这样才和仓库的终端页一样大，换页时终端不用改行列。所以拖哪一页的分隔条，几页一起变；
//! 双击回到默认宽度。这几页往左拖到头只是停在最窄，不像仓库页那样藏起。远程页的左栏只放导航和 SSH
//! 终端，宽度单独记（[`ssh_handle`]）。
//!
//! 用法：那一栏 `.relative()`，最后一个孩子放 [`handle`]；页面的根上接
//! `.on_drag_move(cx.listener(|this, event: &DragMoveEvent<DragSide>, window, cx| …))`，交给 [`drag`]。

use gpui_kit::component::InteractiveElementExt as _;
use gpui_kit::component::resizable::{HandleEdge, resize_handle};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app_state::AppState;
use crate::settings::Layout;

/// 拖这条分隔条。GPUI 按这个类型认是哪一种拖动；它自己不用画出来。
#[derive(Clone, Copy)]
pub struct DragSide;

impl Render for DragSide {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// 分隔条，贴在那一栏右边的里侧。双击回到默认宽度。
pub fn handle(id: impl Into<ElementId>, app: &Entity<AppState>) -> impl IntoElement {
    handle_with(id, app, |layout| layout.sidebar = None)
}

/// 远程页左栏的分隔条：宽度单独记（[`Layout::ssh_sidebar`]），拖动由远程页自己接，双击回到它的默认
/// 宽度。
pub fn ssh_handle(id: impl Into<ElementId>, app: &Entity<AppState>) -> impl IntoElement {
    handle_with(id, app, |layout| layout.ssh_sidebar = None)
}

/// 不画线的分隔条：鼠标移上去、拖着时才显出一条线。
pub fn quiet_line() -> base::ResizeHandleRenderer {
    std::rc::Rc::new(
        |handle: &base::ResizeHandleContext, _: &mut Window, cx: &mut App| {
            let shown = !matches!(handle.state(), base::ResizeHandleState::Idle);
            let border = gpui_kit::component::ActiveTheme::theme(cx).border;
            Some(
                div()
                    .flex_none()
                    .w(px(1.))
                    .h_full()
                    .when(shown, |line| line.bg(border))
                    .into_any_element(),
            )
        },
    )
}

/// 分隔条，双击时 `reset` 改设置里记的宽度。
fn handle_with(
    id: impl Into<ElementId>,
    app: &Entity<AppState>,
    reset: fn(&mut Layout),
) -> impl IntoElement {
    let app = app.downgrade();
    resize_handle::<DragSide, DragSide>(id, Axis::Horizontal)
        .with_appearance(quiet_line())
        .inside(HandleEdge::Trailing)
        .on_drag(DragSide, |drag, _, _, cx| cx.new(|_| *drag))
        .on_double_click(move |_, _, cx| {
            app.update(cx, |app, cx| app.edit_layout(cx, reset)).ok();
        })
}

/// 拖着分隔条走：鼠标离页面左边多远，那一栏就多宽。先按窗口收一收再存（和仓库页的算法一样），
/// 拖到头以后再往回拖，马上就跟手。`event.bounds` 是接 `on_drag_move` 的页面根的范围。
pub fn drag(
    app: &Entity<AppState>,
    event: &DragMoveEvent<DragSide>,
    window: &Window,
    cx: &mut App,
) {
    let from_left = f32::from(event.event.position.x - event.bounds.left());
    let viewport = f32::from(window.viewport_size().width);
    let mut layout = app.read(cx).settings.layout;
    layout.sidebar = Some(from_left.max(0.));
    let width = sidebar_open(&layout, viewport).round();
    app.update(cx, |app, cx| {
        app.edit_layout(cx, |layout| layout.sidebar = Some(width))
    });
}

/// 侧栏不拖时的宽度；窗口不到 [`SLIM_BELOW`] 宽时窄一些
pub const SIDEBAR_DEFAULT: f32 = 264.;
const SIDEBAR_SLIM: f32 = 242.;
const SLIM_BELOW: f32 = 1180.;

/// 侧栏展开着时多宽（窗口宽 `vw`）：右边至少留 560 给提交列表或文件列表加改动。
///
/// 会话页左边的列表也用它，右边的画面才和仓库的终端页一样大。
pub fn sidebar_open(layout: &Layout, vw: f32) -> f32 {
    let max = (vw - 560.).min(480.);
    let default = match vw <= SLIM_BELOW {
        true => SIDEBAR_SLIM,
        false => SIDEBAR_DEFAULT,
    };
    layout.sidebar.unwrap_or(default).clamp(160., max.max(160.))
}
