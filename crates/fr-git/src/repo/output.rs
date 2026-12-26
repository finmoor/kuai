//! 底部的「输出」：获取、拉取、推送这类操作的完整输出，包括 `remote:` 开头的远程输出
//! （服务器上 hook 的说明、创建合并请求的链接），执行中实时更新。
//!
//! 打开的地方：工具栏上的进度（执行中点它）、通知里的「查看输出」、推送菜单的「查看上次推送的
//! 输出」。显示的是活动记录里那个操作的几条（见 `activity.rs`），这里只记是哪几条。

use std::collections::VecDeque;

use fr_core::i18n::tr;
use fr_core::tf;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::activity::{Entry, Outcome};
use super::{RepoView, SHEET_GAP, sheet};

/// 做完的操作留几个可以再打开
const RECENT: usize = 20;

#[derive(Default)]
pub(super) struct Output {
    /// 底部的抽屉开着
    pub(super) open: bool,
    /// 指定看哪个操作；没指定看最近的（正在执行的，没有就是刚做完的）
    pinned: Option<Op>,
    /// 正在执行的操作
    current: Option<Op>,
    /// 做完的操作，新的在前
    recent: VecDeque<Op>,
    /// 只看远程的输出
    remote_only: bool,
    scroll: ScrollHandle,
}

/// 一个操作：名字和它每一步在活动记录里的编号。
#[derive(Clone, PartialEq, Debug)]
pub(super) struct Op {
    label: SharedString,
    ids: Vec<u64>,
    /// 有联网的一步（获取、拉取、推送……）
    net: bool,
    /// 是推送（「查看上次推送的输出」找它）
    push: bool,
}

impl Output {
    /// 开始一个操作。开着的抽屉跟着看它。
    pub(super) fn start(&mut self, label: SharedString, net: bool, push: bool) {
        self.current = Some(Op {
            label,
            ids: Vec::new(),
            net,
            push,
        });
        self.pinned = None;
    }

    /// 操作的一步开始了，`id` 是它在活动记录里的编号。
    pub(super) fn step(&mut self, id: u64) {
        if let Some(op) = &mut self.current {
            op.ids.push(id);
        }
    }

    /// 操作做完了：留在最近的里面（一步都没开始的不留）。
    pub(super) fn finish(&mut self) {
        let Some(op) = self.current.take() else {
            return;
        };
        if !op.ids.is_empty() {
            self.recent.push_front(op);
            self.recent.truncate(RECENT);
        }
    }

    fn shown(&self) -> Option<&Op> {
        self.pinned
            .as_ref()
            .or(self.current.as_ref())
            .or(self.recent.front())
    }

    /// 最近一次推送。
    pub(super) fn last_push(&self) -> Option<Op> {
        self.recent.iter().find(|op| op.push).cloned()
    }
}

/// 远程说的话：`remote:` 开头的行。
fn remote_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .filter(|line| line.trim_start().starts_with("remote:"))
}

impl RepoView {
    /// 写操作开始时调。
    pub(super) fn output_start(&mut self, label: SharedString, net: bool, push: bool) {
        self.output.start(label, net, push);
        self.output.scroll.scroll_to_bottom();
    }

    /// 打开底部的输出：`op` 是要看的操作，None 看最近的。
    pub(super) fn open_output(&mut self, op: Option<Op>, cx: &mut Context<Self>) {
        self.output.pinned = op;
        self.output.open = true;
        self.output.scroll.scroll_to_bottom();
        cx.notify();
    }

    /// 工具栏上的进度点了：开着就关，关着就打开看正在执行的。
    pub(super) fn toggle_output(&mut self, cx: &mut Context<Self>) {
        match self.output.open {
            true => {
                self.output.open = false;
                cx.notify();
            }
            false => self.open_output(None, cx),
        }
    }

    /// 底部的输出占多高（开着时）；关着是 0。只在 Git 页上有。
    pub(super) fn output_height(&self) -> f32 {
        if !self.output.open || self.page != super::Page::Git {
            return 0.;
        }
        (f32::from(self.viewport.height) * 0.3).clamp(140., 300.)
    }

    /// 刚做完的那个操作联过网的话，打开底部输出看它的回调（失败的通知里「查看输出」用）。
    pub(super) fn output_opener(&self, cx: &Context<Self>) -> Option<super::ops::OpenOutput> {
        let op = self.output.recent.front().filter(|op| op.net).cloned()?;
        let view = cx.entity().downgrade();
        Some(std::rc::Rc::new(move |_: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| this.open_output(Some(op.clone()), cx))
                .ok();
        }))
    }

    /// 底部的输出；关着时没有。
    pub(super) fn render_output(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.output.open {
            return None;
        }
        let height = self.output_height();
        let theme = cx.theme();
        let (muted, fg, danger) = (theme.muted_foreground, theme.foreground, theme.danger);
        let op = self.output.shown().cloned();
        let entries: Vec<Entry> = op
            .iter()
            .flat_map(|op| op.ids.iter())
            .filter_map(|id| self.activity.get(*id).cloned())
            .collect();
        let running = entries.iter().any(|e| e.outcome == Outcome::Running);
        let outcome = if running {
            Outcome::Running
        } else if entries.iter().any(|e| e.outcome == Outcome::Failed) {
            Outcome::Failed
        } else if entries.iter().any(|e| e.outcome == Outcome::Cancelled) {
            Outcome::Cancelled
        } else {
            Outcome::Done
        };
        // 执行中、看着最底下时跟着滚（往上翻了就不动）
        if running {
            let handle = &self.output.scroll;
            let at_bottom = handle.offset().y <= -handle.max_offset().y + px(24.);
            if at_bottom {
                handle.scroll_to_bottom();
            }
        }
        let remote_only = self.output.remote_only;
        let mut copy = String::new();
        let mut blocks: Vec<AnyElement> = Vec::new();
        for entry in &entries {
            let lines: Vec<&str> = match remote_only {
                true => remote_lines(&entry.output).collect(),
                false => entry.output.lines().collect(),
            };
            if remote_only && lines.is_empty() {
                continue;
            }
            copy.push_str(&format!("$ {}\n", entry.command));
            for line in &lines {
                copy.push_str(line);
                copy.push('\n');
            }
            // 远程说的话颜色深，一眼能从 git 自己的进度里认出来
            let rows = lines.iter().map(|line| {
                let remote = line.trim_start().starts_with("remote:");
                div()
                    .whitespace_normal()
                    .when(remote, |row| row.text_color(fg))
                    .child(line.to_string())
            });
            blocks.push(
                v_flex()
                    .child(
                        div()
                            .mb(px(2.))
                            .whitespace_normal()
                            .child(format!("$ {}", entry.command)),
                    )
                    .children(rows)
                    .into_any_element(),
            );
        }
        let empty: Option<SharedString> = match (&op, blocks.is_empty()) {
            (None, _) => Some(tr("暂无输出").into()),
            (Some(_), true) if remote_only => Some(tr("远程无输出。").into()),
            (Some(_), true) => Some(tr("（无输出）").into()),
            _ => None,
        };
        // 只有没成的上色
        let state = op.as_ref().map(|_| {
            let row = h_flex()
                .flex_none()
                .gap(px(6.))
                .text_size(ui::text_px(12.5))
                .text_color(muted);
            match outcome {
                Outcome::Running => row.child(fr_ui::marks::sticks(15.)).child(tr("正在执行…")),
                Outcome::Done => row.child(tr("完成")),
                Outcome::Failed => row.text_color(danger).child(tr("失败")),
                Outcome::Cancelled => row.child(tr("已取消")),
            }
        });
        let title: SharedString = match &op {
            Some(op) => tf!("输出 · {label}", label = op.label.as_ref()).into(),
            None => tr("输出").into(),
        };
        let tab = |id: &'static str, label: &'static str, remote: bool| {
            ui::seg(id, label, remote_only == remote, cx).when(remote_only != remote, |seg| {
                seg.on_click(cx.listener(move |this, _, _, cx| {
                    this.output.remote_only = remote;
                    cx.notify();
                }))
            })
        };
        let nothing = copy.is_empty();
        let head = h_flex()
            .flex_none()
            .h(px(44.))
            .pl(px(20.))
            .pr(px(10.))
            .gap(px(10.))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(ui::text_px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .children(state)
            .child(div().flex_1().min_w(px(8.)))
            .child(
                ui::segs(cx)
                    .child(tab("output-all", tr("全部"), false))
                    .child(tab("output-remote", tr("仅远程输出"), true)),
            )
            .child(
                ui::head_button("output-copy", IconName::Copy, false, cx)
                    .tooltip(|window, cx| ui::tip(tr("复制输出"), window, cx))
                    .map(|button| match nothing {
                        true => button.opacity(0.5),
                        false => button.on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                        }),
                    }),
            )
            .child(
                ui::head_button("output-close", IconName::X, false, cx)
                    .tooltip(|window, cx| ui::tip(tr("关闭"), window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.output.open = false;
                        cx.notify();
                    })),
            );
        Some(
            div()
                .id("output-drawer")
                .flex_none()
                .h(px(height))
                .px(px(SHEET_GAP))
                .pb(px(SHEET_GAP))
                .child(
                    sheet(cx).child(head).child(
                        div()
                            .id("output-text")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.output.scroll)
                            .px(px(20.))
                            .pb(px(12.))
                            .font_family(fr_ui::fonts::mono())
                            .text_size(ui::text_px(12.5))
                            .line_height(px(20.))
                            .text_color(muted)
                            .child(match empty {
                                Some(text) => div().child(text).into_any_element(),
                                None => v_flex().gap(px(10.)).children(blocks).into_any_element(),
                            }),
                    ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Output, remote_lines};

    #[test]
    fn 远程说的话() {
        let new_branch = "remote: \nremote: Create a pull request for 'x' on GitHub by visiting:\nremote:      https://github.com/a/b/pull/new/x\nremote: ";
        assert_eq!(remote_lines(new_branch).count(), 4);
    }

    #[test]
    fn 操作的记录() {
        let mut output = Output::default();
        output.start("推送".into(), true, true);
        output.step(3);
        assert_eq!(output.shown().map(|op| op.ids.clone()), Some(vec![3]));
        output.finish();
        output.start("提交".into(), false, false);
        output.finish();
        // 一步都没开始的不留
        output.start("x".into(), false, false);
        output.finish();
        assert_eq!(output.recent.len(), 1);
        assert_eq!(output.last_push().map(|op| op.ids), Some(vec![3]));
    }
}
