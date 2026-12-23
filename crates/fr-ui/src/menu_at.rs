//! 在鼠标那里弹一个菜单：点的是文字里的一处（链接、一条消息），不是整个元素，用不上组件库的 `context_menu`。

use gpui_kit::component::menu::PopupMenu;
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 开着的菜单，放在用它的那一页里；画的时候接上 [`MenuAt::render`]。
#[derive(Default)]
pub struct MenuAt {
    open: Option<(Point<Pixels>, Entity<PopupMenu>)>,
    closed: Option<Subscription>,
}

impl MenuAt {
    /// 在 `position` 弹出 `menu`。`mine` 从那一页里取出这一个。
    pub fn show<T: 'static>(
        this: &mut T,
        mine: impl Fn(&mut T) -> &mut MenuAt + 'static,
        position: Point<Pixels>,
        menu: Entity<PopupMenu>,
        window: &mut Window,
        cx: &mut Context<T>,
    ) {
        menu.focus_handle(cx).focus(window, cx);
        let slot = mine(this);
        slot.open = Some((position, menu.clone()));
        slot.closed = Some(cx.subscribe(&menu, move |this, _, _: &DismissEvent, cx| {
            mine(this).open = None;
            cx.notify();
        }));
        cx.notify();
    }

    /// 正开着：文字里的提示画在菜单上面，这时不提示。
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// 开着的菜单（画在最上面一层）。
    pub fn render(&self) -> Option<AnyElement> {
        let (position, menu) = self.open.clone()?;
        Some(
            deferred(
                anchored()
                    .position(position)
                    .snap_to_window_with_margin(px(8.))
                    .child(menu),
            )
            .with_priority(gpui_kit::base::POPUP_PRIORITY)
            .into_any_element(),
        )
    }
}
