//! 左栏的键盘操作，和会话页的一样：F6 在左栏和终端之间换焦点；焦点在左栏时 ↑↓ 换终端，Enter、→
//! 进到终端里输入，F2 改名。

use gpui_kit::*;

use super::{Scene, SshPage};

impl SshPage {
    /// 焦点在左栏（这一页本身）时的键。焦点在终端里时它没要的键不拿来换行。
    pub(super) fn on_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.focus.is_focused(window) {
            return;
        }
        let mods = &event.keystroke.modifiers;
        if mods.control || mods.alt || mods.shift || mods.platform {
            return;
        }
        match event.keystroke.key.as_str() {
            key @ ("up" | "down") => {
                let order: Vec<_> = (self.lines(cx).into_iter())
                    .flat_map(|host| host.lines)
                    .map(|line| line.slot)
                    .collect();
                let at = (self.scene == Scene::Term)
                    .then_some(self.shown.as_ref())
                    .flatten()
                    .and_then(|slot| order.iter().position(|other| other == slot));
                if let Some(next) = step(order.len(), at, key == "down") {
                    self.show(order[next].clone(), window, cx);
                }
            }
            "enter" | "right" if self.scene == Scene::Term => self.focus_scene(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// F6、Shift+F6：焦点在左栏和右边（终端、搜索框）之间换。
    pub(super) fn switch_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus.is_focused(window) {
            self.focus_scene(window, cx);
        } else {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    /// F2：给右边显示着的终端改名（焦点在左栏时；在终端里时这个键归里面的程序）。
    pub(super) fn rename_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.scene != Scene::Term || !self.focus.is_focused(window) {
            return;
        }
        let shown = self.shown.clone();
        let line = (self.lines(cx).into_iter())
            .flat_map(|host| host.lines)
            .find(|line| Some(&line.slot) == shown.as_ref());
        if let Some(line) = line {
            self.rename(&line, window, cx);
        }
    }
}

/// ↑↓ 换到第几个：没选着的从第一个起，到头了停在头上。
fn step(len: usize, at: Option<usize>, down: bool) -> Option<usize> {
    let last = len.checked_sub(1)?;
    Some(match (at, down) {
        (None, _) => 0,
        (Some(at), true) => (at + 1).min(last),
        (Some(at), false) => at.saturating_sub(1),
    })
}

#[cfg(test)]
mod tests {
    use super::step;

    #[test]
    fn 上下键_没选着的从第一个起_到头停住_空的不动() {
        assert_eq!(step(3, None, true), Some(0));
        assert_eq!(step(3, None, false), Some(0));
        assert_eq!(step(3, Some(0), true), Some(1));
        assert_eq!(step(3, Some(2), true), Some(2));
        assert_eq!(step(3, Some(0), false), Some(0));
        assert_eq!(step(0, None, true), None);
    }
}
