//! 做完当场能退：改写历史的操作（变基、整理提交、重置、修改提交、合并、拉取、并入之前的提交、
//! 按提交应用补丁）成功的通知里带「撤销」，回到操作前的位置；合并前预判会不会冲突；解决错了的
//! 冲突恢复成冲突状态重来。
//!
//! 撤销是 `git reset --keep <操作前的提交>`：只挪分支和暂存区，工作区里没提交的改动留着；有改动
//! 会被盖掉时 git 自己拒绝。点的时候先核对分支还停在操作后的位置（之后又提交、又切了分支就不做）。
//! 通知收掉以后去侧栏的「找回提交」，和原来一样。

use fr_core::i18n::tr;
use fr_core::tf;
use fr_core::write::{self, Write, WriteAsk};
use fr_ui::ui;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::notification::{Notification, NotificationType};
use gpui_kit::*;

use super::RepoView;

/// 操作前的位置。
#[derive(Clone, Debug)]
pub(super) struct UndoPoint {
    /// 在哪个分支上；分离的 HEAD 是 None
    pub(crate) branch: Option<String>,
    /// 操作前 HEAD 指向的提交
    pub(crate) before: String,
    /// 撤销时改动留在暂存区（`reset --soft`）：修改上次提交、并入之前的提交这类把暂存的改动写进
    /// 了提交的，撤销以后改动要还在。别的用 `--keep`
    pub(crate) soft: bool,
    /// 跟着一起动了的别的分支（整理提交时「一并移动」的）：（完整引用名，操作前指着的提交）
    pub(crate) refs: Vec<(String, String)>,
}

impl UndoPoint {
    pub(super) fn soft(self) -> Self {
        Self { soft: true, ..self }
    }

    pub(super) fn with_refs(self, refs: Vec<(String, String)>) -> Self {
        Self { refs, ..self }
    }
}

/// 「可撤销」的那条通知的标识：同一时间只留一条，推送以后收掉（已经推出去的不提供撤销）。
pub(super) struct UndoNote;

fn short(id: &str) -> &str {
    &id[..id.len().min(8)]
}

impl RepoView {
    /// 记下现在的位置（按读到的状态）：操作做完后交给 [`Self::notify_written`]。还没有提交时没有。
    pub(super) fn undo_point(&self) -> Option<UndoPoint> {
        let status = self.status.as_ref()?;
        Some(UndoPoint {
            branch: status.branch.clone(),
            before: status.head.clone()?,
            soft: false,
            refs: Vec::new(),
        })
    }

    /// 变基停在一半时的「操作前」：变基开始前的 HEAD 和那条分支（变基期间 HEAD 是分离的）。
    pub(super) fn rebase_undo_point(&self) -> Option<UndoPoint> {
        let paused = self.rebase.as_ref()?;
        let refs = paused
            .moved
            .iter()
            .filter(|(name, _)| Some(name) != paused.branch.as_ref())
            .cloned()
            .collect();
        Some(UndoPoint {
            branch: paused
                .branch
                .as_ref()
                .and_then(|name| name.strip_prefix("refs/heads/"))
                .map(str::to_string),
            before: paused.orig_head.clone()?,
            soft: false,
            refs,
        })
    }

    /// 写操作成功的通知，带「撤销」。`point` 是操作前的位置；`data` 是 kuaid 回的结果：`head` 是做完时
    /// 的 HEAD（在锁里读的，别的窗口的提交混不进来），`refs` 是一并动了的分支现在在哪。位置没变（什么都
    /// 没改）、没记到的不提示：只为说「做完了」不弹。
    pub(super) fn notify_written(
        &mut self,
        text: impl Into<SharedString>,
        point: Option<UndoPoint>,
        data: Option<&serde_json::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text: SharedString = text.into();
        let Some(point) = point else {
            return;
        };
        let after = data.and_then(|data| data["head"].as_str());
        let Some(after) = after.filter(|after| !after.is_empty() && *after != point.before) else {
            return;
        };
        let after = after.to_string();
        // （引用名，操作前，现在）：一并动了的分支只留真的动了的，撤销时核对还在这里才退回去
        let now: Vec<(String, String)> = data
            .and_then(|data| serde_json::from_value(data["refs"].clone()).ok())
            .unwrap_or_default();
        let moved: Vec<(String, String, String)> = (point.refs.iter())
            .filter_map(|(name, before)| {
                let (_, current) = now.iter().find(|(refname, _)| refname == name)?;
                (current != before).then(|| (name.clone(), before.clone(), current.clone()))
            })
            .collect();
        let view = cx.entity().downgrade();
        let note = ui::action_note(NotificationType::Success, text, move |_, _, cx| {
            let (view, me) = (view.clone(), cx.entity().downgrade());
            let (point, after, moved) = (point.clone(), after.clone(), moved.clone());
            Button::new("undo-op")
                .label(tr("撤销"))
                .tooltip(match point.soft {
                    true => tf!(
                        "恢复至 {id}；提交的改动恢复到暂存区",
                        id = short(&point.before)
                    ),
                    false => {
                        tf!("恢复至 {id}；保留未提交的改动", id = short(&point.before))
                    }
                })
                .on_click(move |_, window, cx| {
                    me.update(cx, |note, cx| note.dismiss(window, cx)).ok();
                    let (point, after, moved) = (point.clone(), after.clone(), moved.clone());
                    view.update(cx, |this, cx| this.undo_to(point, after, moved, window, cx))
                        .ok();
                })
        })
        .id::<UndoNote>();
        window.push_notification(note, cx);
    }

    /// 撤销：分支还停在操作后的位置（`after`）才做，回到 `point`。`moved` 是跟着动了的别的分支
    /// （引用名，操作前，操作后），也还在操作后的位置才一起退回去。
    fn undo_to(
        &mut self,
        point: UndoPoint,
        after: String,
        moved: Vec<(String, String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self.in_progress {
            let text = tf!(
                "{name}尚未完成，请先完成或中止。",
                name = self.op_name(state)
            );
            window.push_notification(Notification::warning(text), cx);
            return;
        }
        // kuaid 在锁里核对分支、位置还是操作后的样子，一并动了的分支也还在操作后的位置，才退回去
        let reset = write::Reset {
            target: point.before.clone(),
            mode: match point.soft {
                true => write::ResetMode::Soft,
                false => write::ResetMode::Keep,
            },
            refs: moved,
        };
        let expect = write::Expect {
            head: Some(write::Head {
                branch: point.branch.as_ref().map(|b| format!("refs/heads/{b}")),
                id: Some(after),
            }),
            idle: true,
            ..Default::default()
        };
        let ask = WriteAsk::new(&self.entry.path, Write::Reset(reset)).expect(expect);
        self.run_write(tr("撤销"), ask, window, cx, |_, _, _, _| {});
    }

    /// 读有哪些文件是解决过冲突的（暂存区里还记着冲突时的三份，能恢复成冲突状态）。只在合并、
    /// 变基这些停在一半时读；刷新时调。
    pub(super) fn read_resolved(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.channel.clone().filter(|_| self.in_progress.is_some()) else {
            self.resolved.clear();
            self.resolved_task = None;
            return;
        };
        let read = channel.repo_conflict_resolved(&self.entry.path);
        self.resolved_task = Some(cx.spawn(async move |this, cx| {
            let files: std::collections::HashSet<String> = (read.await)
                .map(|files| files.into_iter().collect())
                .unwrap_or_default();
            this.update(cx, |this, cx| {
                if this.resolved != files {
                    this.resolved = files;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// 这个文件的冲突解决过、还能恢复成冲突状态重来。
    pub(super) fn can_redo_conflict(&self, path: &str) -> bool {
        self.in_progress.is_some() && self.resolved.contains(path)
    }

    /// 「重新解决冲突…」：确认后把文件恢复成冲突状态（带冲突标记），刚才解决的结果不要了。
    pub(super) fn redo_conflict(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = fr_ui::settings::base_name(&path).to_string();
        let description = tf!(
            "{path} 将恢复冲突标记，并丢弃解决结果。",
            path = path.as_str()
        );
        // 丢的是确认框打开时的解决结果：确认期间又改了这个文件（终端里补写、暂存）就不做
        let guard = self.guard_content(vec![path.clone()], Vec::new(), cx);
        self.confirm(
            tf!("重新解决 {name} 的冲突？", name),
            description,
            tr("恢复为冲突状态"),
            window,
            cx,
            move |this, window, cx| {
                let path = path.clone();
                let Some(guard) = guard.clone() else {
                    return;
                };
                this.with_content(guard, window, cx, move |this, expect, window, cx| {
                    let reopen = Write::ConflictReopen(write::ConflictFile { path: path.clone() });
                    let ask = WriteAsk::new(&this.entry.path, reopen).expect(expect);
                    this.run_write(
                        tr("重新解决冲突"),
                        ask,
                        window,
                        cx,
                        move |this, _, _, cx| {
                            this.show_changes(cx);
                            this.select_change(&path, cx);
                        },
                    );
                });
            },
        );
    }

    /// 合并前预判：把 `rev` 合进当前 HEAD 会不会冲突，冲突在哪几个文件。在对象库里试合一遍，不碰
    /// 工作区和暂存区。返回 None 是不知道（主机上的 git 低于 2.38、命令出错）。
    pub(super) fn predict_merge(
        &self,
        rev: String,
        cx: &mut Context<Self>,
    ) -> Task<Option<Vec<String>>> {
        let Some(channel) = self.channel.clone() else {
            return Task::ready(None);
        };
        let read = channel.repo_merge_preview(&self.entry.path, &rev);
        cx.background_spawn(async move { read.await.ok().flatten() })
    }
}

/// 预判的结果写成确认框里的一句话。
pub(super) fn predict_text(conflicts: &[String]) -> String {
    const SHOWN: usize = 3;
    if conflicts.is_empty() {
        return tr("预计无冲突。").to_string();
    }
    let mut names: Vec<&str> = conflicts.iter().take(SHOWN).map(String::as_str).collect();
    let more = conflicts.len().saturating_sub(SHOWN);
    let rest = tf!("等 {n} 个", n = conflicts.len());
    if more > 0 {
        names.push(&rest);
    }
    tf!(
        "预计 {n} 个文件有冲突：{names}。合并将暂停，在「本地修改」中解决后继续。",
        n = conflicts.len(),
        names = names.join(tr("、"))
    )
}

#[cfg(test)]
mod tests {
    use super::predict_text;

    #[test]
    fn 预判写成一句话() {
        assert_eq!(predict_text(&[]), "预计无冲突。");
        let two = ["a.rs".to_string(), "b.rs".to_string()];
        assert!(predict_text(&two).contains("预计 2 个文件有冲突：a.rs、b.rs。"));
        let five: Vec<String> = (1..=5).map(|n| format!("f{n}")).collect();
        assert!(predict_text(&five).contains("f1、f2、f3、等 5 个。"));
    }
}
