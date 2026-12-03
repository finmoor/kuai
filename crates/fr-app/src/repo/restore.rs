//! 把单个文件改回某个版本：提交详情（改动的文件、全部文件）和文件历史里，文件的右键菜单有
//! 「恢复到此提交中的版本…」「恢复到此提交之前的版本…」。后一项只把这个提交对该文件的改动退回去：
//! 一个提交改了十个文件、其中一个改坏了，就用它。
//!
//! 只改写工作区里的这一个文件（`git restore --source=<提交> --worktree`），不暂存、不提交，结果在
//! 「本地修改」里看。覆盖之前存一份（和丢弃同一套，见 `discard.rs`），通知里可以撤销。

use fr_core::i18n::tr;
use fr_core::tf;
use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

use super::RepoView;
use super::impact::{Impact, Row, Tone};
use super::ops::{Step, args};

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
        let repo = self.entry.path.clone();
        let rev = match before {
            true => format!("{commit}^"),
            false => commit.clone(),
        };
        // 目标版本是哪个提交（之前的版本要写出父提交）、里面有没有这个文件
        let resolve = channel.git(&repo, args(&["rev-parse", "-q", "--verify", &rev]));
        let shallow = channel.git(&repo, args(&["rev-parse", "--is-shallow-repository"]));
        let subject = channel.git(&repo, args(&["log", "-1", "--format=%s", &commit, "--"]));
        cx.spawn_in(window, async move |this, cx| {
            let (resolve, shallow, subject) = futures::join!(resolve, shallow, subject);
            let subject = subject
                .ok()
                .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
                .unwrap_or_default();
            let found = find_version(&channel, &repo, &path, &commit, before, resolve, shallow);
            let (target, exists, renamed_from) = match found.await {
                Ok(found) => found,
                Err(err) => {
                    this.update_in(cx, |_, window, cx| {
                        let text = tf!("无法确定目标版本里有没有此文件，未恢复：{err}", err);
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
                    subject,
                    target,
                    exists,
                    renamed_from,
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
        let name = crate::settings::base_name(&path).to_string();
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
                let restore = |source: String, path: &str| {
                    Step::local(args(&["restore", &source, "--worktree", "--", path]))
                };
                let mut steps = match (exists, before) {
                    (true, true) => vec![restore(format!("--source={commit}^"), &path)],
                    (true, false) => vec![restore(format!("--source={commit}"), &path)],
                    (false, _) => vec![
                        Step::local(fr_core::workfile::remove_args(
                            &path,
                            tr("路径不在工作区内，未删除。"),
                        ))
                        .shown(format!("rm {}", fr_core::git::sh_quote(&path))),
                    ],
                };
                // 改名而来的：原路径也恢复成改名前的样子
                let mut files = vec![path.clone()];
                if let Some(old) = &renamed_from {
                    steps.push(restore(format!("--source={commit}^"), old));
                    files.push(old.clone());
                }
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
                let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    this.run_with_undo(
                        tr("恢复文件"),
                        files.clone(),
                        steps.clone(),
                        done.clone(),
                        Some(path.clone()),
                        window,
                        cx,
                    );
                };
                match guard.clone() {
                    Some(guard) => {
                        let changed = tr("文件在确认期间已修改，未恢复。请核对后重试。");
                        this.verify_content_then(guard, changed, window, cx, run)
                    }
                    None => run(this, window, cx),
                }
            },
        );
    }
}

/// 目标版本里有没有这个文件。返回（目标提交，有没有，改名前的路径）：读取失败是 Err，不能当成「没有」
/// 而删文件。「之前的版本」里没有、而这个提交是从别的路径改名过来的，要连原路径一起恢复。
async fn find_version(
    channel: &fr_channel::Channel,
    repo: &str,
    path: &str,
    commit: &str,
    before: bool,
    resolve: anyhow::Result<fr_channel::GitOutput>,
    shallow: anyhow::Result<fr_channel::GitOutput>,
) -> Result<(Option<String>, bool, Option<String>), String> {
    let resolve = resolve.map_err(|err| format!("{err:#}"))?;
    let target = match resolve.code {
        Some(0) => Some(String::from_utf8_lossy(&resolve.stdout).trim().to_string()),
        // `-q --verify` 找不到时安静地退出 1：提交没有父提交
        Some(1) if before => None,
        _ => return Err(resolve.stderr.trim().to_string()),
    };
    let Some(id) = target.clone() else {
        // 浅克隆里边界提交的父提交取不到，和没有父提交看起来一样
        let shallow = shallow
            .ok()
            .is_some_and(|out| String::from_utf8_lossy(&out.stdout).trim() == "true");
        return match shallow {
            true => Err(tr("浅克隆，取不到父提交。").to_string()),
            false => Ok((None, false, None)),
        };
    };
    let listed = channel
        .git(
            repo,
            args(&["ls-tree", "-r", "--name-only", "-z", &id, "--", path]),
        )
        .await
        .map_err(|err| format!("{err:#}"))?;
    if !listed.success() {
        return Err(listed.stderr.trim().to_string());
    }
    let exists = listed
        .stdout
        .split(|b| *b == 0)
        .any(|name| name == path.as_bytes());
    if exists || !before {
        return Ok((target, exists, None));
    }
    let diff = channel
        .git(
            repo,
            args(&["diff-tree", "-r", "-M", "--name-status", "-z", &id, commit]),
        )
        .await
        .map_err(|err| format!("{err:#}"))?;
    if !diff.success() {
        return Err(diff.stderr.trim().to_string());
    }
    Ok((target, false, renamed_from(&diff.stdout, path)))
}

/// `diff-tree --name-status -z` 的输出里，`path` 是从哪个路径改名来的。
fn renamed_from(out: &[u8], path: &str) -> Option<String> {
    let mut fields = out.split(|b| *b == 0).map(String::from_utf8_lossy);
    while let Some(status) = fields.next() {
        if status.starts_with('R') {
            let (old, new) = (fields.next()?, fields.next()?);
            if new == path {
                return Some(old.into_owned());
            }
        } else if status.starts_with('C') {
            fields.next();
            fields.next();
        } else if !status.is_empty() {
            fields.next();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::renamed_from;

    #[test]
    fn 从差异里找改名前的路径() {
        let out = b"M\0a.txt\0R100\0old name.txt\0d/new.txt\0D\0gone.txt\0";
        assert_eq!(
            renamed_from(out, "d/new.txt").as_deref(),
            Some("old name.txt")
        );
        assert_eq!(renamed_from(out, "a.txt"), None);
        assert_eq!(renamed_from(out, "gone.txt"), None);
    }
}
