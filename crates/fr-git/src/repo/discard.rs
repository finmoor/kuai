//! 丢弃改动可以撤销：丢弃之前先把要动的文件各存一份进对象库（kuaid 做，见它的 `write/snap.rs`），
//! 丢弃以后通知里有「撤销」，本地修改里按 Ctrl+Z 也行；撤销前核对文件还是丢弃后的样子，期间又被改过
//! 的不放回。
//!
//! 有了撤销，确认框里可以勾「不再询问」（设置 → Git 里能改回来）。

use fr_core::i18n::tr;
use fr_core::tf;
use fr_core::write::{Overwritten, UndoOverwrite, Write, WriteAsk};
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::notification::NotificationType;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::RepoView;

/// 上一次丢弃（或者别的覆盖了工作区文件的操作：恢复文件、应用补丁）：撤销用。
#[derive(Clone)]
pub(super) struct Discarded {
    /// 做的是什么（「丢弃」「恢复文件」「应用补丁」），撤销的提示里用
    label: &'static str,
    record: Overwritten,
}

/// 「已丢弃」那条通知的标识：同一时间只留一条（撤销的总是最近一次）。
struct DiscardNote;

impl RepoView {
    /// 丢弃之前问一下；设置里关了「丢弃改动前确认」（确认框里勾过「不再询问」）就直接做。
    /// 回车不执行，要点红色的按钮。
    pub(super) fn confirm_discard(
        &mut self,
        title: impl Into<SharedString>,
        description: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if !self.app.read(cx).settings.confirm_discard {
            action(self, window, cx);
            return;
        }
        let (title, description) = (title.into(), description.into());
        let view = cx.entity().downgrade();
        let action = std::rc::Rc::new(action);
        let app = self.app.clone();
        let quiet = std::rc::Rc::new(std::cell::Cell::new(false));
        fr_ui::ui::cancel_pending_tip(window, cx);
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (view, action, app, quiet) =
                (view.clone(), action.clone(), app.clone(), quiet.clone());
            let checked = quiet.clone();
            let run = move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                window.close_dialog(cx);
                if quiet.get() {
                    app.update(cx, |app, cx| {
                        app.update_settings(cx, |s| s.confirm_discard = false)
                    });
                }
                view.update(cx, |this, cx| action(this, window, cx)).ok();
            };
            alert
                .title(title.clone())
                .description(description.clone())
                // 破坏性的操作按回车不执行
                .on_ok(|_, _, _| false)
                .footer(
                    DialogFooter::new()
                        .child(
                            h_flex().flex_1().child(
                                Checkbox::new("discard-quiet")
                                    .label(tr("不再询问"))
                                    .tooltip(tr(
                                        "可在通知中撤销，在「设置 → 常规 → Git」中恢复确认。",
                                    ))
                                    .checked(checked.get())
                                    .on_click(move |on, window, _| {
                                        checked.set(*on);
                                        window.refresh();
                                    }),
                            ),
                        )
                        .child(
                            Button::new("cancel")
                                .secondary()
                                .label(tr("取消"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("ok")
                                .label(tr("丢弃"))
                                .with_variant(ButtonVariant::Danger)
                                .on_click(run),
                        ),
                )
        });
    }

    /// 丢弃这类会覆盖工作区文件的写：kuaid 先存一份再做，做完弹「已丢弃 … 撤销」，`done` 是那句话；
    /// `look` 给了一个路径时，通知里多一个「查看改动」。
    pub(super) fn write_with_undo(
        &mut self,
        label: &'static str,
        ask: WriteAsk,
        done: String,
        look: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on_done: super::ops::OnWritten = Box::new(move |this, result, window, cx| {
            let (data, partial) = match result {
                Ok(data) => (data, false),
                // 做了一半没成：照常报错；已改的文件 kuaid 存过，照样能撤销
                Err(text) => {
                    this.failure(label, text, window, cx);
                    (this.partial.take(), true)
                }
            };
            let record = (data
                .and_then(|mut data| data.get_mut("overwritten").map(std::mem::take)))
            .and_then(|record| serde_json::from_value::<Overwritten>(record).ok());
            if let Some(record) = record {
                let done = match partial {
                    true => tf!("{label}未全部完成，已改动的文件可以撤销。", label),
                    false => done,
                };
                this.overwritten(label, record, done, look, partial, window, cx);
            }
        });
        self.run_write_with(label, ask, window, cx, on_done);
    }

    /// 覆盖做完了（`partial`：做了一半）：记下撤销用的，弹带「撤销」的通知。
    #[allow(clippy::too_many_arguments)]
    fn overwritten(
        &mut self,
        label: &'static str,
        record: Overwritten,
        done: String,
        look: Option<String>,
        partial: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 符号链接、可执行位 kuaid 都存了（旧版 kuaid 存不了链接）；剩下目录这类放不回去的
        let lost = record.lost();
        let unmerge = record.unmerge;
        self.discarded = Some(Discarded { label, record });
        let text = match (unmerge, lost) {
            _ if partial => done.clone(),
            (true, _) => tf!("{done}，部分文件有冲突。", done = done.as_str()),
            (false, 0) => done.clone(),
            (false, lost) => tf!(
                "{done}（{lost} 个文件无法撤销）",
                done = done.as_str(),
                lost
            ),
        };
        if unmerge {
            self.show_changes(cx);
        }
        let view = cx.entity().downgrade();
        let kind = match unmerge || partial {
            true => NotificationType::Warning,
            false => NotificationType::Success,
        };
        let note = fr_ui::ui::actions_note(kind, None, text, move |_, _, cx| {
            let (undo_view, me) = (view.clone(), cx.entity().downgrade());
            let undo = Button::new("undo-discard")
                .secondary()
                .small()
                .label(tr("撤销"))
                .tooltip(tf!("撤销「{label}」（Ctrl+Z）", label))
                .on_click(move |_, window, cx| {
                    undo_view
                        .update(cx, |this, cx| this.undo_discard(window, cx))
                        .ok();
                    me.update(cx, |note, cx| note.dismiss(window, cx)).ok();
                });
            let Some(path) = look.clone() else {
                return vec![undo];
            };
            // 看完还可以回来撤销：这条通知不收
            let look_view = view.clone();
            let look = Button::new("look-change")
                .secondary()
                .small()
                .label(tr("查看改动"))
                .on_click(move |_, _, cx| {
                    look_view
                        .update(cx, |this, cx| {
                            this.show_changes(cx);
                            this.select_change(&path, cx);
                            cx.notify();
                        })
                        .ok();
                });
            vec![undo, look]
        })
        .id::<DiscardNote>();
        window.push_notification(note, cx);
    }

    /// 撤销上一次丢弃（通知里的「撤销」、本地修改里的 Ctrl+Z）：交给 kuaid，丢弃后又被改过的文件
    /// 不放回，工作区和暂存区有一处对不上就一样都不动。做成了才用掉撤销记录和通知：没派发出去
    /// （仓库忙）、核对没过（文件后来改过）、出错的都留着，处理好了还能再点。
    pub(super) fn undo_discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(discarded) = &self.discarded else {
            return;
        };
        let (label, record) = (discarded.label, discarded.record.clone());
        let undo = Write::UndoOverwrite(UndoOverwrite {
            record: record.clone(),
        });
        let ask = WriteAsk::new(&self.entry.path, undo);
        let name = tf!("撤销{label}", label);
        self.run_write_with(
            name.clone(),
            ask,
            window,
            cx,
            Box::new(move |this, result, window, cx| match result {
                Ok(_) => {
                    // 期间又丢弃了一次的，那条新记录留着
                    if this.discarded.as_ref().is_some_and(|d| d.record == record) {
                        this.discarded = None;
                        window.remove_notification::<DiscardNote>(cx);
                    }
                }
                Err(text) => this.failure(&name, text, window, cx),
            }),
        );
    }
}
