//! 提交和钩子：钩子没通过时说清楚是钩子的事、给「查看输出」和「跳过钩子并提交」；把已暂存的
//! 改动并入之前的某个提交。
//!
//! 提交是一条 `git commit -F -`。钩子（pre-commit、commit-msg）在它里面跑，输出边做边显示在底部
//! 的「输出」里。提交失败时 git 的报错跟着主机的语言变，不按文字认
//! 是不是钩子：看钩子目录里有没有装着这两个钩子，有、又不是没设作者，就按钩子没通过报。
//!
//! 并入之前的提交：`git commit --fixup=<提交>` 接一次 `git rebase -i --autosquash`（清单由 git
//! 自己排，不用改）。所选提交之后有合并提交时重放不了，不让选。

use fr_core::i18n::tr;
use fr_core::tf;
use fr_core::write::{self, Write, WriteAsk};
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::{Notification, NotificationType};
use gpui_kit::component::radio::Radio;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::RepoView;
use super::impact::{Row as ImpactRow, Tone, rows_box};

/// 一次提交要做的事（提交失败后「跳过钩子并提交」照它再来一遍）。
#[derive(Clone)]
pub(super) struct Commit {
    /// 提交成功后接着推送
    pub(crate) push: bool,
    /// 修改上次提交
    pub(crate) amend: bool,
    /// 这一次不运行 pre-commit、commit-msg 钩子
    pub(crate) no_verify: bool,
    /// 交出去时提交说明框里的原文：成功后内容没变才清空
    pub(crate) sent: String,
    pub(crate) message: String,
    /// 点提交时列着、审过的暂存内容（[`fr_core::write::staged_digest`]）：kuaid 核对还是它才提交
    pub(crate) staged: String,
}

/// 「钩子未通过」那条通知的标识：同一时间只留一条。
struct HookNote;

/// 提交时会跑的钩子
const COMMIT_HOOKS: [&str; 2] = ["pre-commit", "commit-msg"];

/// 从最近多少个提交里选要并入的那个
const FIXUP_LISTED: usize = 60;

fn short(id: &str) -> &str {
    &id[..id.len().min(8)]
}

/// 并入之前的提交对话框里的一行。
#[derive(Clone)]
struct FixRow {
    id: String,
    subject: String,
    note: String,
    /// 待推送（当前分支有、上游还没有）
    unpushed: bool,
    /// 不能选的原因
    blocked: Option<&'static str>,
}

/// 「并入之前的提交」的对话框：选一个提交，下面写会怎样。
struct FixupPicker {
    repo: WeakEntity<RepoView>,
    rows: Vec<FixRow>,
    selected: Option<usize>,
    /// 已暂存了几个文件
    staged: usize,
    /// 打开选择器时的分支、HEAD 和暂存的内容：kuaid 动手前再核对一遍，不一样就不做
    expect: write::Expect,
}

impl FixupPicker {
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.selected.and_then(|ix| self.rows.get(ix)).cloned() else {
            return;
        };
        // 所选提交是不是这条历史上最早的那个（没有父提交）：变基要用 --root
        window.close_dialog(cx);
        let expect = self.expect.clone();
        self.repo
            .update(cx, |repo, cx| repo.run_fixup(row.id, expect, window, cx))
            .ok();
    }
}

impl Render for FixupPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list_height = (window.viewport_size().height - px(380.)).clamp(px(120.), px(300.));
        let theme = cx.theme();
        let (muted, border, warning, panel, active, hover) = (
            theme.muted_foreground,
            theme.border,
            theme.warning,
            theme.muted,
            theme.list_active,
            theme.list_hover,
        );
        let selected = self.selected;
        let rows: Vec<AnyElement> = self
            .rows
            .iter()
            .enumerate()
            .map(|(ix, row)| {
                let blocked = row.blocked;
                h_flex()
                    .id(("fixup-row", ix))
                    .h(px(30.))
                    .px_2()
                    .gap_2()
                    .when(ix > 0, |d| d.border_t_1().border_color(border))
                    .when(selected == Some(ix), |d| d.bg(active))
                    .when(selected != Some(ix) && blocked.is_none(), |d| {
                        d.hover(|s| s.bg(hover)).cursor_pointer()
                    })
                    .when(blocked.is_none(), |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            this.selected = Some(ix);
                            cx.notify();
                        }))
                    })
                    .child(
                        Radio::new(("fixup-pick", ix))
                            .checked(selected == Some(ix))
                            .disabled(blocked.is_some()),
                    )
                    .child(
                        div()
                            .w(px(64.))
                            .flex_none()
                            .font_family(fr_ui::fonts::mono())
                            .text_xs()
                            .text_color(muted)
                            .child(short(&row.id).to_string()),
                    )
                    .when(!row.unpushed && blocked.is_none(), |line| {
                        line.child(
                            div()
                                .flex_none()
                                .px(px(5.))
                                .rounded(px(4.))
                                .border_1()
                                .border_color(warning.opacity(0.5))
                                .text_xs()
                                .text_color(warning)
                                .child(tr("已推送")),
                        )
                    })
                    .child(
                        ui::clipped(("fixup-subject", ix), row.subject.clone())
                            .flex_1()
                            .text_sm()
                            .when(blocked.is_some(), |d| d.text_color(muted)),
                    )
                    .child(
                        ui::clipped(
                            ("fixup-note", ix),
                            match blocked {
                                Some(why) => why.to_string(),
                                None => row.note.clone(),
                            },
                        )
                        .flex_none()
                        .max_w(px(220.))
                        .text_xs()
                        .text_color(muted),
                    )
                    .into_any_element()
            })
            .collect();
        // 会怎样：所选提交和它之后的提交都要重新生成
        let mut impact = Vec::new();
        if let Some(ix) = selected {
            let rewritten = ix + 1;
            let pushed = self.rows[..=ix].iter().filter(|row| !row.unpushed).count();
            impact.push(ImpactRow::new(
                Tone::Plain,
                IconName::GitCommitHorizontal,
                "重新生成",
                tf!(
                    "从 {id} 起的 {rewritten} 个提交，不新增提交。",
                    id = short(&self.rows[ix].id),
                    rewritten
                ),
            ));
            if pushed > 0 {
                impact.push(ImpactRow::new(
                    Tone::Warn,
                    IconName::ArrowUp,
                    "已推送",
                    tf!("{pushed} 个提交 · 并入后须强制推送。", pushed),
                ));
            }
            impact.push(ImpactRow::new(
                Tone::Good,
                IconName::ArchiveRestore,
                "怎么找回",
                tr("可在完成通知中撤销，也可在侧栏「找回提交」中找回原位置。"),
            ));
        }
        v_flex()
            .gap_3()
            .child(div().text_sm().whitespace_normal().child(tf!(
                "将 {staged} 个文件的暂存改动并入所选提交。",
                staged = self.staged
            )))
            .child(
                div()
                    .id("fixup-list")
                    .max_h(list_height)
                    .overflow_y_scroll()
                    .rounded(px(ui::RADIUS))
                    .border_1()
                    .border_color(border)
                    .bg(panel.opacity(0.35))
                    .child(v_flex().children(rows)),
            )
            .when(!impact.is_empty(), |d| d.child(rows_box(&impact, cx)))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(muted)
                            .child(tr("未暂存的改动不受影响。")),
                    )
                    .child(
                        Button::new("fixup-cancel")
                            .label(tr("取消"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("fixup-ok")
                            .primary()
                            .label(tr("并入"))
                            .disabled(selected.is_none())
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

impl RepoView {
    /// 装着哪几个提交时会跑的钩子。读不到按没有算。
    pub(super) fn commit_hooks(&self, cx: &mut Context<Self>) -> Task<Vec<&'static str>> {
        self.hooks_present(&COMMIT_HOOKS, cx)
    }

    /// `names` 里的钩子哪几个装着（存在、能执行，按 `core.hooksPath`）。读不到按没有算。
    fn hooks_present(
        &self,
        names: &'static [&'static str],
        cx: &mut Context<Self>,
    ) -> Task<Vec<&'static str>> {
        let Some(channel) = self.channel.clone() else {
            return Task::ready(Vec::new());
        };
        let read = channel.repo_hooks(&self.entry.path, names);
        cx.background_spawn(async move {
            let present = read.await.unwrap_or_default();
            (names.iter().copied())
                .filter(|name| present.iter().any(|have| have == name))
                .collect()
        })
    }

    /// 推送没成：仓库里装着 pre-push 钩子、又不像是远程拒绝的，按钩子未通过报，给「查看输出」和
    /// 「跳过钩子并推送」；别的照常报错。`push` 是这次推送的参数，跳过钩子时带上 `--no-verify` 再推。
    pub(super) fn push_failed(
        &mut self,
        detail: String,
        push: write::Push,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !looks_like_hook(&detail) {
            return self.failure(tr("推送"), detail, window, cx);
        }
        let hooks = self.hooks_present(&["pre-push"], cx);
        // 推送失败时的分支、HEAD 和要推的本地分支指着哪：「跳过钩子并推送」时 kuaid 核对它们
        // 没变，推的还是钩子拦下的那些提交
        let mut expect = self.head_expect();
        expect.revs.extend(pushed_sources(&push).filter_map(|full| {
            let name = full.strip_prefix("refs/heads/")?;
            let tip = (self.refs.branches.iter()).find(|b| b.name == name)?;
            Some(write::Rev {
                rev: full.to_string(),
                id: Some(tip.target.clone()),
            })
        }));
        let branch = self
            .status
            .as_ref()
            .and_then(|status| status.branch.clone());
        // 这次推送的输出：现在就拿住，查钩子的时候可能又做了别的操作
        let open = self.output_opener(cx);
        cx.spawn_in(window, async move |this, cx| {
            let hooked = !hooks.await.is_empty();
            this.update_in(cx, |this, window, cx| {
                if !hooked {
                    return this.failure(tr("推送"), detail, window, cx);
                }
                let view = cx.entity().downgrade();
                let note = ui::actions_note(
                    NotificationType::Warning,
                    None,
                    tr("pre-push 钩子未通过，未推送。"),
                    move |_, _, cx| {
                        let me = cx.entity().downgrade();
                        let mut buttons = Vec::new();
                        if let Some(open) = open.clone() {
                            buttons.push(
                                Button::new("hook-output")
                                    .label(tr("查看输出"))
                                    .on_click(move |_, window, cx| open(window, cx)),
                            );
                        }
                        let (view, push) = (view.clone(), push.clone());
                        let (expect, branch) = (expect.clone(), branch.clone());
                        buttons.push(
                            Button::new("hook-skip-push")
                                .label(tr("跳过钩子并推送…"))
                                .on_click(move |_, window, cx| {
                                    me.update(cx, |note, cx| note.dismiss(window, cx)).ok();
                                    let (push, expect, branch) =
                                        (push.clone(), expect.clone(), branch.clone());
                                    view.update(cx, |this, cx| {
                                        this.confirm_skip_push_hook(
                                            push, expect, branch, window, cx,
                                        )
                                    })
                                    .ok();
                                }),
                        );
                        buttons
                    },
                )
                .id::<HookNote>();
                window.push_notification(note, cx);
            })
            .ok();
        })
        .detach();
    }

    fn confirm_skip_push_hook(
        &mut self,
        push: write::Push,
        expect: write::Expect,
        branch: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 照这次推送的参数写推的是什么：推别的分支、标签、删远程分支的都写明
        let what = push_summary(&push, branch.as_deref());
        let description = tf!(
            "仅本次跳过 pre-push 钩子（--no-verify），重新推送：{what}。",
            what
        );
        // 里面有删除远程分支的：按危险操作确认
        let deletes = (push.to.iter()).any(|to| to.refs.iter().any(|spec| spec.starts_with(':')));
        self.confirm_with(
            tr("跳过钩子并推送？"),
            description,
            tr("跳过钩子并推送"),
            deletes,
            window,
            cx,
            move |this, window, cx| {
                let push = write::Push {
                    no_verify: true,
                    ..push.clone()
                };
                // 通知开着时切了分支、HEAD 动了：kuaid 不推，不能把另一个分支跳过钩子推出去
                let ask = WriteAsk::new(&this.entry.path, Write::Push(push)).expect(expect.clone());
                this.run_write(tr("推送"), ask, window, cx, |this, _, window, cx| {
                    this.pushed(window, cx)
                });
            },
        );
    }

    /// 提交没成，仓库里装着钩子：按钩子未通过报。提交说明还在框里；钩子（格式化工具）可能已经改了
    /// 文件，提醒去看。「查看输出」看钩子说了什么，「跳过钩子并提交」确认后带 `--no-verify` 再提交。
    pub(super) fn hook_failed(
        &mut self,
        hooks: Vec<&'static str>,
        commit: Commit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let names = hooks.join(tr("、"));
        let text = tf!("{names} 钩子未通过，未提交。", names = &names);
        let open = self.output_opener(cx);
        let view = cx.entity().downgrade();
        let note = ui::actions_note(NotificationType::Warning, None, text, move |_, _, cx| {
            let me = cx.entity().downgrade();
            let mut buttons = Vec::new();
            if let Some(open) = open.clone() {
                buttons.push(
                    Button::new("hook-output")
                        .label(tr("查看输出"))
                        .on_click(move |_, window, cx| open(window, cx)),
                );
            }
            let (view, names, commit) = (view.clone(), names.clone(), commit.clone());
            buttons.push(
                Button::new("hook-skip")
                    .label(tr("跳过钩子并提交…"))
                    .on_click(move |_, window, cx| {
                        me.update(cx, |note, cx| note.dismiss(window, cx)).ok();
                        let (names, commit) = (names.clone(), commit.clone());
                        view.update(cx, |this, cx| {
                            this.confirm_skip_hooks(names, commit, window, cx)
                        })
                        .ok();
                    }),
            );
            buttons
        })
        .id::<HookNote>();
        window.push_notification(note, cx);
    }

    /// 跳过钩子要确认：说清只这一次。确认后照现在提交框里的说明、暂存区再提交一遍。
    fn confirm_skip_hooks(
        &mut self,
        names: String,
        commit: Commit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let description = tf!("仅本次提交跳过 {names} 钩子（--no-verify）。", names);
        self.confirm_plain(
            tr("跳过钩子并提交？"),
            description,
            tr("跳过钩子并提交"),
            window,
            cx,
            move |this, window, cx| this.commit_then(commit.push, true, window, cx),
        );
    }

    /// 「并入之前的提交…」：把已暂存的改动补进更早的某个提交。`preset` 是先选中的提交（提交的右键
    /// 菜单进来时）。
    pub(super) fn fixup_dialog(
        &mut self,
        preset: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(running) = &self.op {
            window.push_notification(
                Notification::warning(tf!("请等待「{running}」完成", running)),
                cx,
            );
            return;
        }
        if let Some(state) = self.in_progress {
            let text = tf!(
                "{name}尚未完成，请先完成或中止。",
                name = self.op_name(state)
            );
            window.push_notification(Notification::warning(text), cx);
            return;
        }
        let staged = self.status.as_ref().map_or(0, |s| {
            s.entries.iter().filter(|e| e.staged.is_some()).count()
        });
        if staged == 0 {
            let text = tr("无暂存改动。");
            window.push_notification(Notification::warning(text), cx);
            return;
        }
        let Some(channel) = self.channel.clone() else {
            return;
        };
        // 当前分支最近的几个提交（只顺着第一父），哪些推送过
        let ask = fr_core::repo::ImpactAsk {
            repo: self.entry.path.clone(),
            range: vec!["HEAD".into()],
            pushed: true,
            first_parent: true,
            limit: Some(FIXUP_LISTED),
            ..Default::default()
        };
        let read = channel.repo_impact(&ask);
        let expect = write::Expect {
            staged: (self.status.as_ref())
                .map(|status| write::staged_digest(status.head.as_deref(), status.entries.iter())),
            ..self.head_expect()
        };
        let view = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let rows = read.await.map(fix_rows).unwrap_or_default();
            cx.update(|window, cx| {
                if rows.is_empty() {
                    let text = tr("读取提交失败。");
                    window.push_notification(Notification::warning(text), cx);
                    return;
                }
                let selected = preset
                    .as_ref()
                    .and_then(|id| rows.iter().position(|row| row.id == *id))
                    .filter(|ix| rows[*ix].blocked.is_none());
                if preset.is_some() && selected.is_none() {
                    let text = tr("此提交不在当前分支最近的提交中，或其后有合并提交，无法并入。");
                    window.push_notification(Notification::warning(text), cx);
                    return;
                }
                let picker = cx.new(|_| FixupPicker {
                    repo: view.clone(),
                    rows,
                    selected,
                    staged,
                    expect,
                });
                window.open_dialog(cx, move |dialog, _, _| {
                    dialog
                        .title(tr("并入之前的提交"))
                        .w(px(720.))
                        .child(picker.clone())
                });
            })
            .ok();
        })
        .detach();
    }

    /// 并入：先做一个 fixup 提交，再让 git 按 `--autosquash` 把它并进去（kuaid 做；最早的提交没有父
    /// 提交时从头变基）。未暂存的改动由 `--autostash` 先收起来、做完放回。
    fn run_fixup(
        &mut self,
        id: String,
        expect: write::Expect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fixup = Write::Fixup(write::Fixup { target: id.clone() });
        let ask = WriteAsk::new(&self.entry.path, fixup).expect(expect);
        let point = self.undo_point().map(|point| point.soft());
        self.run_write(
            tr("并入之前的提交"),
            ask,
            window,
            cx,
            move |this, data, window, cx| {
                let text = tf!("已并入 {id}", id = short(&id));
                this.notify_written(text, point, data.as_ref(), window, cx);
            },
        );
    }
}

/// 推送失败的输出像不像是本机的钩子拦下的：远程拒绝（`[rejected]`、`[remote rejected]`）、连不上、
/// 没权限这些（git 自己说的 `fatal:`）不算。这几个词不随语言变。
/// 推送里要推的本地引用（`本地:远程` 的本地那一半；删除的没有）。
fn pushed_sources(push: &write::Push) -> impl Iterator<Item = &str> {
    (push.to.iter())
        .flat_map(|to| to.refs.iter())
        .map(|spec| spec.split_once(':').map_or(spec.as_str(), |(src, _)| src))
        .map(|src| src.trim_start_matches('+'))
        .filter(|src| !src.is_empty())
}

/// 一次推送推的是什么，给人看：每个远程一段，「main → origin」「删除 origin 的 x」「全部标签 → origin」。
/// 没写引用的是按 Git 配置推当前分支。
fn push_summary(push: &write::Push, branch: Option<&str>) -> String {
    let short = |r: &str| {
        let r = r.trim_start_matches('+');
        (r.strip_prefix("refs/heads/")
            .or_else(|| r.strip_prefix("refs/tags/")))
        .unwrap_or(r)
        .to_string()
    };
    let mut parts: Vec<String> = Vec::new();
    for to in &push.to {
        let remote = to.remote.as_str();
        if to.refs.is_empty() && !to.tags {
            parts.push(match branch {
                Some(branch) => tf!("{src} → {remote}", src = branch, remote),
                None => tf!("当前分支 → {remote}", remote),
            });
        }
        for spec in &to.refs {
            let (src, dst) = spec.split_once(':').unwrap_or((spec, spec));
            parts.push(match src.is_empty() {
                true => tf!("删除 {remote} 的 {name}", remote, name = short(dst)),
                false if short(src) == short(dst) => {
                    tf!("{src} → {remote}", src = short(src), remote)
                }
                false => tf!(
                    "{src} → {remote} 的 {name}",
                    src = short(src),
                    remote,
                    name = short(dst)
                ),
            });
        }
        if to.tags {
            parts.push(tf!("全部标签 → {remote}", remote));
        }
    }
    parts.join(tr("；"))
}

fn looks_like_hook(detail: &str) -> bool {
    let rejected = detail.contains("[rejected]") || detail.contains("[remote rejected]");
    let fatal = detail
        .lines()
        .any(|line| line.trim_start().starts_with("fatal:"));
    !rejected && !fatal
}

/// 候选的提交（新的在前）。遇到合并提交起，它和它之前的都不能选：并入要把所选提交之后的提交
/// 重放一遍，重放不了合并提交。推送过的数不清时都不标。
fn fix_rows(impact: fr_core::repo::Impact) -> Vec<FixRow> {
    let known = impact.pushed.is_some();
    let mut blocked = None;
    (impact.commits.into_iter())
        .map(|listed| {
            let commit = listed.commit;
            let parents = commit.parents.len();
            if parents > 1 && blocked.is_none() {
                blocked = Some(tr("无法并入：其后有合并提交"));
            }
            FixRow {
                unpushed: known && !listed.pushed,
                note: format!(
                    "{} · {}",
                    commit.author,
                    super::history::format_date(commit.time)
                ),
                blocked: match parents > 1 {
                    true => Some(tr("合并提交")),
                    false => blocked,
                },
                id: commit.id,
                subject: commit.subject,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{fix_rows, looks_like_hook, push_summary, pushed_sources};
    use fr_core::repo::{CommitRow, Impact, ImpactCommit};

    #[test]
    fn 跳过钩子的确认照推送参数写() {
        use fr_core::write::{Push, PushTo};
        let push = Push {
            to: vec![
                PushTo {
                    remote: "origin".into(),
                    refs: vec![
                        "refs/heads/feat:refs/heads/feat".into(),
                        ":refs/heads/old".into(),
                    ],
                    ..Default::default()
                },
                PushTo {
                    remote: "up".into(),
                    tags: true,
                    ..Default::default()
                },
            ],
            no_verify: false,
        };
        assert_eq!(
            push_summary(&push, Some("main")),
            "feat → origin；删除 origin 的 old；全部标签 → up"
        );
        assert_eq!(
            pushed_sources(&push).collect::<Vec<_>>(),
            ["refs/heads/feat"]
        );
        let plain = Push {
            to: vec![PushTo {
                remote: "origin".into(),
                ..Default::default()
            }],
            no_verify: false,
        };
        assert_eq!(push_summary(&plain, Some("main")), "main → origin");
    }

    #[test]
    fn 远程拒绝和连不上不算钩子拦下的() {
        assert!(looks_like_hook(
            "lint failed\nerror: failed to push some refs to 'origin'"
        ));
        assert!(!looks_like_hook(
            " ! [rejected]        main -> main (non-fast-forward)\nerror: failed to push some refs"
        ));
        assert!(!looks_like_hook(
            " ! [remote rejected] main -> main (pre-receive hook declined)"
        ));
        assert!(!looks_like_hook(
            "fatal: unable to access 'https://h/': Could not resolve host: h"
        ));
    }

    #[test]
    fn 合并提交和它之前的不能选() {
        let commit = |id: &str, parents: &[&str], subject: &str, pushed: bool| ImpactCommit {
            commit: CommitRow {
                id: id.into(),
                parents: parents.iter().map(|p| p.to_string()).collect(),
                author: "Alice".into(),
                time: 1_700_000_000,
                subject: subject.into(),
                ..Default::default()
            },
            pushed,
        };
        let impact = |pushed: Option<usize>| Impact {
            total: 3,
            pushed,
            commits: vec![
                commit("c3", &["b2"], "最新的", false),
                commit("b2", &["a1", "x9"], "合并 x", true),
                commit("a1", &[], "最早的", true),
            ],
        };
        let rows = fix_rows(impact(Some(2)));
        assert_eq!(rows.len(), 3);
        assert!(rows[0].blocked.is_none() && rows[0].unpushed);
        assert_eq!(rows[1].blocked, Some("合并提交"));
        assert_eq!(rows[2].blocked, Some("无法并入：其后有合并提交"));
        assert!(!rows[2].unpushed);
        assert_eq!(rows[2].subject, "最早的");
        // 推送过的数不清：都不标
        assert!(fix_rows(impact(None)).iter().all(|row| !row.unpushed));
    }
}
