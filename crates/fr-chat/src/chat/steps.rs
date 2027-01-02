//! 程序列的步骤，这一轮做到哪了（[`fr_front::chat::steps_of`]）：输入框上面一行，写着正在做的一步、做完了几步，
//! 点开是整份清单。和在跑的子会话在同一张卡片里（见 `side.rs`）。

use fr_core::i18n::tr;
use fr_front::chat::{StepsView, TodoMark, steps_of};
use fr_ui::{fonts, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::ChatView;
use super::render::{TODO_ROW, fold_mark, todo_rows};

/// 点开没有，记在 [`ChatView::toggled`] 里
const OPEN: &str = "~steps";
/// 点开最多露出几步，再多的滚着看
const SHOWN: f32 = 6.;

/// 点开的清单滚到哪了。
#[derive(Default)]
pub(super) struct List {
    scroll: ScrollHandle,
    /// 上次滚到的是第几步
    at: Option<usize>,
}

impl List {
    /// 正在做的是第 `at` 步（没点开、没有在做的是 None）：换了一步、刚点开时滚过去，上面留一步，下面是接着要
    /// 做的。
    fn follow(&mut self, at: Option<usize>) {
        if let Some(at) = at.filter(|at| self.at != Some(*at)) {
            let first = at.saturating_sub(1);
            let top = |nth| self.scroll.bounds_for_item(nth).map(|row| row.top());
            let mut offset = self.scroll.offset();
            // 还没画过的不知道各行多高，照一行算
            offset.y = match (top(0), top(first)) {
                (Some(start), Some(row)) => start - row,
                _ => px(-TODO_ROW * first as f32),
            };
            self.scroll.set_offset(offset);
        }
        self.at = at;
    }
}

impl ChatView {
    pub(super) fn render_steps(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let StepsView {
            count,
            now,
            note,
            todos,
        } = steps_of(&self.state)?;
        let open = self.is_open(OPEN, false);
        let at = (todos.iter()).position(|todo| todo.state == TodoMark::Active);
        self.steps.follow(at.filter(|_| open));
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let small = |text: String| {
            div()
                .flex_none()
                .text_size(fonts::chat_px(12.))
                .text_color(muted)
                .child(text)
        };
        let label = format!("{count} {now}");
        // 点开的清单里标着正在做的那步，这里不再写一遍
        let title = if open { tr("步骤").into() } else { now };
        let row = h_flex()
            .id("chat-steps")
            .test_support()
            .aria_label(label)
            .h(px(30.))
            .px(px(10.))
            .gap(px(10.))
            .rounded(px(9.))
            .text_size(fonts::chat_px(13.))
            .cursor_pointer()
            .hover(|s| s.bg(hover))
            .child(ui::icon(IconName::ListTodo).size(px(15.)).text_color(muted))
            .child(ui::clipped("chat-steps-now", title).flex_1())
            .when(!note.is_empty(), |el| el.child(small(note)))
            .child(small(count))
            .child(fold_mark(open, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                if !this.toggled.remove(OPEN) {
                    this.toggled.insert(OPEN.into());
                }
                cx.notify();
            }));
        let list = open.then(|| {
            v_flex()
                .id("chat-steps-list")
                .test_support()
                .w_full()
                .max_h(px(TODO_ROW * SHOWN))
                .overflow_y_scroll()
                .track_scroll(&self.steps.scroll)
                .px(px(10.))
                .mb(px(4.))
                .text_size(fonts::chat_px(13.))
                .children(todo_rows(&todos, cx))
        });
        Some(
            v_flex()
                .w_full()
                .child(row)
                .children(list)
                .into_any_element(),
        )
    }
}
