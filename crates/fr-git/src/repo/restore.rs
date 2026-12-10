//! 把单个文件改回某个版本：提交详情（改动的文件、全部文件）和文件历史里，文件的右键菜单有
//! 「恢复到此提交中的版本…」「恢复到此提交之前的版本…」。后一项只把这个提交对该文件的改动退回去：
//! 一个提交改了十个文件、其中一个改坏了，就用它。
//!
//! 只改写工作区里的这一个文件（`git restore --source=<提交> --worktree`），不暂存、不提交，结果在
//! 「本地修改」里看。覆盖之前存一份（和丢弃同一套，见 `discard.rs`），通知里可以撤销。

use fr_core::i18n::tr;
use fr_core::tf;
use fr_core::write::{self, Write, WriteAsk};
use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

use super::RepoView;
use super::impact::{Impact, Row, Tone};

fn short(id: &str) -> &str {
    &id[..id.len().min(8)]
}

/// 文件菜单里的两项。`commit` 是正在看的那个提交。
pub(super) fn restore_items(
    menu: PopupMenu,
    view: &WeakEntity<RepoView>,
    path: &str,
    commit: &str,
) -> PopupMenu {
    let item = |label: &'static str, before: bool| {
        let (view, path, commit) = (view.clone(), path.to_string(), commit.to_string());
        PopupMenuItem::new(label).on_click(move |_, window, cx| {
            let (path, commit) = (path.clone(), commit.clone());
            view.update(cx, |this, cx| {
                this.restore_file_dialog(path, commit, before, window, cx)
            })
            .ok();
        })
    };
    menu.item(item(tr("恢复到此提交中的版本…"), false))
        .item(item(tr("恢复到此提交之前的版本…"), true))
}

impl RepoView {
    /// 确认后把 `path` 恢复成 `commit` 里的样子（`before` 为真是它的第一个父提交里的样子）。
    pub(super) fn restore_file_dialog(
        &mut self,
        path: String,
        commit: String,
        before: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(channel) = self.channel.clone() else {
            return;
        };
        // 目标版本是哪个提交（之前的版本要写出父提交）、里面有没有这个文件。读不出来不能当成「没有」
        // 而删文件
        let ask = fr_core::repo::VersionAsk {
            repo: self.entry.path.clone(),
            path: path.clone(),
            commit: commit.clone(),
            before,
        };
        let read = channel.repo_file_version(&ask);
        cx.spawn_in(window, async move |this, cx| {
            let found = match read.await {
                Ok(found) => found,
                Err(err) => {
                    this.update_in(cx, |_, window, cx| {
                        let text = tf!(
                            "无法确定目标版本里有没有此文件，未恢复：{err}",
                            err = format!("{err:#}")
                        );
                        window.push_notification(Notification::error(text).autohide(false), cx);
                    })
                    .ok();
                    return;
                }
            };
            this.update_in(cx, |this, window, cx| {
                this.confirm_restore(
                    path,
                    commit,
                    found.subject,
                    found.target,
                    found.exists,
                    found.renamed_from,
                    before,
                    window,
                    cx,
                )
            })
            .ok();
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn confirm_restore(
        &mut self,
        path: String,
        commit: String,
        subject: String,
        target: Option<String>,
        exists: bool,
        renamed_from: Option<String>,
        before: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = fr_ui::settings::base_name(&path).to_string();
        // 工作区里这个文件现在有没有没提交的改动、在不在
        let entry = self
            .status
            .as_ref()
            .and_then(|status| status.entries.iter().find(|entry| entry.path == path));
        let dirty = entry.is_some();
        let version = match (before, &target) {
            (false, _) => tf!(
                "{id}「{subject}」",
                id = short(&commit),
                subject = subject.as_str()
            ),
            (true, Some(parent)) => tf!(
                "{id}「{subject}」之前（{parent}）",
                id = short(&commit),
                subject = subject.as_str(),
                parent = short(parent)
            ),
            (true, None) => tf!(
                "{id}「{subject}」之前（首个提交前无文件）",
                id = short(&commit),
                subject = subject.as_str()
            ),
        };
        let mut rows = vec![
            Row::new(Tone::Plain, IconName::File, "文件", path.clone()),
            Row::new(Tone::Plain, IconName::GitCommitHorizontal, "版本", version),
        ];
        if let Some(old) = &renamed_from {
            rows.push(Row::new(
                Tone::Warn,
                IconName::CircleMinus,
                "结果",
                tf!(
                    "此提交将其从 {old} 改名而来：删除当前路径，并恢复 {old}。",
                    old = old.as_str()
                ),
            ));
        } else if !exists {
            rows.push(Row::new(
                Tone::Warn,
                IconName::CircleMinus,
                "结果",
                tr("目标版本无此文件，将从工作区删除。"),
            ));
        }
        if dirty {
            rows.push(Row::new(
                Tone::Warn,
                IconName::TriangleAlert,
                "未提交的改动",
                tr("将被覆盖，可在通知中撤销。"),
            ));
        }
        let impact = Impact {
            description: tr("仅改写工作区中的此文件，不暂存、不提交。结果见「本地修改」。").into(),
            rows,
        };
        let title = tf!("恢复 {name}？", name = name.as_str());
        // 确认框开着时文件又被改了就不覆盖：照确认时的内容再核对一遍
        let mut touched = vec![path.clone()];
        touched.extend(renamed_from.clone());
        let guard = self.guard_content(touched, Vec::new(), cx);
        self.confirm_impact(
            title,
            impact,
            tr("恢复"),
            false,
            window,
            cx,
            move |this, window, cx| {
                let (path, commit, name) = (path.clone(), commit.clone(), name.clone());
                let restore = write::FileRestore {
                    path: path.clone(),
                    commit: commit.clone(),
                    before,
                    exists,
                    renamed_from: renamed_from.clone(),
                };
                let done = match before {
                    false => tf!(
                        "已将 {name} 恢复为 {id} 中的版本",
                        name = name.as_str(),
                        id = short(&commit)
                    ),
                    true => tf!(
                        "已将 {name} 恢复为 {id} 之前的版本",
                        name = name.as_str(),
                        id = short(&commit)
                    ),
                };
                let run = move |this: &mut Self,
                                expect: write::Expect,
                                window: &mut Window,
                                cx: &mut Context<Self>| {
                    let restore = Write::FileRestore(restore);
                    let ask = WriteAsk::new(&this.entry.path, restore).expect(expect);
                    this.write_with_undo(tr("恢复文件"), ask, done, Some(path), window, cx);
                };
                match guard.clone() {
                    Some(guard) => this.with_content(guard, window, cx, run),
                    None => run(this, write::Expect::default(), window, cx),
                }
            },
        );
    }
}
