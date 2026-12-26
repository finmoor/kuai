//! 填着的对话框、表单页怎么离开，各处一样：没改过的，点外面、Esc、「取消」就关；改过的点外面不关，Esc、
//! 右上角的 ×、「取消」先问「放弃修改？」；正在存的不能关。存成了由表单自己关，没成的把原因写在框里。

use std::rc::Rc;

use fr_core::i18n::tr;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::{Disableable as _, WindowExt as _};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::{failure, hooks, ui};

/// 表单现在的样子。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Filling {
    /// 和打开时不一样了
    pub changed: bool,
    /// 正在存
    pub saving: bool,
}

type After = Rc<dyn Fn(&mut Window, &mut App)>;

/// 一个对话框的离开规矩：画对话框时 [`Leave::on`]，「取消」用 [`Leave::button`]。
#[derive(Clone)]
pub struct Leave {
    now: Rc<dyn Fn(&App) -> Filling>,
    after: Option<After>,
}

impl Leave {
    pub fn new(now: impl Fn(&App) -> Filling + 'static) -> Leave {
        Leave {
            now: Rc::new(now),
            after: None,
        }
    }

    /// 没存就关了以后接着做 `after`。
    pub fn then(mut self, after: impl Fn(&mut Window, &mut App) + 'static) -> Leave {
        self.after = Some(Rc::new(after));
        self
    }

    /// 点外面、Esc、右上角的 ×。
    pub fn on(&self, dialog: Dialog, cx: &App) -> Dialog {
        let now = (self.now)(cx);
        let leave = self.clone();
        dialog
            .overlay_closable(now == Filling::default())
            .on_cancel(move |_, window, cx| {
                let go = leave.may_go(window, cx);
                if go {
                    leave.left(window, cx);
                }
                go
            })
    }

    /// 「取消」。
    pub fn button(&self, id: impl Into<ElementId>, cx: &App) -> Button {
        let leave = self.clone();
        Button::new(id)
            .secondary()
            .label(tr("取消"))
            .disabled((self.now)(cx).saving)
            .on_click(move |_, window, cx| {
                if leave.may_go(window, cx) {
                    window.close_dialog(cx);
                    leave.left(window, cx);
                }
            })
    }

    /// 能不能这就关。改过的先问，答了放弃再关。
    fn may_go(&self, window: &mut Window, cx: &mut App) -> bool {
        let now = (self.now)(cx);
        if now.changed && !now.saving {
            let leave = self.clone();
            ask(window, cx, move |window, cx| {
                window.close_dialog(cx);
                leave.left(window, cx);
            });
        }
        now == Filling::default()
    }

    fn left(&self, window: &mut Window, cx: &mut App) {
        if let Some(after) = self.after.clone() {
            window.defer(cx, move |window, cx| after(window, cx));
        }
    }
}

/// 从表单里去别处：没改过的直接做 `go`，改过的先问，正在存的不动。
pub fn go(
    now: Filling,
    window: &mut Window,
    cx: &mut App,
    go: impl Fn(&mut Window, &mut App) + 'static,
) {
    match now {
        Filling { saving: true, .. } => {}
        Filling { changed: true, .. } => ask(window, cx, go),
        _ => go(window, cx),
    }
}

/// 问「放弃修改？」，答了放弃做 `go`。
pub fn ask(window: &mut Window, cx: &mut App, go: impl Fn(&mut Window, &mut App) + 'static) {
    ui::confirm_in(
        tr("放弃修改？").to_string(),
        tr("关闭将丢失未保存的修改。").to_string(),
        tr("放弃修改"),
        true,
        window,
        cx,
        go,
    );
}

/// 等主机回话，回来交给 `back`。窗口、表单已经没了的，没成的原因在最前面的窗口里提示。
pub fn wait<V: 'static, T: 'static>(
    asking: impl Future<Output = Result<T, String>> + 'static,
    window: &mut Window,
    cx: &mut Context<V>,
    back: impl FnOnce(&mut V, Result<T, String>, &mut Window, &mut Context<V>) + 'static,
) {
    cx.spawn_in(window, async move |this, cx| {
        let got = asking.await;
        let err = got.as_ref().err().cloned();
        let told = this.update_in(cx, |this, window, cx| back(this, got, window, cx));
        if let (Err(_), Some(err)) = (told, err) {
            let app: &mut AsyncApp = cx;
            app.update(|cx| {
                hooks::front_window(cx, move |window, cx| {
                    window.push_notification(failure::from_text(&err), cx)
                })
            });
        }
    })
    .detach();
}
