//! 右键菜单，以及从菜单里发起的操作：合并、变基、挑拣、还原、重置、标签、分支改名、
//! 删除远程分支、解决冲突时取哪一边。
//!
//! 菜单在点右键时才构建；构建函数里只带要用到的名字和哈希，点了菜单项再回到 [`RepoView`] 上执行。

use fr_core::i18n::{tr, tr_key};
use fr_core::state::InProgress;
use fr_core::status::{Entry, Kind};
use fr_core::tf;
use fr_core::write::{self, Write, WriteAsk};
use fr_ui::settings::RepoEntry;
use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

use super::changes::Area;
use super::compare::End;
use super::dialogs::{Ask, Hint, ref_name_error};
use super::history::Scope;
use super::impact::{Impact, Listed, Row, Tone, find_row, list_commits};
use super::sidebar::SideItem;
use super::sidebar::SideSection;
use super::{RepoEvent, RepoView};

/// 合并的一种做法。
struct MergeMode {
    label: &'static str,
    detail: &'static str,
    mode: Option<write::MergeMode>,
}

/// 合并对话框里可以选的做法，第一种是默认的。
const MERGE_MODES: [MergeMode; 4] = [
    MergeMode {
        label: tr_key("默认"),
        detail: tr_key("优先快进，否则生成合并提交。"),
        mode: None,
    },
    MergeMode {
        label: tr_key("始终生成合并提交（--no-ff）"),
        detail: tr_key("在提交历史中保留合并记录。"),
        mode: Some(write::MergeMode::NoFf),
    },
    MergeMode {
        label: tr_key("仅快进（--ff-only）"),
        detail: tr_key("无法快进则不合并。"),
        mode: Some(write::MergeMode::FfOnly),
    },
    MergeMode {
        label: tr_key("压缩合并（--squash）"),
        detail: tr_key("改动压缩后放入暂存区，不记录合并关系，需自行提交。"),
        mode: Some(write::MergeMode::Squash),
    },
];

/// 合并时交给 git 的名字（`full` 是完整引用名）。一般用短名：合并说明里写的就是它（「Merge branch
/// 'feat'」）。git 认短名时先看 `refs/<短名>`，再看标签、本地分支、远程分支；短名会被认成别的引用时
/// 改用完整引用名，不然合并进来的可能是同名的标签。
fn merge_rev(short: &str, full: &str, refs: &fr_core::refs::Refs) -> String {
    let remote = full.starts_with("refs/remotes/");
    let first = short.split('/').next().unwrap_or_default();
    let shadowed = refs.tags.iter().any(|tag| tag.name == short)
        || (remote && refs.branches.iter().any(|branch| branch.name == short))
        // `refs/stash`、`refs/heads/…` 这些排在最前面：叫 stash、heads/x 的分支会被认成它们
        || short == "stash"
        || (short.contains('/') && ["heads", "tags", "remotes", "notes"].contains(&first))
        || short.starts_with('-');
    if shadowed { full } else { short }.to_string()
}

/// 构建菜单的函数，交给组件库的 `context_menu`。
pub(super) type MenuFn = Box<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

type View = WeakEntity<RepoView>;

/// 一个菜单项：点了以后在仓库页上执行 `f`。
fn item(
    view: &View,
    label: impl Into<SharedString>,
    f: impl Fn(&mut RepoView, &mut Window, &mut Context<RepoView>) + 'static,
) -> PopupMenuItem {
    let view = view.clone();
    PopupMenuItem::new(label).on_click(move |_, window, cx| {
        view.update(cx, |this, cx| f(this, window, cx)).ok();
    })
}

/// 把一段文字复制到剪贴板的菜单项。
fn copy_item(label: impl Into<SharedString>, text: String) -> PopupMenuItem {
    PopupMenuItem::new(label).on_click(move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
    })
}

/// 把本地分支 `name` 推到 `remote` 上的 `remote_branch`（写完整引用名：本地有同名的标签时短名会
/// 认错）。强制推送时 `lease` 是远程上的那个分支应当指向哪（里面是 None 表示远程上应当还没有它），
/// 不强推是 None。
pub(super) fn push_branch_to(
    name: &str,
    remote: &str,
    remote_branch: &str,
    set_upstream: bool,
    lease: Option<&Option<String>>,
) -> write::Push {
    let target = format!("refs/heads/{remote_branch}");
    let lease = lease.map(|id| write::Lease {
        name: target.clone(),
        id: id.clone().unwrap_or_default(),
    });
    let to = write::PushTo {
        remote: remote.to_string(),
        refs: vec![format!("refs/heads/{name}:{target}")],
        set_upstream,
        lease,
        ..Default::default()
    };
    write::Push {
        to: vec![to],
        no_verify: false,
    }
}

/// 推送到 `remote` 的这几个引用（完整引用名，`:` 开头的是删除远程的）。
pub(super) fn push_refs(remote: String, refs: Vec<String>) -> write::Push {
    let to = write::PushTo {
        remote,
        refs,
        ..Default::default()
    };
    write::Push {
        to: vec![to],
        no_verify: false,
    }
}

fn short(id: &str) -> &str {
    &id[..id.len().min(8)]
}

/// 侧栏里分支、远程分支、标签菜单上管提交列表的两项：只看它，和把它藏起来。
/// `hidden` 为空表示这一项不能隐藏（当前分支）。
fn scope_items(
    menu: PopupMenu,
    view: &View,
    full: String,
    name: String,
    only: bool,
    hidden: Option<bool>,
) -> PopupMenu {
    let to = if only {
        Scope::All
    } else {
        Scope::Only {
            full: full.clone(),
            name,
        }
    };
    let menu = menu.item(
        item(
            view,
            tr("提交列表仅显示此项"),
            move |this, w, cx| this.set_scope(to.clone(), w, cx),
        )
        .checked(only),
    );
    match hidden {
        Some(hidden) => menu.item(
            item(view, tr("在提交列表中隐藏"), move |this, _, cx| {
                this.toggle_hidden(full.clone(), cx)
            })
            .checked(hidden),
        ),
        None => menu,
    }
}

/// 侧栏里分支、远程分支、标签菜单上的比较两项：和当前分支比（`current` 为空表示这一项就是
/// 当前分支，不列），和本地修改比。点的这一项当基准。
fn compare_items(menu: PopupMenu, view: &View, end: End, current: Option<End>) -> PopupMenu {
    let menu = match current {
        Some(current) => {
            let label = match current {
                End::Head => tr("与 HEAD 比较"),
                _ => tr("与当前分支比较"),
            };
            let base = end.clone();
            menu.item(item(view, label, move |this, w, cx| {
                this.compare_ends(base.clone(), current.clone(), w, cx)
            }))
        }
        None => menu,
    };
    menu.item(item(
        view,
        tr("与本地修改比较"),
        move |this, w, cx| this.compare_ends(end.clone(), End::Worktree, w, cx),
    ))
}

impl RepoView {
    /// 当前分支的名字；分离的 HEAD 时是「HEAD」。
    pub(super) fn current_label(&self) -> String {
        self.status
            .as_ref()
            .and_then(|s| s.branch.clone())
            .unwrap_or_else(|| "HEAD".into())
    }

    /// 推送、删除远程分支时默认用的远程：有 origin 用 origin，否则用第一个。
    pub(super) fn default_remote(&self) -> String {
        if self.remote_names.iter().any(|n| n == "origin") {
            return "origin".into();
        }
        self.remote_names
            .first()
            .cloned()
            .unwrap_or_else(|| "origin".into())
    }

    /// 解决冲突时两边各是什么。合并、挑拣时 ours 是当前分支；变基时反过来，ours 是变基的目标，
    /// theirs 才是自己分支上正在重放的那个提交。
    pub(super) fn side_labels(&self) -> (&'static str, &'static str) {
        match self.in_progress {
            Some(InProgress::Merge) => (tr("当前分支的版本"), tr("传入的版本")),
            Some(InProgress::Rebase) => (tr("变基目标的版本"), tr("重放提交的版本")),
            Some(InProgress::CherryPick) => (tr("当前分支的版本"), tr("挑拣提交的版本")),
            Some(InProgress::Revert) => (tr("当前分支的版本"), tr("还原后的版本")),
            None => (tr("当前分支的版本"), tr("传入的版本")),
        }
    }

    // ---------- 菜单 ----------

    /// 提交历史里一个提交的菜单。
    pub(super) fn commit_menu(&self, ix: usize, cx: &mut Context<Self>) -> Option<MenuFn> {
        let commit = self.history.commit_at(ix)?;
        let view = cx.entity().downgrade();
        let id = commit.id.to_string();
        let subject = commit.subject.to_string();
        let is_merge = commit.parents.len() > 1;
        let cur = self.current_label();
        let is_head = self.status.as_ref().and_then(|s| s.head.as_deref()) == Some(&*id);
        let unpushed = self.history.is_unpushed(&id) && self.in_progress.is_none();
        let has_staged = self
            .status
            .as_ref()
            .is_some_and(|s| s.entries.iter().any(|e| e.staged.is_some()));
        // 托管平台的网页：提交在哪个远程上看
        let not_pushed = self.history.is_unpushed(&id);
        let web_remote = self.web_remote();
        let web = self.web_of(&web_remote).map(|web| {
            let flavor = self.flavor_of(&web.host, cx);
            (web, flavor)
        });
        // 「选中的提交」：点右键之前选中的那个（点右键会先选中这一行）
        let marked = self.history.marked_for(ix).filter(|marked| *marked != id);
        let branches: Vec<String> = self
            .refs
            .branches
            .iter()
            .filter(|b| b.target == id && !b.current)
            .map(|b| b.name.clone())
            .collect();
        Some(Box::new(move |mut menu, window, cx| {
            for branch in &branches {
                let name = branch.clone();
                menu = menu.item(item(
                    &view,
                    tf!("切换到 {branch}", branch),
                    move |this, w, cx| this.checkout_branch(&name, w, cx),
                ));
            }
            let target = id.clone();
            menu = menu
                .item(item(
                    &view,
                    tr("检出此提交（分离 HEAD）"),
                    move |this, w, cx| this.checkout_detached(target.clone(), w, cx),
                ))
                .separator()
                .item(item(&view, tr("在此新建分支…"), |this, w, cx| {
                    this.new_branch_dialog(w, cx)
                }))
                .item({
                    let (id, subject) = (id.clone(), subject.clone());
                    item(&view, tr("在此新建标签…"), move |this, w, cx| {
                        this.new_tag_dialog(id.clone(), subject.clone(), w, cx)
                    })
                })
                .separator();
            if !is_head {
                let pick = id.clone();
                menu = menu.item(item(
                    &view,
                    tf!("挑拣到 {cur}（cherry-pick）", cur),
                    move |this, w, cx| this.cherry_pick(pick.clone(), is_merge, w, cx),
                ));
            }
            let revert = id.clone();
            menu = menu.item(item(
                &view,
                tr("还原此提交（revert）"),
                move |this, w, cx| this.revert_commit(revert.clone(), is_merge, w, cx),
            ));
            {
                let (view2, id2) = (view.clone(), id.clone());
                menu = menu.submenu(
                    tf!("将 {cur} 重置到此提交", cur),
                    window,
                    cx,
                    move |sub, _, _| {
                        let mode = |label: &'static str, flag: &'static str| {
                            let id = id2.clone();
                            item(&view2, label, move |this, w, cx| {
                                this.reset_to(id.clone(), flag, w, cx)
                            })
                        };
                        // 在 HEAD 上 soft 什么都不改，不列
                        let sub = if is_head {
                            sub.item(mode(
                                tr("取消全部暂存，改动保留在工作区（mixed）…"),
                                "--mixed",
                            ))
                        } else {
                            sub.item(mode(tr("保留改动并暂存（soft）…"), "--soft"))
                                .item(mode(tr("保留改动，不暂存（mixed）…"), "--mixed"))
                        };
                        sub.separator()
                            .item(mode(tr("丢弃所有改动（hard）…"), "--hard"))
                    },
                );
            }
            if !is_head {
                let onto = id.clone();
                menu = menu.item(item(
                    &view,
                    tf!("将 {cur} 变基到此提交…", cur),
                    move |this, w, cx| {
                        this.rebase_onto(onto.clone(), short(&onto).to_string(), w, cx)
                    },
                ));
                let base = id.clone();
                menu = menu.item(item(
                    &view,
                    tr("整理此后的提交…"),
                    move |this, w, cx| this.interactive_rebase(base.clone(), w, cx),
                ));
            }
            // 待推送的提交：只改这一个。都进整理视图（这一行先设好），在那里确认
            if unpushed && !is_merge {
                let (view2, id2) = (view.clone(), id.clone());
                menu = menu.submenu(tr("整理此提交"), window, cx, move |sub, _, _| {
                    use super::curate::Kind;
                    let one = |label: &'static str, kind: Kind| {
                        let id = id2.clone();
                        item(&view2, label, move |this, w, cx| {
                            this.curate_one(id.clone(), kind, w, cx)
                        })
                    };
                    sub.item(one(tr("修改说明…"), Kind::Reword))
                        .item(one(tr("停下修改…"), Kind::Edit))
                        .item(one(tr("拆分…"), Kind::Split))
                        .separator()
                        .item(one(tr("并入上一个提交…"), Kind::Fixup))
                        .item(one(tr("丢弃此提交…"), Kind::Drop))
                });
            }
            if has_staged && !is_merge {
                let target = id.clone();
                menu = menu.item(item(
                    &view,
                    tr("将暂存改动并入此提交…"),
                    move |this, w, cx| this.fixup_dialog(Some(target.clone()), w, cx),
                ));
            }
            menu = menu.separator();
            if !is_head {
                let base = id.clone();
                menu = menu.item(item(&view, tr("与 HEAD 比较"), move |this, w, cx| {
                    this.compare_ends(End::Commit(base.clone()), End::Head, w, cx)
                }));
            }
            let base = id.clone();
            menu = menu.item(item(
                &view,
                tr("与本地修改比较"),
                move |this, w, cx| {
                    this.compare_ends(End::Commit(base.clone()), End::Worktree, w, cx)
                },
            ));
            if let Some(marked) = marked.clone() {
                let this_one = id.clone();
                menu = menu.item(item(
                    &view,
                    tf!("与提交 {id} 比较", id = short(&marked)),
                    move |this, w, cx| {
                        this.compare_commits(marked.clone(), this_one.clone(), w, cx)
                    },
                ));
            }
            let menu = menu
                .separator()
                .item(copy_item(tr("复制哈希"), id.clone()))
                .item(copy_item(tr("复制说明"), subject.clone()));
            let menu = super::patch_io::patch_items(
                menu,
                &view,
                super::patch_io::Source::Commits {
                    ids: vec![id.clone()],
                },
            );
            let menu = match &web {
                Some((web, flavor)) => super::web::commit_items(
                    menu.separator(),
                    &view,
                    &web_remote,
                    web,
                    *flavor,
                    &id,
                    not_pushed,
                ),
                None => menu,
            };
            // 自定义命令（设置 → 终端里勾了「提交」的）
            super::custom::items(
                menu,
                &view,
                fr_ui::presets::Place::Commit,
                super::custom::At::commit(&id),
                cx,
            )
        }))
    }

    /// 不在提交列表里的一个提交（找回提交里选中的）的菜单：比较、检出、打标签、重置到这里、复制。
    pub(super) fn object_menu(
        &self,
        id: String,
        subject: String,
        cx: &mut Context<Self>,
    ) -> MenuFn {
        let view = cx.entity().downgrade();
        let cur = self.current_label();
        Box::new(move |menu, window, cx| {
            let (target, tag) = (id.clone(), (id.clone(), subject.clone()));
            let mut menu = menu
                .item(item(&view, tr("与 HEAD 比较"), {
                    let base = id.clone();
                    move |this, w, cx| {
                        this.compare_ends(End::Commit(base.clone()), End::Head, w, cx)
                    }
                }))
                .item(item(&view, tr("与本地修改比较"), {
                    let base = id.clone();
                    move |this, w, cx| {
                        this.compare_ends(End::Commit(base.clone()), End::Worktree, w, cx)
                    }
                }))
                .separator()
                .item(item(
                    &view,
                    tr("检出此提交（分离 HEAD）"),
                    move |this, w, cx| this.checkout_detached(target.clone(), w, cx),
                ))
                .item(item(
                    &view,
                    tr("在此新建标签…"),
                    move |this, w, cx| this.new_tag_dialog(tag.0.clone(), tag.1.clone(), w, cx),
                ));
            {
                let (view2, id2) = (view.clone(), id.clone());
                menu = menu.submenu(
                    tf!("将 {cur} 重置到此提交", cur = &cur),
                    window,
                    cx,
                    move |sub, _, _| {
                        let mode = |label: &'static str, flag: &'static str| {
                            let id = id2.clone();
                            item(&view2, label, move |this, w, cx| {
                                this.reset_to(id.clone(), flag, w, cx)
                            })
                        };
                        sub.item(mode(tr("保留改动并暂存（soft）…"), "--soft"))
                            .item(mode(tr("保留改动，不暂存（mixed）…"), "--mixed"))
                            .separator()
                            .item(mode(tr("丢弃所有改动（hard）…"), "--hard"))
                    },
                );
            }
            menu.separator()
                .item(copy_item(tr("复制哈希"), id.clone()))
                .item(copy_item(tr("复制说明"), subject.clone()))
        })
    }

    /// 侧栏里一项的菜单。
    pub(super) fn sidebar_menu(&self, side: SideItem, cx: &mut Context<Self>) -> Option<MenuFn> {
        let view = cx.entity().downgrade();
        let cur = self.current_label();
        match side {
            SideItem::Branch(i) => {
                let branch = self.refs.branches.get(i)?.clone();
                let full = format!("refs/heads/{}", branch.name);
                let (only, hidden) = (self.is_only(&full), self.hidden_refs(cx).contains(&full));
                // 不是当前分支时从哪拉取：它的上游；没设上游就看默认远程上有没有同名的分支
                let pull_from = branch
                    .upstream
                    .clone()
                    .filter(|_| !branch.gone)
                    .or_else(|| {
                        let candidate = format!("{}/{}", self.default_remote(), branch.name);
                        self.refs
                            .remotes
                            .iter()
                            .any(|remote| remote.name == candidate)
                            .then_some(candidate)
                    });
                // 没在哪个工作树里检出的分支，可以另开一个工作树检出它
                let spare = self.has_worktrees_item() && self.tree_holding(&branch.name).is_none();
                let current = (!branch.current).then(|| self.current_end());
                // 托管平台的网页：这条分支推到了哪个远程的哪个分支（没推过的两项灰着）
                let pushed_to = branch
                    .upstream
                    .as_deref()
                    .filter(|_| !branch.gone)
                    .and_then(|upstream| self.split_remote_ref(upstream));
                let web_on = pushed_to
                    .as_ref()
                    .map(|(remote, _)| remote.clone())
                    .unwrap_or_else(|| self.default_remote());
                let has_web = self.web_of(&web_on).is_some();
                let request = self.request_name(cx);
                let pinned = self.pinned_branches(cx).contains(&branch.name);
                Some(Box::new(move |mut menu, _, cx| {
                    let name = branch.name.clone();
                    if !branch.current {
                        let (a, b, c) = (name.clone(), name.clone(), name.clone());
                        let (b_full, c_full) = (full.clone(), full.clone());
                        menu = menu.item(item(
                            &view,
                            tf!("切换到 {name}", name),
                            move |this, w, cx| this.checkout_branch(&a, w, cx),
                        ));
                        if spare {
                            let d = name.clone();
                            menu = menu.item(item(
                                &view,
                                tr("在新工作树中检出…"),
                                move |this, w, cx| this.new_worktree_dialog(Some(d.clone()), w, cx),
                            ));
                        }
                        menu = menu
                            .separator()
                            .item(item(
                                &view,
                                tf!("合并 {name} 到 {cur}…", name, cur),
                                move |this, w, cx| this.merge(b.clone(), b_full.clone(), w, cx),
                            ))
                            .item(item(
                                &view,
                                tf!("将 {cur} 变基到 {name}…", cur, name),
                                move |this, w, cx| {
                                    this.rebase_onto(c_full.clone(), c.clone(), w, cx)
                                },
                            ))
                            .separator();
                    }
                    // 拉取：当前分支和工具栏上的「拉取」一样；别的分支不用切过去，只在能快进时更新
                    if branch.current {
                        menu = menu.item(item(&view, tf!("拉取 {name}", name), |this, w, cx| {
                            this.pull(super::ops::PullMode::Default, w, cx)
                        }));
                    } else if let Some(upstream) = pull_from.clone() {
                        let branch = name.clone();
                        menu = menu.item(item(
                            &view,
                            tf!("拉取 {name}（仅快进，无需切换）", name),
                            move |this, w, cx| {
                                this.fast_forward_branch(branch.clone(), upstream.clone(), w, cx)
                            },
                        ));
                    }
                    let (a, b, c, d) = (branch.clone(), branch.clone(), name.clone(), name.clone());
                    menu = menu
                        .item(item(
                            &view,
                            tf!("推送 {name}", name),
                            move |this, w, cx| this.push_branch(&a, false, w, cx),
                        ))
                        .item(item(
                            &view,
                            tr("强制推送（--force-with-lease）…"),
                            move |this, w, cx| this.push_branch(&b, true, w, cx),
                        ))
                        .separator()
                        .item(item(&view, tr("重命名…"), move |this, w, cx| {
                            this.rename_branch_dialog(c.clone(), w, cx)
                        }));
                    if !branch.current {
                        menu = menu.item(item(&view, tr("删除…"), move |this, w, cx| {
                            this.delete_branch(d.clone(), w, cx)
                        }));
                    }
                    {
                        let pin = name.clone();
                        menu = menu.item(item(
                            &view,
                            match pinned {
                                true => tr("取消置顶"),
                                false => tr("置顶"),
                            },
                            move |this, _, cx| this.toggle_pinned(pin.clone(), cx),
                        ));
                    }
                    menu = compare_items(
                        menu.separator(),
                        &view,
                        End::Branch(name.clone()),
                        current.clone(),
                    );
                    menu = scope_items(
                        menu.separator(),
                        &view,
                        format!("refs/heads/{name}"),
                        name.clone(),
                        only,
                        // 当前分支隐藏不了：HEAD 总是列出来的
                        (!branch.current).then_some(hidden),
                    );
                    if has_web {
                        let pushed = pushed_to.is_some();
                        let (remote, on_remote) =
                            pushed_to.clone().unwrap_or((web_on.clone(), name.clone()));
                        let (a, b) = ((remote.clone(), on_remote.clone()), (remote, on_remote));
                        menu = menu
                            .separator()
                            .item(
                                item(
                                    &view,
                                    match pushed {
                                        true => tf!("创建{request}…", request),
                                        false => tf!("创建{request}（尚未推送）", request),
                                    },
                                    move |this, w, cx| {
                                        let page = super::web::Page::NewRequest(a.1.clone());
                                        this.open_web(a.0.clone(), page, w, cx)
                                    },
                                )
                                .disabled(!pushed),
                            )
                            .item(
                                item(&view, tr("在网页上查看"), move |this, w, cx| {
                                    let page = super::web::Page::Branch(b.1.clone());
                                    this.open_web(b.0.clone(), page, w, cx)
                                })
                                .disabled(!pushed),
                            );
                    }
                    let at = super::custom::At::branch(&name);
                    let menu = menu.separator().item(copy_item(tr("复制分支名"), name));
                    super::custom::items(menu, &view, fr_ui::presets::Place::Branch, at, cx)
                }))
            }
            SideItem::Remote(i) => {
                let name = self.refs.remotes.get(i)?.name.clone();
                let full = format!("refs/remotes/{name}");
                let (only, hidden) = (self.is_only(&full), self.hidden_refs(cx).contains(&full));
                let current = self.current_end();
                // 托管平台的网页：远程分支在它那个远程上看
                let on_web = self
                    .split_remote_ref(&name)
                    .filter(|(remote, _)| self.web_of(remote).is_some());
                let request = self.request_name(cx);
                Some(Box::new(move |menu, _, cx| {
                    let (a, b, c, d) = (name.clone(), name.clone(), name.clone(), name.clone());
                    let e = name.clone();
                    let menu = menu
                        .item(item(
                            &view,
                            tr("检出为本地分支"),
                            move |this, w, cx| this.checkout_remote(&a, w, cx),
                        ))
                        .item(item(
                            &view,
                            tf!("设为 {cur} 的上游", cur),
                            move |this, w, cx| this.set_upstream(e.clone(), w, cx),
                        ))
                        .separator()
                        .item(item(&view, tf!("合并 {name} 到 {cur}…", name, cur), {
                            let full = full.clone();
                            move |this, w, cx| this.merge(b.clone(), full.clone(), w, cx)
                        }))
                        .item(item(
                            &view,
                            tf!("将 {cur} 变基到 {name}…", cur, name),
                            {
                                let full = full.clone();
                                move |this, w, cx| this.rebase_onto(full.clone(), c.clone(), w, cx)
                            },
                        ))
                        .separator()
                        .item(item(
                            &view,
                            tr("删除远程分支…"),
                            move |this, w, cx| this.delete_remote_branch(d.clone(), w, cx),
                        ));
                    let menu = compare_items(
                        menu.separator(),
                        &view,
                        End::Remote(name.clone()),
                        Some(current.clone()),
                    );
                    let menu = scope_items(
                        menu.separator(),
                        &view,
                        full.clone(),
                        name.clone(),
                        only,
                        Some(hidden),
                    );
                    let menu = match on_web.clone() {
                        Some((remote, branch)) => {
                            let (a, b) = ((remote.clone(), branch.clone()), (remote, branch));
                            menu.separator()
                                .item(item(
                                    &view,
                                    tf!("创建{request}…", request),
                                    move |this, w, cx| {
                                        let page = super::web::Page::NewRequest(a.1.clone());
                                        this.open_web(a.0.clone(), page, w, cx)
                                    },
                                ))
                                .item(item(&view, tr("在网页上查看"), move |this, w, cx| {
                                    let page = super::web::Page::Branch(b.1.clone());
                                    this.open_web(b.0.clone(), page, w, cx)
                                }))
                        }
                        None => menu,
                    };
                    let menu = menu
                        .separator()
                        .item(copy_item(tr("复制分支名"), name.clone()));
                    super::custom::items(
                        menu,
                        &view,
                        fr_ui::presets::Place::Branch,
                        super::custom::At::branch(&name),
                        cx,
                    )
                }))
            }
            SideItem::Tag(i) => {
                let name = self.refs.tags.get(i)?.name.clone();
                let remote = self.default_remote();
                let full = format!("refs/tags/{name}");
                let (only, hidden) = (self.is_only(&full), self.hidden_refs(cx).contains(&full));
                let current = self.current_end();
                Some(Box::new(move |menu, _, _| {
                    let (a, b, c, d) = (name.clone(), name.clone(), name.clone(), name.clone());
                    let menu = menu
                        .item(item(
                            &view,
                            tr("检出此标签（分离 HEAD）"),
                            move |this, w, cx| this.checkout_detached(a.clone(), w, cx),
                        ))
                        .separator()
                        .item(item(
                            &view,
                            tf!("推送到 {remote}", remote),
                            move |this, w, cx| this.push_tag(b.clone(), w, cx),
                        ))
                        .item(item(
                            &view,
                            tr("删除本地标签…"),
                            move |this, w, cx| this.delete_tag(c.clone(), false, w, cx),
                        ))
                        .item(item(
                            &view,
                            tf!("从 {remote} 删除…", remote),
                            move |this, w, cx| this.delete_tag(d.clone(), true, w, cx),
                        ));
                    let menu = compare_items(
                        menu.separator(),
                        &view,
                        End::Tag(name.clone()),
                        Some(current.clone()),
                    );
                    scope_items(
                        menu.separator(),
                        &view,
                        full.clone(),
                        name.clone(),
                        only,
                        Some(hidden),
                    )
                    .separator()
                    .item(copy_item(tr("复制标签名"), name.clone()))
                }))
            }
            SideItem::Header(SideSection::Branches) => {
                let gone = self.gone_count();
                Some(Box::new(move |menu, _, _| {
                    menu.item(item(&view, tr("新建分支…"), |this, w, cx| {
                        this.new_branch_dialog(w, cx)
                    }))
                    .item(
                        item(
                            &view,
                            tr("清理上游已删除的分支…"),
                            |this, w, cx| this.sweep_gone_branches(w, cx),
                        )
                        .disabled(gone == 0),
                    )
                }))
            }
            SideItem::Header(SideSection::Remotes) => Some(Box::new(move |menu, _, _| {
                menu.item(item(&view, tr("添加远程…"), |this, w, cx| {
                    this.add_remote_dialog(w, cx)
                }))
                .item(item(&view, tr("获取全部远程"), |this, w, cx| {
                    this.fetch(w, cx)
                }))
            })),
            // 一个远程：按配置里的远程列（刚添加、还没获取到分支的也在），对它获取、改地址、删除。
            // 配置里已经没有、只剩下远程分支的名字里还带着的，只能复制名字
            SideItem::RemoteRoot(i) => {
                let remote = self.side_remotes().get(i)?.clone();
                let configured = self.remote_names.contains(&remote);
                let has_web = self.web_of(&remote).is_some();
                Some(Box::new(move |menu, _, _| {
                    let (a, b, c) = (remote.clone(), remote.clone(), remote.clone());
                    let menu = match has_web {
                        true => {
                            let remote = remote.clone();
                            menu.item(item(
                                &view,
                                tr("在浏览器中打开"),
                                move |this, w, cx| {
                                    this.open_web(remote.clone(), super::web::Page::Repo, w, cx)
                                },
                            ))
                            .separator()
                        }
                        false => menu,
                    };
                    let menu = if configured {
                        menu.item(item(
                            &view,
                            tf!("从 {remote} 获取", remote),
                            move |this, w, cx| this.fetch_remote(c.clone(), w, cx),
                        ))
                        .item(item(
                            &view,
                            tf!("修改 {remote} 的地址…", remote),
                            move |this, w, cx| this.set_remote_url_dialog(a.clone(), w, cx),
                        ))
                        .item(item(
                            &view,
                            tf!("删除远程 {remote}…", remote),
                            move |this, w, cx| this.remove_remote(b.clone(), w, cx),
                        ))
                        .separator()
                    } else {
                        menu
                    };
                    menu.item(copy_item(tr("复制远程名称"), remote.clone()))
                }))
            }
            SideItem::Header(SideSection::Submodules) => Some(Box::new(move |menu, _, _| {
                menu.item(item(&view, tr("更新全部子模块"), |this, w, cx| {
                    this.update_submodules(None, w, cx)
                }))
            })),
            SideItem::Submodule(i) => {
                let path = self.submodules.get(i)?.clone();
                Some(Box::new(move |menu, _, _| {
                    let (a, b) = (path.clone(), path.clone());
                    let c = path.clone();
                    menu.item(item(&view, tr("打开"), move |this, w, cx| {
                        this.open_submodule(c.clone(), w, cx)
                    }))
                    .item(item(&view, tr("更新此子模块"), move |this, w, cx| {
                        this.update_submodules(Some(a.clone()), w, cx)
                    }))
                    .separator()
                    .item(copy_item(tr("复制路径"), b.clone()))
                }))
            }
            SideItem::Stash(i) => {
                let stash = self.refs.stashes.get(i)?;
                let (target, selector) = (stash.target.clone(), stash.selector.clone());
                Some(Box::new(move |menu, _, _| {
                    // 记下提交和编号，点的时候再认（见 `stash_now`）：菜单开着时又贮藏了一个（或者
                    // 删了一个），原来的 stash@{n} 就对着别的了
                    let pick = (target.clone(), selector.clone());
                    let (a, b, c) = (pick.clone(), pick.clone(), pick.clone());
                    let menu = super::patch_io::patch_items(
                        menu,
                        &view,
                        super::patch_io::Source::Stash { id: target.clone() },
                    )
                    .separator();
                    menu.item(item(
                        &view,
                        tr("应用（保留贮藏）"),
                        move |this, w, cx| {
                            if let Some(stash) = this.stash_pick(&a, w, cx) {
                                this.stash_apply(stash.selector, w, cx)
                            }
                        },
                    ))
                    .item(item(
                        &view,
                        tr("弹出（应用并删除）"),
                        move |this, w, cx| {
                            if let Some(stash) = this.stash_pick(&b, w, cx) {
                                this.stash_pop(stash.selector, w, cx)
                            }
                        },
                    ))
                    .separator()
                    .item({
                        let pick = pick.clone();
                        item(&view, tr("重命名…"), move |this, w, cx| {
                            this.rename_stash_dialog(pick.clone(), w, cx)
                        })
                    })
                    .item({
                        let pick = pick.clone();
                        item(&view, tr("转为分支…"), move |this, w, cx| {
                            this.stash_branch_dialog(pick.clone(), w, cx)
                        })
                    })
                    .item(item(&view, tr("删除…"), move |this, w, cx| {
                        if let Some(stash) = this.stash_pick(&c, w, cx) {
                            this.stash_drop(stash.selector, stash.message, w, cx)
                        }
                    }))
                }))
            }
            _ => None,
        }
    }

    /// 本地修改里一个文件的菜单。
    pub(super) fn file_menu(&self, area: Area, entry: &Entry, cx: &mut Context<Self>) -> MenuFn {
        let view = cx.entity().downgrade();
        let entry = entry.clone();
        let local = self.entry.server.is_none();
        let full_path = self.entry.path.clone();
        let destination = self
            .entry
            .server
            .as_deref()
            .and_then(|id| self.app.read(cx).server(id))
            .map(|server| server.destination.clone());
        let conflicted = entry.unstaged == Some(Kind::Conflicted);
        let (ours, theirs) = self.side_labels();
        let ext_diff = self.ext_label(fr_ui::ext_tools::Kind::Diff, cx);
        let ext_merge = self.ext_label(fr_ui::ext_tools::Kind::Merge, cx);
        // 解决过冲突的文件：能恢复成冲突状态重来
        let redo = !conflicted && self.can_redo_conflict(&entry.path);
        Box::new(move |mut menu, _, cx| {
            if redo {
                let path = entry.path.clone();
                menu = menu
                    .item(item(
                        &view,
                        tr("重新解决冲突…"),
                        move |this, w, cx| this.redo_conflict(path.clone(), w, cx),
                    ))
                    .separator();
            }
            match area {
                Area::Unstaged => {
                    if conflicted {
                        let (a, b) = (entry.path.clone(), entry.path.clone());
                        let (path, ext) = (entry.path.clone(), entry.path.clone());
                        menu = menu
                            .item(item(
                                &view,
                                tr("在合并编辑器中解决…"),
                                move |this, w, cx| this.open_merge_editor(path.clone(), w, cx),
                            ))
                            .item(item(&view, ext_merge.clone(), move |this, w, cx| {
                                this.external_merge(ext.clone(), w, cx)
                            }))
                            .separator();
                        menu = menu
                            .item(item(
                                &view,
                                tf!("整个文件采用{ours}（ours）…", ours),
                                move |this, w, cx| {
                                    this.resolve_with(a.clone(), write::Side::Ours, w, cx)
                                },
                            ))
                            .item(item(
                                &view,
                                tf!("整个文件采用{theirs}（theirs）…", theirs),
                                move |this, w, cx| {
                                    this.resolve_with(b.clone(), write::Side::Theirs, w, cx)
                                },
                            ))
                            .separator();
                    }
                    let (a, b) = (entry.clone(), entry.clone());
                    menu = menu.item(item(
                        &view,
                        if conflicted {
                            tr("标记为已解决")
                        } else {
                            tr("暂存")
                        },
                        move |this, w, cx| this.stage_file(&a, w, cx),
                    ));
                    // 有冲突的文件丢弃不了（git 会报错），要么取一边，要么中止整个操作
                    if !conflicted {
                        menu = menu.item(item(&view, tr("丢弃改动…"), move |this, w, cx| {
                            this.discard_file(&b, w, cx)
                        }));
                    }
                    if entry.unstaged == Some(Kind::Untracked) {
                        let path = entry.path.clone();
                        menu = menu.item(item(
                            &view,
                            tr("添加到 .gitignore"),
                            move |this, w, cx| this.ignore_path(path.clone(), w, cx),
                        ));
                    }
                }
                Area::Staged => {
                    let a = entry.clone();
                    menu = menu.item(item(&view, tr("取消暂存"), move |this, w, cx| {
                        this.unstage_file(&a, w, cx)
                    }));
                }
            }
            menu = menu.separator();
            // 外部比较工具：未暂存的比暂存区和工作区，已暂存的比 HEAD 和暂存区
            if !conflicted {
                let ext = entry.clone();
                menu = menu
                    .item(item(&view, ext_diff.clone(), move |this, w, cx| {
                        this.external_diff_change(area, ext.clone(), w, cx)
                    }))
                    .separator();
            }
            // 交给编辑器：解决冲突、细改都在那边做
            let exists = entry.unstaged != Some(Kind::Deleted);
            if exists {
                let path = entry.path.clone();
                menu = menu.item(item(
                    &view,
                    tr("在文件页中打开"),
                    move |this, w, cx| this.show_file(path.clone(), w, cx),
                ));
                match &destination {
                    Some(dest) => {
                        let (dest, file) = (dest.clone(), format!("{full_path}/{}", entry.path));
                        menu = menu.item(
                            PopupMenuItem::new(tr("在 VS Code 中打开（Remote-SSH）")).on_click(
                                move |_, window, cx| {
                                    let result = fr_ui::shell::open_vscode_remote(&dest, &file);
                                    fr_ui::shell::report(result, window, cx);
                                },
                            ),
                        );
                    }
                    // 经别的服务器连的（A>B）：本机连不到它，交不出去
                    None if !local => {}
                    None => {
                        let file = format!("{full_path}/{}", entry.path);
                        let file2 = file.clone();
                        menu = menu
                            .item(PopupMenuItem::new(tr("用默认程序打开")).on_click(
                                move |_, window, cx| fr_ui::shell::open_file(&file, window, cx),
                            ))
                            .item(PopupMenuItem::new(tr("在 VS Code 中打开")).on_click(
                                move |_, window, cx| {
                                    let result = fr_ui::shell::open_vscode(&file2);
                                    fr_ui::shell::report(result, window, cx);
                                },
                            ));
                    }
                }
                menu = menu.separator();
            }
            // 没进过 HEAD 的文件（未跟踪的、刚新建并暂存的）还没有历史可看
            if entry.unstaged != Some(Kind::Untracked) && entry.staged != Some(Kind::Added) {
                let path = entry.path.clone();
                let blame = entry.path.clone();
                menu = menu
                    .item(item(&view, tr("文件历史"), move |this, w, cx| {
                        this.show_file_history(path.clone(), w, cx)
                    }))
                    .item(item(&view, tr("逐行追溯"), move |this, _, cx| {
                        this.show_blame(blame.clone(), cx)
                    }));
            }
            if local {
                let file = format!("{full_path}/{}", entry.path);
                menu = menu.item(PopupMenuItem::new(fr_ui::shell::reveal_label()).on_click(
                    move |_, window, cx| {
                        fr_ui::shell::report(fr_ui::shell::reveal_in_explorer(&file), window, cx)
                    },
                ));
            }
            // 未暂存一栏导未暂存的差异，已暂存一栏导已暂存的
            let source = super::patch_io::entry_source(area, std::slice::from_ref(&entry));
            menu = super::patch_io::patch_items(menu.separator(), &view, source).separator();
            let menu = menu.item(copy_item(tr("复制路径"), entry.path.clone()));
            super::custom::items(
                menu,
                &view,
                fr_ui::presets::Place::File,
                super::custom::At::file(&entry.path),
                cx,
            )
        })
    }

    /// 提交详情、比较里一个文件的菜单：看它的历史、逐行追溯。`at` 是正在看的那个版本（提交号，
    /// 和文件是不是在这个提交里被删掉了，删掉的话提交号是删除前的那个）：逐行追溯先给这个版本，
    /// 另有一项追溯当前版本。原来只追溯工作区，从旧提交点进去看到的不是那个提交里的样子。
    pub(super) fn tracked_file_menu(
        &self,
        path: String,
        at: Option<(String, bool)>,
        cx: &mut Context<Self>,
    ) -> MenuFn {
        let view = cx.entity().downgrade();
        Box::new(move |menu, _, cx| {
            let (a, b, open) = (path.clone(), path.clone(), path.clone());
            let menu = menu
                .item(item(
                    &view,
                    tr("在文件页中打开"),
                    move |this, w, cx| this.show_file(open.clone(), w, cx),
                ))
                .item(item(&view, tr("文件历史"), move |this, w, cx| {
                    this.show_file_history(a.clone(), w, cx)
                }));
            let menu = match at.clone() {
                Some((rev, deleted)) => {
                    let label = match deleted {
                        true => tr("逐行追溯删除前的版本"),
                        false => tr("逐行追溯此版本"),
                    };
                    let at_path = path.clone();
                    let menu = menu.item(item(&view, label, move |this, _, cx| {
                        this.show_blame_at(at_path.clone(), Some(rev.clone()), cx)
                    }));
                    // 删掉的文件工作区里一般没有，不给「当前版本」
                    match deleted {
                        true => menu,
                        false => menu.item(item(
                            &view,
                            tr("逐行追溯当前版本"),
                            move |this, _, cx| this.show_blame(b.clone(), cx),
                        )),
                    }
                }
                None => menu.item(item(&view, tr("逐行追溯"), move |this, _, cx| {
                    this.show_blame(b.clone(), cx)
                })),
            };
            let menu = menu
                .separator()
                .item(copy_item(tr("复制路径"), path.clone()));
            // 提交详情里的文件：`$sha` 是正在看的那个提交
            let at = super::custom::At {
                sha: at.as_ref().map(|(rev, _)| rev.clone()),
                branch: None,
                file: Some(path.clone()),
            };
            super::custom::items(menu, &view, fr_ui::presets::Place::File, at, cx)
        })
    }

    /// 多选了几个文件时的菜单：对选中的全部文件操作。
    pub(super) fn multi_file_menu(&self, area: Area, cx: &mut Context<Self>) -> MenuFn {
        let view = cx.entity().downgrade();
        let entries = self
            .changes_selected_entries()
            .map(|(_, entries)| entries)
            .unwrap_or_default();
        let count = entries.len();
        Box::new(move |menu, _, _| {
            let (a, b, c) = (entries.clone(), entries.clone(), entries.clone());
            let menu = match area {
                Area::Unstaged => menu
                    .item(item(
                        &view,
                        tf!("暂存 {count} 个文件", count),
                        move |this, w, cx| this.stage_files(a.clone(), w, cx),
                    ))
                    .item(item(
                        &view,
                        tf!("丢弃 {count} 个文件的改动…", count),
                        move |this, w, cx| this.discard_files(b.clone(), w, cx),
                    )),
                Area::Staged => menu.item(item(
                    &view,
                    tf!("取消暂存 {count} 个文件", count),
                    move |this, w, cx| this.unstage_files(a.clone(), w, cx),
                )),
            };
            let menu = menu.separator().item(item(
                &view,
                tf!("贮藏 {count} 个文件…", count),
                move |this, w, cx| this.stash_entries_dialog(c.clone(), w, cx),
            ));
            let source = super::patch_io::entry_source(area, &entries);
            super::patch_io::patch_items(menu.separator(), &view, source)
        })
    }

    /// 工具栏上「获取」的菜单（⌄ 和右键是同一份）。
    pub(super) fn fetch_menu(&self, cx: &mut Context<Self>) -> MenuFn {
        let view = cx.entity().downgrade();
        let remotes = self.remote_names.clone();
        let upstream = self.upstream_remote();
        Box::new(move |menu, window, cx| {
            let mut menu = menu
                .item(item(&view, tr("获取全部远程"), |this, w, cx| {
                    this.fetch(w, cx)
                }))
                .item(item(
                    &view,
                    tr("获取，并清理远程已删除的分支（--prune）"),
                    |this, w, cx| this.fetch_prune(w, cx),
                ));
            menu = match upstream.clone() {
                Some(remote) => menu.item(item(
                    &view,
                    tf!("获取当前分支的上游（{remote}）", remote = remote.as_str()),
                    move |this, w, cx| this.fetch_remote(remote.clone(), w, cx),
                )),
                None => menu.item(PopupMenuItem::new(tr("获取当前分支的上游")).disabled(true)),
            };
            // 只有一个远程时和「获取全部远程」一样，不列
            if remotes.len() > 1 {
                let (view, remotes) = (view.clone(), remotes.clone());
                menu = menu.submenu(tr("选择远程"), window, cx, move |sub, _, _| {
                    remotes.iter().fold(sub, |sub, remote| {
                        let name = remote.clone();
                        sub.item(item(&view, remote.clone(), move |this, w, cx| {
                            this.fetch_remote(name.clone(), w, cx)
                        }))
                    })
                });
            }
            menu
        })
    }

    /// 工具栏上「拉取」的菜单。
    pub(super) fn pull_menu(&self, cx: &mut Context<Self>) -> MenuFn {
        let view = cx.entity().downgrade();
        let autostash = self.app.read(cx).settings.pull_autostash;
        Box::new(move |menu, _, _| {
            menu.item(item(&view, tr("拉取"), |this, w, cx| {
                this.pull(super::ops::PullMode::Default, w, cx)
            }))
            .item(item(
                &view,
                tr("拉取并变基（--rebase）"),
                |this, w, cx| this.pull(super::ops::PullMode::Rebase, w, cx),
            ))
            .item(item(
                &view,
                tr("仅快进（--ff-only）"),
                |this, w, cx| this.pull(super::ops::PullMode::FfOnly, w, cx),
            ))
            .separator()
            .item(
                item(
                    &view,
                    tr("拉取前自动贮藏本地修改"),
                    |this, _, cx| this.toggle_pull_autostash(cx),
                )
                .checked(autostash),
            )
        })
    }

    /// 工具栏上「推送」的菜单。
    pub(super) fn push_menu(&self, cx: &mut Context<Self>) -> MenuFn {
        let view = cx.entity().downgrade();
        let last_push = self.output.last_push();
        Box::new(move |menu, _, _| {
            let last = last_push.clone();
            menu.item(item(&view, tr("推送"), |this, w, cx| this.push(w, cx)))
                .item(item(
                    &view,
                    tr("推送并设置上游…"),
                    |this, w, cx| this.push_set_upstream(w, cx),
                ))
                .item(item(
                    &view,
                    tr("强制推送（--force-with-lease）…"),
                    |this, w, cx| {
                        let current = this.refs.branches.iter().find(|b| b.current).cloned();
                        match current {
                            Some(branch) => this.push_branch(&branch, true, w, cx),
                            None => w.push_notification(
                                Notification::warning(tr("处于分离的 HEAD 状态，请先切换到分支。")),
                                cx,
                            ),
                        }
                    },
                ))
                .item(item(
                    &view,
                    tr("推送所有标签（--tags）"),
                    |this, w, cx| {
                        let to = write::PushTo {
                            remote: this.default_remote(),
                            tags: true,
                            ..Default::default()
                        };
                        let push = write::Push {
                            to: vec![to],
                            no_verify: false,
                        };
                        this.run_push(tr("推送"), push, w, cx);
                    },
                ))
                .separator()
                .item(
                    item(
                        &view,
                        tr("查看上次推送的输出"),
                        move |this, _, cx| this.open_output(last.clone(), cx),
                    )
                    .disabled(last_push.is_none()),
                )
        })
    }

    // ---------- 操作 ----------

    pub(super) fn checkout_detached(
        &mut self,
        rev: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = short(&rev).to_string();
        self.leave_detached_then(target, window, cx, move |this, window, cx| {
            this.checkout_detached_now(rev.clone(), window, cx)
        });
    }

    fn checkout_detached_now(&mut self, rev: String, window: &mut Window, cx: &mut Context<Self>) {
        self.with_local_changes(
            tf!("检出 {rev}", rev = short(&rev)),
            tr("保留改动并切换"),
            window,
            cx,
            move |this, stash, window, cx| {
                let checkout = write::Checkout {
                    target: rev.clone(),
                    detach: true,
                    stash,
                    ..Default::default()
                };
                let write = Write::Checkout(checkout);
                this.run_switch(tr("检出"), write, window, cx, |_, _, _| {});
            },
        );
    }

    fn cherry_pick(
        &mut self,
        id: String,
        is_merge: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 合并提交相对第一个父提交，和界面上显示的改动一致
        let pick = write::Picks {
            ids: vec![id.clone()],
            mainline: is_merge,
        };
        let ask = WriteAsk::new(&self.entry.path, Write::CherryPick(pick));
        let point = self.undo_point();
        self.run_write(tr("挑拣"), ask, window, cx, move |this, data, w, cx| {
            let text = tf!("已挑拣 {id}", id = short(&id));
            this.notify_written(text, point, data.as_ref(), w, cx);
        });
    }

    fn revert_commit(
        &mut self,
        id: String,
        is_merge: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let revert = write::Picks {
            ids: vec![id.clone()],
            mainline: is_merge,
        };
        let ask = WriteAsk::new(&self.entry.path, Write::Revert(revert));
        let point = self.undo_point();
        self.run_write(tr("还原"), ask, window, cx, move |this, data, w, cx| {
            let text = tf!("已还原 {id}", id = short(&id));
            this.notify_written(text, point, data.as_ref(), w, cx);
        });
    }

    fn reset_to(
        &mut self,
        id: String,
        flag: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cur = self.current_label();
        let head = self.status.as_ref().and_then(|s| s.head.clone());
        // 丢掉的改动：工作区里改了的（没跟踪的 reset --hard 不动）、暂存区里的
        let (worktree, staged) = self.status.as_ref().map_or((0, 0), |status| {
            let worktree = status
                .entries
                .iter()
                .filter(|entry| entry.unstaged.is_some_and(|kind| kind != Kind::Untracked))
                .count();
            let staged = status.entries.iter().filter(|e| e.staged.is_some()).count();
            (worktree, staged)
        });
        let mode = match flag {
            "--soft" => write::ResetMode::Soft,
            "--hard" => write::ResetMode::Hard,
            _ => write::ResetMode::Mixed,
        };
        let range = vec![format!("{id}..HEAD")];
        let (target, label) = (short(&id).to_string(), cur.clone());
        // 确认框写的是现在这个分支：确认时 HEAD 已经换了（切了分支、别处提交了）就不重置，不然动的
        // 是确认框里没写的那个分支，--hard 还丢掉它的改动
        let mut expect = self.head_expect();
        // --hard 丢掉的是确认框里数的那些改动：确认框开着时又有了新改动（agent 还在写、别处暂存）
        // 就不做。挡在目标里的未跟踪文件由 kuaid 执行前查出来，有就不做
        let guard = match mode {
            write::ResetMode::Hard => {
                expect.staged = (self.status.as_ref())
                    .map(|s| write::staged_digest(s.head.as_deref(), s.entries.iter()));
                self.guard_content(vec![".".into()], Vec::new(), cx)
            }
            _ => None,
        };
        let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let (id, cur) = (id.clone(), cur.clone());
            let go = move |this: &mut Self,
                           expect: write::Expect,
                           window: &mut Window,
                           cx: &mut Context<Self>| {
                let reset = write::Reset {
                    target: id.clone(),
                    mode,
                    refs: Vec::new(),
                };
                let ask = WriteAsk::new(&this.entry.path, Write::Reset(reset)).expect(expect);
                // 撤销只把分支放回去：--hard 丢掉的没提交的改动回不来（确认框里写了）
                let point = this.undo_point();
                this.run_write(tr("重置"), ask, window, cx, move |this, data, w, cx| {
                    let text = tf!("{cur} 已重置到 {id}", cur, id = short(&id));
                    this.notify_written(text, point, data.as_ref(), w, cx);
                });
            };
            match guard.clone() {
                Some(guard) => {
                    let base = expect.clone();
                    this.with_content(guard, window, cx, move |this, content, window, cx| {
                        let expect = write::Expect {
                            content: content.content,
                            ..base
                        };
                        go(this, expect, window, cx)
                    });
                }
                None => go(this, expect.clone(), window, cx),
            }
        };
        let Some(channel) = self.channel.clone() else {
            return;
        };
        // 先数出离开这个分支的提交（在现在的位置上、不在目标上的），再弹确认框
        let leaving = list_commits(channel, self.entry.path.clone(), range, false, true);
        cx.spawn_in(window, async move |this, cx| {
            let leaving = leaving.await;
            this.update_in(cx, |this, window, cx| {
                let (cur, target) = (label, target);
                let from = head.as_deref().map(short).unwrap_or("?");
                let mut rows = vec![Row::new(
                    Tone::Plain,
                    IconName::GitBranch,
                    "分支",
                    tf!("{cur}：{from} → {target}", cur, from, target),
                )];
                if leaving.total > 0 {
                    let mut text = leaving.count_text();
                    if leaving.pushed > 0 {
                        text.push_str(tr("（重置后须强制推送）"));
                    }
                    rows.push(
                        Row::new(Tone::Warn, IconName::GitCommitHorizontal, "离开此分支", text)
                            .listed(&leaving),
                    );
                }
                let (description, title, danger) = match flag {
                    "--hard" => {
                        let lost = match worktree + staged {
                            0 => Row::new(
                                Tone::Plain,
                                IconName::CircleMinus,
                                "丢弃的改动",
                                tr("无"),
                            ),
                            _ => Row::new(
                                Tone::Bad,
                                IconName::CircleMinus,
                                "丢弃的改动",
                                tf!(
                                    "工作区 {worktree} 个文件 · 暂存区 {staged} 个文件。未提交的改动无法找回。",
                                    worktree,
                                    staged
                                ),
                            ),
                        };
                        rows.push(lost);
                        let description = tr("将丢弃工作区和暂存区改动（--hard），保留未跟踪文件。");
                        (description, tf!("将 {cur} 重置到 {target}？", cur, target), true)
                    }
                    "--soft" => (
                        tr("移出分支的提交改动将保留在暂存区，工作区不变（--soft）。"),
                        tf!("将 {cur} 重置到 {target}（soft）？", cur, target),
                        false,
                    ),
                    _ => (
                        tr("改动保留在工作区，暂存区清空（--mixed）。"),
                        tf!("将 {cur} 重置到 {target}（mixed）？", cur, target),
                        false,
                    ),
                };
                if leaving.total > 0 {
                    rows.push(find_row());
                }
                let impact = Impact {
                    description: description.into(),
                    rows,
                };
                this.confirm_impact(title, impact, tr("重置"), danger, window, cx, run);
            })
            .ok();
        })
        .detach();
    }

    /// 合并：先问怎么合（默认、总是生成合并提交、只快进、压缩成一份改动），要不要先不提交。
    /// 把 `name`（完整引用名是 `full`）合并到当前分支。
    pub(super) fn merge(
        &mut self,
        name: String,
        full: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cur = self.current_label();
        let rev = merge_rev(&name, &full, &self.refs);
        // 确认框写的是现在的分支和这时的 {name}：确认时切了分支、{name} 又动了就不合并
        let expect = self.head_and_ref_expect(&full);
        // 先在对象库里试合一遍，确认框里写会不会冲突、冲突在哪（主机上的 git 太旧就不写）
        let predict = self.predict_merge(rev.clone(), cx);
        cx.spawn_in(window, async move |this, cx| {
            let predicted = predict.await;
            this.update_in(cx, |this, window, cx| {
                this.merge_dialog(name, rev, cur, expect, predicted, window, cx)
            })
            .ok();
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn merge_dialog(
        &mut self,
        name: String,
        rev: String,
        cur: String,
        expect: write::Expect,
        predicted: Option<Vec<String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let description = predicted
            .as_deref()
            .map(super::undo::predict_text)
            .unwrap_or_default();
        let choose = super::dialogs::Choose {
            title: tf!("合并 {name} 到 {cur}", name = &name, cur).into(),
            description: description.into(),
            options: MERGE_MODES
                .iter()
                .map(|mode| (tr(mode.label).into(), tr(mode.detail).into()))
                .collect(),
            selected: 0,
            checks: vec![(tr("合并后暂不提交（--no-commit）"), false)],
            ok: tr("合并"),
        };
        self.choose(
            choose,
            window,
            cx,
            move |this, picked, checks, window, cx| {
                let mode = MERGE_MODES.get(picked).unwrap_or(&MERGE_MODES[0]);
                let no_commit = checks.first().copied().unwrap_or(false);
                // 快进没有「提交之前」可以停：两样一起选，能快进时分支就直接挪了
                if no_commit && mode.mode == Some(write::MergeMode::FfOnly) {
                    let text = tr("「仅快进」不能和「合并后暂不提交」同时选择，未合并。");
                    window.push_notification(Notification::warning(text), cx);
                    return;
                }
                let merge = write::Merge {
                    rev: rev.clone(),
                    mode: mode.mode,
                    no_commit,
                };
                let ask =
                    WriteAsk::new(&this.entry.path, Write::Merge(merge)).expect(expect.clone());
                let name = name.clone();
                let point = this.undo_point();
                this.run_write(tr("合并"), ask, window, cx, move |this, data, w, cx| {
                    match data.as_ref().and_then(|data| data["result"].as_str()) {
                        // 改动只是放进了暂存区，还要人写说明提交：说一声
                        Some("squashed") => {
                            this.show_changes(cx);
                            let text = tf!("已压缩合并 {name}，请填写说明后提交。", name);
                            w.push_notification(Notification::info(text), cx);
                        }
                        // 停在提交前：横幅里写着，不另提示
                        Some("stopped") => this.show_changes(cx),
                        // 合并完成（生成了合并提交或快进了）：当场能撤销
                        _ => {
                            let text = tf!("已合并 {name}", name);
                            this.notify_written(text, point, data.as_ref(), w, cx);
                        }
                    }
                });
            },
        );
    }

    /// 把当前分支变基到 `target`（完整引用名或提交，短名可能认成同名的标签）；`shown` 是给用户看的名字。
    pub(super) fn rebase_onto(
        &mut self,
        target: String,
        shown: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cur = self.current_label();
        let Some(channel) = self.channel.clone() else {
            return;
        };
        // 确认框数的是现在这个分支、这时的目标：确认时切了分支、目标又动了就不变基
        let expect = self.head_and_ref_expect(&target);
        // 数出会重新生成的提交（当前分支有、目标上没有的），其中几个已推送
        let range = vec![format!("{target}..HEAD")];
        let moved = list_commits(channel, self.entry.path.clone(), range, false, true);
        cx.spawn_in(window, async move |this, cx| {
            let moved = moved.await;
            this.update_in(cx, |this, window, cx| {
                this.confirm_rebase_onto(target, shown, cur, moved, expect, window, cx);
            })
            .ok();
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn confirm_rebase_onto(
        &mut self,
        target: String,
        shown: String,
        cur: String,
        moved: Listed,
        expect: write::Expect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut rows = vec![
            Row::new(
                Tone::Plain,
                IconName::GitCommitHorizontal,
                "重新生成",
                moved.count_text(),
            )
            .listed(&moved),
        ];
        if moved.pushed > 0 {
            rows.push(Row::new(
                Tone::Warn,
                IconName::ArrowUp,
                "已推送",
                tf!(
                    "{pushed} 个提交 · 变基后须强制推送。",
                    pushed = moved.pushed
                ),
            ));
        }
        if moved.total > 0 {
            rows.push(Row::new(
                Tone::Good,
                IconName::ArchiveRestore,
                "怎么找回",
                tr("侧栏「找回提交」保留变基前的位置。"),
            ));
        }
        // 工作区有改动时 git 不肯变基：和交互式变基一样带上 --autostash，先贮藏、完成后恢复
        if self.has_tracked_changes() {
            rows.push(Row::new(
                Tone::Plain,
                IconName::Archive,
                "本地修改",
                tr("自动贮藏和恢复未提交的改动（--autostash）。"),
            ));
        }
        let impact = Impact {
            description: tf!(
                "{cur} 独有的提交将在 {shown} 之后重新生成。",
                cur = &cur,
                shown = &shown
            )
            .into(),
            rows,
        };
        self.confirm_impact(
            tf!("将 {cur} 变基到 {shown}？", cur, shown = &shown),
            impact,
            tr("变基"),
            false,
            window,
            cx,
            move |this, window, cx| {
                let shown = shown.clone();
                // 总带着 --autostash：不按确认框打开时的状态决定，开着的这一会儿工作区可能变了
                let rebase = Write::Rebase(write::Rebase {
                    onto: target.clone(),
                });
                let ask = WriteAsk::new(&this.entry.path, rebase).expect(expect.clone());
                let point = this.undo_point();
                this.run_write(tr("变基"), ask, window, cx, move |this, data, w, cx| {
                    let text = tf!("已变基到 {shown}", shown);
                    this.notify_written(text, point, data.as_ref(), w, cx);
                });
            },
        );
    }

    /// 拉取一个不是当前的本地分支：从 `upstream`（`远程/分支`）获取，能快进就把分支挪过去，
    /// 工作区不动。本地有上游没有的提交、在哪个工作树里检出着的不动（那得切过去合并或变基）。
    fn fast_forward_branch(
        &mut self,
        name: String,
        upstream: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((remote, branch)) = self.split_remote_ref(&upstream) else {
            return;
        };
        let ff = write::FastForward {
            name,
            remote,
            branch,
        };
        let ask = WriteAsk::new(&self.entry.path, Write::FastForward(ff));
        self.run_write(tr("拉取"), ask, window, cx, |_, _, _, _| {});
    }

    /// 推送一个本地分支：有上游就推到上游，没有就推到默认远程的同名分支并设为上游。
    fn push_branch(
        &mut self,
        branch: &fr_core::refs::Branch,
        force: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = branch.name.clone();
        let upstream = branch.upstream.as_deref();
        // 按配置的远程拆上游（远程名里可以有 `/`），和批量推送一样
        let (remote, remote_branch, set_upstream) =
            match upstream.and_then(|upstream| self.split_remote_ref(upstream)) {
                Some((remote, remote_branch)) => (remote, remote_branch, false),
                None => (self.default_remote(), name.clone(), true),
            };
        if force {
            return self.force_push(name, remote, remote_branch, set_upstream, window, cx);
        }
        // 还没有上游：先说清推到哪里（同工具栏的「推送」）
        if set_upstream {
            return self.push_new_branch(name, window, cx);
        }
        let push = push_branch_to(&name, &remote, &remote_branch, set_upstream, None);
        self.run_push(tr("推送"), push, window, cx);
    }

    /// 强制推送：先取一次远程的这个分支，列出只在远程上、推送后会被移除的提交，再确认。
    fn force_push(
        &mut self,
        name: String,
        remote: String,
        remote_branch: String,
        set_upstream: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let repo = self.entry.path.clone();
        let tracking = format!("refs/remotes/{remote}/{remote_branch}");
        // 后台的获取：不问密码（要密码的算失败，按上次获取的说），别的写来了让路
        let fetch = write::Fetch {
            remote: Some(remote.clone()),
            prune: false,
            background: true,
        };
        let fetch = WriteAsk::new(&repo, Write::Fetch(fetch));
        let id = self.activity.begin(
            tr("强制推送前获取").into(),
            format!("git fetch --quiet -- {remote}"),
        );
        self.op_progress = Some(tr("正在获取远程…").into());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let fetched = super::ops::write_now(&channel, &fetch, |_| {}).await;
            let fetch_error = fetched.result.as_ref().err().cloned();
            let record = (fetched.output)
                .ok_or_else(|| anyhow::anyhow!(fetch_error.clone().unwrap_or_default()));
            // 远程上的这个分支现在指向哪（取不到时是上次取到的）：推送时按它比（--force-with-lease）；
            // 本地分支在哪：预览按这两个固定的提交算，推的时候核对本地分支没动
            let local = format!("refs/heads/{name}");
            let found = (channel
                .repo_rev_parse(&repo, vec![tracking.clone(), local.clone()])
                .await)
                .unwrap_or_default();
            let expect = found.first().cloned().flatten();
            let local_id = found.get(1).cloned().flatten();
            let (lost, pushed) = match (&expect, &local_id) {
                (Some(remote_id), Some(local_id)) => {
                    let lost = list_commits(
                        channel.clone(),
                        repo.clone(),
                        vec![format!("{local_id}..{remote_id}")],
                        true,
                        false,
                    );
                    let mine = list_commits(
                        channel.clone(),
                        repo.clone(),
                        vec![format!("{remote_id}..{local_id}")],
                        false,
                        false,
                    );
                    (lost.await, mine.await)
                }
                _ => (Listed::default(), Listed::default()),
            };
            this.update_in(cx, |this, window, cx| {
                this.op_progress = None;
                this.activity.end(id, &record, fetched.cancelled);
                // 数不出远程会丢哪些：不能显示成「无」再让人确认
                if let Some(err) = lost.error.as_ref().or(pushed.error.as_ref()) {
                    let text = tf!("无法核实强制推送的影响，未推送：{err}", err);
                    window.push_notification(Notification::error(text).autohide(false), cx);
                    return;
                }
                let push =
                    push_branch_to(&name, &remote, &remote_branch, set_upstream, Some(&expect));
                let pinned = write::Expect {
                    revs: (local_id.iter())
                        .map(|id| write::Rev {
                            rev: local.clone(),
                            id: Some(id.clone()),
                        })
                        .collect(),
                    ..Default::default()
                };
                this.confirm_force_push(
                    name,
                    remote,
                    remote_branch,
                    expect,
                    lost,
                    pushed,
                    fetch_error,
                    (push, pinned),
                    window,
                    cx,
                );
            })
            .ok();
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn confirm_force_push(
        &mut self,
        name: String,
        remote: String,
        remote_branch: String,
        expect: Option<String>,
        lost: Listed,
        pushed: Listed,
        fetch_error: Option<String>,
        (push, pinned): (write::Push, write::Expect),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let to = format!("{remote}/{remote_branch}");
        let mut description = match &expect {
            Some(_) => tf!("用本地的 {name} 覆盖 {to}。", name = &name, to = &to),
            None => tf!(
                "将本地 {name} 推送到 {to}，新建远程分支。",
                name = &name,
                to = &to
            ),
        };
        match &fetch_error {
            None => description.push_str(tr("已获取远程最新状态。")),
            Some(err) => {
                description.push_str(&tf!("获取远程失败：{err}。以下基于上次获取的状态。", err))
            }
        }
        let mut rows = Vec::new();
        if expect.is_some() {
            rows.push(match lost.total {
                0 => Row::new(Tone::Plain, IconName::Cloud, "远程会丢", tr("无")),
                total => Row::new(
                    Tone::Bad,
                    IconName::Cloud,
                    "远程会丢",
                    tf!("将从 {to} 移除 {total} 个远程独有提交：", total, to = &to),
                )
                .listed(&lost),
            });
            if pushed.total > 0 {
                rows.push(
                    Row::new(
                        Tone::Plain,
                        IconName::ArrowUp,
                        "本地推上去",
                        tf!("{total} 个提交", total = pushed.total),
                    )
                    .listed(&pushed),
                );
            }
        }
        rows.push(Row::new(
            Tone::Plain,
            IconName::Info,
            "保护",
            tr("远程有新提交时拒绝推送（--force-with-lease）。"),
        ));
        if lost.total > 0 {
            rows.push(Row::new(
                Tone::Warn,
                IconName::ArchiveRestore,
                "怎么找回",
                tf!(
                    "移除的提交可从本地 {to} 的记录找回，其他协作者须自行恢复。",
                    to = &to
                ),
            ));
        }
        let impact = Impact {
            description: description.into(),
            rows,
        };
        self.confirm_impact(
            tf!("强制推送 {name}？", name = &name),
            impact,
            tr("强制推送"),
            true,
            window,
            cx,
            move |this, window, cx| {
                this.run_push_expect(tr("推送"), push.clone(), pinned.clone(), window, cx)
            },
        );
    }

    fn rename_branch_dialog(&mut self, old: String, window: &mut Window, cx: &mut Context<Self>) {
        let ask = Ask {
            title: tf!("重命名 {old}", old).into(),
            placeholder: tr("新分支名称").into(),
            value: old.clone(),
            hint: tr("仅重命名本地分支，远程分支不变。").into(),
            ok: tr("重命名"),
            validate: Some(Box::new({
                let old = old.clone();
                move |this, answer| {
                    if answer.text == old {
                        return None;
                    }
                    ref_name_error(&answer.text).or_else(|| this.branch_exists_error(&answer.text))
                }
            })),
            ..Default::default()
        };
        self.ask(ask, window, cx, move |this, answer, window, cx| {
            let new = answer.text;
            if new == old {
                return;
            }
            let rename = write::BranchRename {
                from: old.clone(),
                to: new,
            };
            let ask = WriteAsk::new(&this.entry.path, Write::BranchRename(rename));
            this.run_write(tr("重命名"), ask, window, cx, |_, _, _, _| {});
        });
    }

    fn delete_remote_branch(&mut self, full: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some((remote, branch)) = self.split_remote_ref(&full) else {
            return;
        };
        let mut delete = push_refs(remote.clone(), vec![format!(":refs/heads/{branch}")]);
        // 只删确认时看到的那个位置：远程上又有人推了新提交的不删（--force-with-lease）
        let seen = full.strip_prefix("refs/remotes/").and_then(|name| {
            (self.refs.remotes.iter())
                .find(|b| b.name == name)
                .map(|b| b.target.clone())
        });
        if let (Some(to), Some(id)) = (delete.to.first_mut(), seen) {
            to.lease = Some(write::Lease {
                name: format!("refs/heads/{branch}"),
                id,
            });
        }
        let description = tf!(
            "将删除 {remote} 的分支 {branch}，协作者将无法访问；本地分支不受影响。",
            remote,
            branch
        );
        self.confirm(
            tr("删除远程分支？"),
            description,
            tr("删除"),
            window,
            cx,
            move |this, window, cx| this.run_push(tr("删除远程分支"), delete.clone(), window, cx),
        );
    }

    pub(super) fn new_tag_dialog(
        &mut self,
        id: String,
        subject: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let remote = self.default_remote();
        let ask = Ask {
            title: tr("新建标签").into(),
            placeholder: tr("标签名称，例如 v1.0.0").into(),
            value: String::new(),
            // 填了说明就是带说明的标签（annotated），留空是轻量标签
            second: Some(tr("说明（可选，留空为轻量标签）").into()),
            hint: tf!("目标提交：{id} {subject}", id = short(&id), subject).into(),
            ok: tr("创建"),
            checks: vec![(tr("创建后推送").into(), false)],
            validate: Some(Box::new(|this, answer| {
                ref_name_error(&answer.text).or_else(|| {
                    this.refs
                        .tags
                        .iter()
                        .any(|t| t.name == answer.text)
                        .then(|| tf!("标签 {text} 已存在", text = answer.text))
                })
            })),
            ..Default::default()
        };
        self.ask(ask, window, cx, move |this, answer, window, cx| {
            // 填了说明是带说明的标签，没填是轻量标签
            let push = answer.checks.first().copied().unwrap_or(false);
            let tag = write::TagCreate {
                name: answer.text,
                target: id.clone(),
                message: Some(answer.second).filter(|text| !text.is_empty()),
                push: push.then(|| remote.clone()),
            };
            let ask = WriteAsk::new(&this.entry.path, Write::TagCreate(tag));
            this.run_write(tr("新建标签"), ask, window, cx, |_, _, _, _| {});
        });
    }

    fn push_tag(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let push = push_refs(self.default_remote(), vec![format!("refs/tags/{name}")]);
        self.run_push(tr("推送标签"), push, window, cx);
    }

    /// 删除标签：`on_remote` 为真时删的是远程上的，本地的留着。
    fn delete_tag(
        &mut self,
        name: String,
        on_remote: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let remote = self.default_remote();
        let (title, description) = if on_remote {
            (
                tr("从远程删除标签？"),
                tf!(
                    "将删除 {remote} 上的标签 {name}，本地标签保留。",
                    remote,
                    name
                ),
            )
        } else {
            (
                tr("删除本地标签？"),
                tf!("将删除本地标签 {name}，远程标签不受影响。", name),
            )
        };
        self.confirm(
            title,
            description,
            tr("删除"),
            window,
            cx,
            move |this, window, cx| {
                let name = name.clone();
                if on_remote {
                    let delete = push_refs(remote.clone(), vec![format!(":refs/tags/{name}")]);
                    this.run_push(tr("删除标签"), delete, window, cx);
                } else {
                    let delete = write::Names {
                        names: vec![name.clone()],
                        force: false,
                    };
                    let ask = WriteAsk::new(&this.entry.path, Write::TagDelete(delete));
                    this.run_write(tr("删除标签"), ask, window, cx, |_, _, _, _| {});
                }
            },
        );
    }

    pub(super) fn fetch_prune(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let fetch = write::Fetch {
            prune: true,
            ..Default::default()
        };
        self.run_fetch(fetch, window, cx);
    }

    fn fetch_remote(&mut self, remote: String, window: &mut Window, cx: &mut Context<Self>) {
        let fetch = write::Fetch {
            remote: Some(remote),
            ..Default::default()
        };
        self.run_fetch(fetch, window, cx);
    }

    /// 把当前分支的上游设成这个远程分支。
    fn set_upstream(&mut self, remote: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.status.as_ref().is_none_or(|s| s.branch.is_none()) {
            window.push_notification(
                Notification::warning(tr("处于分离的 HEAD 状态，请先切换到分支。")),
                cx,
            );
            return;
        }
        let set = Write::Upstream(write::Upstream { upstream: remote });
        let ask = WriteAsk::new(&self.entry.path, set);
        self.run_write(tr("设置上游"), ask, window, cx, |_, _, _, _| {});
    }

    /// 有冲突的文件整个取一边，然后标记为已解决。会盖掉另一边和手工改过的内容，所以先确认。
    fn resolve_with(
        &mut self,
        path: String,
        side: write::Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (ours, theirs) = self.side_labels();
        let which = match side {
            write::Side::Ours => ours,
            write::Side::Theirs => theirs,
        };
        let description = tf!(
            "将用所选版本覆盖 {path} 并标记为已解决，另一方的改动及手动编辑将丢失。",
            path
        );
        // 确认框开着时文件又被编辑过（合并编辑器之外、agent 在改），覆盖前先核对
        let guard = self.guard_content(vec![path.clone()], Vec::new(), cx);
        self.confirm(
            tf!("整个文件采用{which}？", which),
            description,
            tr("覆盖并标记为已解决"),
            window,
            cx,
            move |this, window, cx| {
                let take = write::ConflictTake {
                    path: path.clone(),
                    side,
                };
                let run = move |this: &mut Self,
                                expect: write::Expect,
                                window: &mut Window,
                                cx: &mut Context<Self>| {
                    let take = Write::ConflictTake(take);
                    let ask = WriteAsk::new(&this.entry.path, take).expect(expect);
                    this.run_write(tr("解决冲突"), ask, window, cx, |_, _, _, _| {});
                };
                match guard.clone() {
                    Some(guard) => this.with_content(guard, window, cx, run),
                    None => run(this, write::Expect::default(), window, cx),
                }
            },
        );
    }

    fn ignore_path(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let ignore = Write::IgnoreAdd(write::IgnoreAdd { path });
        let ask = WriteAsk::new(&self.entry.path, ignore);
        self.run_write(tr("忽略"), ask, window, cx, |_, _, _, _| {});
    }

    // ---------- 远程、子模块 ----------

    pub(super) fn add_remote_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ask = Ask {
            title: tr("添加远程").into(),
            placeholder: tr("名称，例如 upstream").into(),
            second: Some(tr("地址，例如 https://example.com/team/project.git").into()),
            hint: tr("添加后自动获取；获取失败仍保留远程。").into(),
            ok: tr("添加"),
            validate: Some(Box::new(|this, answer| {
                if answer.second.is_empty() {
                    return Some(tr("请填写地址").into());
                }
                if answer.text.contains(char::is_whitespace) || answer.text.contains('/') {
                    return Some(tr("远程名称不能包含空格和斜杠").into());
                }
                this.remote_names
                    .contains(&answer.text)
                    .then(|| tf!("远程 {text} 已存在", text = answer.text))
            })),
            ..Default::default()
        };
        self.ask(ask, window, cx, |this, answer, window, cx| {
            let remote = write::RemoteCreate {
                name: answer.text,
                url: answer.second,
                fetch: true,
            };
            let ask = WriteAsk::new(&this.entry.path, Write::RemoteCreate(remote));
            this.run_write(tr("添加远程"), ask, window, cx, |_, _, _, _| {});
        });
    }

    /// 修改远程的地址：先读出现在的地址填进去。推送单独配了地址（`pushurl`）时 `remote set-url`
    /// 不动它，对话框里写明，并给一个勾选项把它删掉、推送也改用新地址。
    fn set_remote_url_dialog(
        &mut self,
        remote: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let repo = self.entry.path.clone();
        let read = |key: &str| channel.repo_config(&repo, &format!("remote.{remote}.{key}"));
        let (url, push) = (read("url"), read("pushurl"));
        cx.spawn_in(window, async move |this, cx| {
            let (url, push) = futures::join!(url, push);
            // 获取地址配了好几个时 git 用第一个
            let url = (url.ok())
                .and_then(|urls| urls.into_iter().next())
                .unwrap_or_default();
            let push = push.unwrap_or_default().join("\n");
            this.update_in(cx, |this, window, cx| {
                this.set_remote_url_ask(remote, url, push, window, cx)
            })
            .ok();
        })
        .detach();
    }

    fn set_remote_url_ask(
        &mut self,
        remote: String,
        url: String,
        push: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 推送地址可以配好几个，一行一个
        let push = push.lines().collect::<Vec<_>>().join(tr("、"));
        let (hint, checks) = if push.is_empty() {
            (tr("获取和推送均使用此地址。").into(), Vec::new())
        } else {
            // 勾上「推送也改用此地址」时说明跟着变
            let hint = Hint::ByChecks(Box::new(move |checks| {
                match checks.first().copied().unwrap_or(false) {
                    true => tf!("将删除单独的推送地址 {push}，获取和推送共用此地址。", push),
                    false => tf!("推送地址 {push} 不变。", push),
                }
                .into()
            }));
            (hint, vec![(tr("推送也改用此地址").into(), false)])
        };
        let ask = Ask {
            title: tf!("修改 {remote} 的地址", remote = &remote).into(),
            placeholder: tr("新地址").into(),
            value: url,
            hint,
            ok: tr("修改"),
            checks,
            validate: Some(Box::new(|_, answer| {
                // 以 - 开头的地址会被 ssh 当成选项（git 也拒绝这样的地址）
                answer
                    .text
                    .starts_with('-')
                    .then(|| tr("地址不能以 - 开头。").to_string())
            })),
            ..Default::default()
        };
        self.ask(ask, window, cx, move |this, answer, window, cx| {
            let update = write::RemoteUpdate {
                name: remote.clone(),
                url: answer.text,
                clear_push: answer.checks.first().copied().unwrap_or(false),
            };
            let ask = WriteAsk::new(&this.entry.path, Write::RemoteUpdate(update));
            this.run_write(tr("修改远程"), ask, window, cx, |_, _, _, _| {});
        });
    }

    fn remove_remote(&mut self, remote: String, window: &mut Window, cx: &mut Context<Self>) {
        let description = tf!(
            "删除 {remote} 的本地配置和跟踪分支，远程仓库不受影响。",
            remote
        );
        self.confirm(
            tr("删除远程？"),
            description,
            tr("删除"),
            window,
            cx,
            move |this, window, cx| {
                let remove = Write::RemoteDelete(write::Name {
                    name: remote.clone(),
                });
                let ask = WriteAsk::new(&this.entry.path, remove);
                this.run_write(tr("删除远程"), ask, window, cx, |_, _, _, _| {});
            },
        );
    }

    /// 更新子模块（没检出的会检出）；`path` 为空时更新全部。
    fn update_submodules(
        &mut self,
        path: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let update = Write::SubmoduleUpdate(write::SubmoduleUpdate { path });
        let ask = WriteAsk::new(&self.entry.path, update);
        self.run_write(tr("更新子模块"), ask, window, cx, |_, _, _, _| {});
    }

    /// 在新标签页里打开子模块：它就是仓库目录下的另一个仓库。先核对它有自己的仓库：没初始化的
    /// 子模块目录里没有，git 会往上找到这个仓库，打开的标签页叫子模块、动的却是这个仓库。没初始化
    /// 就问要不要初始化。
    /// 现在列表里提交是 `target` 的那个贮藏（菜单按提交认，见 `side_menu`）。没了是 None。
    pub(super) fn stash_now(
        &self,
        (target, selector): &(String, String),
    ) -> Option<fr_core::refs::Stash> {
        let stashes = &self.refs.stashes;
        if let Some(stash) =
            (stashes.iter()).find(|s| s.selector == *selector && s.target == *target)
        {
            return Some(stash.clone());
        }
        // 编号变了：按提交找，同一个提交有几条（改名中途失败留下的）认不准，不选
        let mut same = stashes.iter().filter(|s| s.target == *target);
        match (same.next(), same.next()) {
            (Some(one), None) => Some(one.clone()),
            _ => None,
        }
    }

    /// 同 [`Self::stash_now`]，认不准时提示重新选。
    pub(super) fn stash_pick(
        &self,
        pick: &(String, String),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<fr_core::refs::Stash> {
        let stash = self.stash_now(pick);
        if stash.is_none() {
            let text = tr("贮藏列表已变化，请重新选择。");
            window.push_notification(Notification::warning(text), cx);
        }
        stash
    }

    /// 在新标签页中打开子模块 `path`（相对仓库根目录）。按路径不按下标：菜单开着时子模块列表可能
    /// 重读了。
    pub(super) fn open_submodule(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.submodules.contains(&path) {
            return;
        }
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let full = self.sub_path(&path);
        let outer = self.entry.path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let outer = super::subs::toplevel(&channel, &outer).await;
            let ready = super::subs::own_repo(&channel, &full, outer.as_deref()).await;
            this.update_in(cx, |this, window, cx| {
                if ready {
                    cx.emit(RepoEvent::Open(RepoEntry {
                        server: this.entry.server.clone(),
                        path: full,
                    }));
                    return;
                }
                let description = tf!(
                    "子模块 {path} 尚未初始化。初始化将从远程获取内容。",
                    path = &path
                );
                this.confirm_plain(
                    tr("初始化子模块？"),
                    description,
                    tr("初始化"),
                    window,
                    cx,
                    move |this, window, cx| this.update_submodules(Some(path.clone()), window, cx),
                );
            })
            .ok();
        })
        .detach();
    }

    // ---------- 进行到一半的操作 ----------

    /// 继续合并、变基、挑拣、还原。
    pub(super) fn continue_in_progress(
        &mut self,
        state: InProgress,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 合并没有 --continue 以外的事要做：冲突解决完，提交就是了。
        // 提交说明框里写了内容就用它，没写用 git 准备好的合并说明
        let message = self.changes.message_text(cx);
        let used_message = state == InProgress::Merge && !message.is_empty();
        let go = write::Continue {
            op: state,
            message: used_message.then_some(message),
            at: self.op_step(state),
        };
        // 继续的是看着的这一次：HEAD、变基停的那一步都还是界面上的
        let ask = WriteAsk::new(&self.entry.path, Write::Continue(go)).expect(self.head_expect());
        // 做完能撤销：变基回到开始前的位置（这时 HEAD 是分离的，开始前的位置记在变基目录里），
        // 别的回到现在的 HEAD（合并、挑拣、还原停下时 HEAD 还没动）
        let point = match state {
            InProgress::Rebase => self.rebase_undo_point(),
            _ => self.undo_point(),
        };
        // 做完时变基目录已经没了：叫什么（整理还是变基）趁现在定下
        let name = self.op_name(state);
        let label = tf!("继续{name}", name);
        self.run_write(label, ask, window, cx, move |this, data, window, cx| {
            if used_message {
                this.changes.clear_message(window, cx);
            }
            let text = tf!("{name}已完成", name);
            this.notify_written(text, point, data.as_ref(), window, cx);
        });
    }

    /// 跳过当前这个提交（变基、挑拣、还原）。
    pub(super) fn skip_in_progress(
        &mut self,
        state: InProgress,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let description = match state {
            InProgress::Rebase => tf!(
                "将丢弃此提交的改动（含已解决的冲突），{name}继续处理后续提交。",
                name = self.op_name(state)
            ),
            _ => tr("将丢弃此提交的改动和冲突解决结果。").to_string(),
        };
        // 确认框说的是现在这一步：确认时已经换了一次操作、走到了下一步就不跳过
        let (at, expect) = (self.op_step(state), self.head_expect());
        self.confirm(
            tr("跳过此提交？"),
            description,
            tr("跳过"),
            window,
            cx,
            move |this, window, cx| {
                let op = write::OpState {
                    op: state,
                    at: at.clone(),
                };
                let ask = WriteAsk::new(&this.entry.path, Write::Skip(op)).expect(expect.clone());
                this.run_write(tr("跳过"), ask, window, cx, |_, _, _, _| {});
            },
        );
    }

    /// 停在一半的操作现在在哪一步（变基停在的提交），写的时候 kuaid 核对。
    fn op_step(&self, state: InProgress) -> Option<String> {
        let paused = self.rebase.as_ref().filter(|_| state == InProgress::Rebase);
        paused.and_then(|paused| paused.stopped.clone())
    }

    pub(super) fn abort_in_progress(
        &mut self,
        state: InProgress,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = self.op_name(state);
        let description = tf!("恢复到{name}之前的状态，已解决的冲突将丢失。", name);
        // 确认框说的是现在这一次：确认时已经换了一次同类操作（HEAD 变了）就不中止
        let (at, expect) = (self.op_step(state), self.head_expect());
        self.confirm(
            tf!("中止{name}？", name),
            description,
            tr("中止"),
            window,
            cx,
            move |this, window, cx| {
                let op = write::OpState {
                    op: state,
                    at: at.clone(),
                };
                let ask = WriteAsk::new(&this.entry.path, Write::Abort(op)).expect(expect.clone());
                this.run_write(tf!("中止{name}", name), ask, window, cx, |_, _, _, _| {});
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::merge_rev;
    use fr_core::refs::{Branch, Refs, Tag};

    fn branch(name: &str) -> Branch {
        Branch {
            name: name.into(),
            target: String::new(),
            current: false,
            upstream: None,
            ahead: 0,
            behind: 0,
            gone: false,
        }
    }

    #[test]
    fn 合并时短名会认错就用完整引用名() {
        let refs = Refs {
            branches: ["feat", "v1", "origin/main", "stash", "heads/x"]
                .map(branch)
                .to_vec(),
            remotes: ["origin/main", "origin/dev"].map(branch).to_vec(),
            tags: vec![Tag {
                name: "v1".into(),
                target: String::new(),
            }],
            stashes: Vec::new(),
        };
        let rev = |short: &str, full: &str| merge_rev(short, full, &refs);
        assert_eq!(rev("feat", "refs/heads/feat"), "feat");
        // 有同名的标签：git 先认标签
        assert_eq!(rev("v1", "refs/heads/v1"), "refs/heads/v1");
        // 远程分支和本地分支同名：git 先认本地分支
        let remote = "refs/remotes/origin/main";
        assert_eq!(rev("origin/main", remote), remote);
        assert_eq!(rev("origin/main", "refs/heads/origin/main"), "origin/main");
        assert_eq!(rev("origin/dev", "refs/remotes/origin/dev"), "origin/dev");
        // 排在最前面的 refs/<名字>
        assert_eq!(rev("stash", "refs/heads/stash"), "refs/heads/stash");
        assert_eq!(rev("heads/x", "refs/heads/heads/x"), "refs/heads/heads/x");
    }
}
