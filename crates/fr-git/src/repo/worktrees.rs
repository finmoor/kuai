//! 工作树（`git worktree`）：同一个仓库的另一份工作目录，可以同时检出不同的分支。命令行工具
//! 干活时也会自己建（Claude Code 建在 `<仓库>/.claude/worktrees/` 下，Codex 建在
//! `~/.codex/worktrees/` 下）。
//!
//! - 清单跟着每次刷新读（[`fr_core::worktree`]）。侧栏「所有提交」下面有一项「工作树」，点它右边
//!   是总览：左边列着每个工作树在哪个分支、有几个改动、和上游差几个提交，点一个在旁边看它的详情；
//!   上面可以新建、清理目录已经不在的。
//! - 双击一行、点详情里的「进入此工作树」进到那个工作树：和进子仓库是同一套（见 [`super::subs`]），整页换成它的，Git、
//!   终端、文件三页都是它自己的，Alt+← 回到总览表。工作树的页面里不再列工作树，都从这张表进。
//! - 分支已经在别的工作树里检出时，侧栏的分支后面有标记，检出它时改成问要不要进那个工作树。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use fr_core::i18n::tr;
use fr_core::tf;
use fr_core::worktree::{self, Worktree};
use fr_core::write::{self, Write, WriteAsk};
use fr_ui::settings::RepoEntry;
use fr_ui::ui;
use futures::StreamExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::radio::Radio;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::dialogs::ref_name_error;
use super::history::Look;
use super::lay;
use super::sidebar::SideItem;
use super::subs::{Child, PARALLEL, Summary, Then, child_launch, summarize};
use super::{Mode, RepoEvent, RepoView};

/// 对话框里的一个动作（确定、跟着分支名改位置），按钮、回车、输入框的变化共用。
type Act = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Default)]
pub(super) struct Worktrees {
    /// `git worktree list` 的结果，第一个是主工作树。读不到（git 太旧）时是空的
    list: Vec<Worktree>,
    /// 各个工作树的情况，按清单里的路径记
    summaries: HashMap<String, Summary>,
    summary_task: Option<Task<()>>,
    /// 总览里选着的（清单里的路径）；空的看这个页面自己的
    picked: String,
}

impl RepoView {
    /// 刷新时读到了新的清单。
    pub(super) fn set_worktrees(&mut self, list: Vec<Worktree>, cx: &mut Context<Self>) {
        if list == self.worktrees.list {
            return;
        }
        self.worktrees.list = list;
        let list = &self.worktrees.list;
        self.worktrees
            .summaries
            .retain(|path, _| list.iter().any(|tree| tree.path == *path));
        self.drop_worktrees_from_subs();
        if self.mode == Mode::Worktrees {
            match self.has_worktrees_item() {
                true => self.load_worktree_summaries(cx),
                false => self.sidebar_select_history(),
            }
        }
        cx.notify();
    }

    /// 侧栏上有没有「工作树」这一项。从工作树总览进来的页面没有：都从那张表进。
    pub(super) fn has_worktrees_item(&self) -> bool {
        let entered = self.sub_of.as_ref().is_some_and(|of| of.worktree);
        !entered && !self.worktrees.list.is_empty()
    }

    /// 目录还在的工作树有几个，主工作树也算：侧栏和总览上的数字（和原型一样，两处一致）。
    pub(super) fn live_worktrees(&self) -> usize {
        let list = self.worktrees.list.iter();
        list.filter(|tree| tree.prunable.is_none()).count()
    }

    /// 所有工作树的目录。
    pub(super) fn worktree_paths(&self) -> Vec<String> {
        let list = self.worktrees.list.iter();
        list.map(|tree| tree.path.clone()).collect()
    }

    /// 工作树的目录按这边的写法：本机的 Windows 路径用反斜杠，和单独打开它时一样
    /// （终端、记住的东西按路径认）。git 给的都是正斜杠。
    fn tree_dir(&self, path: &str) -> String {
        let windows_local = self.entry.server.is_none() && self.entry.path.contains('\\');
        match windows_local {
            true => path.replace('/', "\\"),
            false => path.to_string(),
        }
    }

    fn tree_entry(&self, path: &str) -> RepoEntry {
        RepoEntry {
            server: self.entry.server.clone(),
            path: self.tree_dir(path),
        }
    }

    /// 这个页面自己是不是这个工作树。
    fn is_own_tree(&self, tree: &Worktree) -> bool {
        worktree::same_path(&tree.path, &self.entry.path)
    }

    /// 这个分支在别的哪个工作树里检出着。
    pub(super) fn tree_holding(&self, branch: &str) -> Option<&Worktree> {
        let mut others = self.worktrees.list.iter();
        others.find(|tree| tree.branch.as_deref() == Some(branch) && !self.is_own_tree(tree))
    }

    /// 侧栏点了「工作树」：右边显示总览表。
    pub(super) fn show_worktrees(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_worktrees_item() {
            return;
        }
        self.leave_file_views(window, cx);
        self.sidebar.selected = SideItem::Worktrees;
        self.mode = Mode::Worktrees;
        self.load_worktree_summaries(cx);
        cx.notify();
    }

    /// 读每个工作树的改动数、和上游的差距、最近提交。目录已经不在的不读。
    pub(super) fn load_worktree_summaries(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let jobs: Vec<_> = self
            .worktrees
            .list
            .iter()
            .filter(|tree| tree.prunable.is_none() && !tree.bare)
            .map(|tree| {
                let (channel, key) = (channel.clone(), tree.path.clone());
                let dir = self.tree_dir(&tree.path);
                async move { (key, summarize(channel, dir).await) }
            })
            .collect();
        self.worktrees.summary_task = Some(cx.spawn(async move |this, cx| {
            let mut results = futures::stream::iter(jobs).buffer_unordered(PARALLEL);
            while let Some((key, summary)) = results.next().await {
                let updated = this.update(cx, |this, cx| {
                    this.worktrees.summaries.insert(key, summary);
                    cx.notify();
                });
                if updated.is_err() {
                    return;
                }
            }
        }));
    }

    /// 进到一个工作树：页面整个换成它的。点的是这个页面自己那一行时，去看它的提交历史。
    pub(super) fn enter_worktree(
        &mut self,
        path: &str,
        then: Then,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tree) = self.worktrees.list.iter().find(|tree| tree.path == path) else {
            return;
        };
        if tree.prunable.is_some() {
            let text = tr("工作树目录已不存在。");
            window.push_notification(Notification::warning(text), cx);
            return;
        }
        if self.is_own_tree(tree) {
            match then {
                Then::Stay => self.click_sidebar(SideItem::History, 1, window, cx),
                Then::NewTerminal(start) => {
                    self.new_terminal_with(String::new(), start, window, cx)
                }
                Then::Files => self.show_files(window, cx),
            }
            return;
        }
        let entry = self.tree_entry(path);
        self.enter_child(Child::Worktree(path.to_string()), entry, then, window, cx);
    }

    /// 工作树总览：上面一条（清理、新建），下面是清单和选着的那个的详情。
    pub(super) fn render_worktrees(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let main = f32::from(self.viewport.width) - self.sizes(cx).sidebar;
        let stale = self.stale_worktrees().len();
        let idle = self.op.is_none();
        let what = match stale {
            0 => tr("为同一仓库同时检出多个分支。").to_string(),
            n => tf!("{n} 个工作树的目录已不存在", n),
        };
        let bar = lay::top()
            .child(
                ui::clipped("worktrees-what", what)
                    .flex_shrink(1.)
                    .text_size(ui::text_px(13.))
                    .text_color(look.muted),
            )
            .when(stale > 0, |bar| {
                bar.child(
                    ui::note_button(Button::new("worktrees-prune").secondary(), tr("清理…"))
                        .flex_none()
                        .tooltip(tr("移除目录缺失的工作树记录（git worktree prune）"))
                        .disabled(!idle)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.prune_worktrees_dialog(window, cx)
                        })),
                )
            })
            .child(div().flex_1())
            .child(
                lay::create("worktrees-new", tr("新建工作树…"))
                    .disabled(!idle)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.new_worktree_dialog(None, None, window, cx)
                    })),
            );
        let trees = self.worktrees.list.clone();
        let picked = (trees.iter())
            .find(|tree| tree.path == self.worktrees.picked)
            .or_else(|| trees.iter().find(|tree| self.is_own_tree(tree)))
            .or(trees.first());
        let rows: Vec<AnyElement> = (trees.iter().enumerate())
            .map(|(ix, tree)| {
                let on = picked.is_some_and(|picked| picked.path == tree.path);
                self.render_worktree_row(ix, tree, on, look, cx)
            })
            .collect();
        let list = v_flex()
            .id("worktree-rows")
            .size_full()
            .overflow_y_scroll()
            .pb(px(16.))
            .children(rows);
        let detail = picked.map(|tree| self.render_worktree_detail(tree, look, cx));
        let detail = detail.unwrap_or_else(|| div().into_any_element());
        v_flex()
            .size_full()
            .child(bar)
            .child(lay::panes(list, detail, main, cx))
            .into_any_element()
    }

    fn tree_name(tree: &Worktree) -> String {
        match tree.main {
            true => tr("主工作树").to_string(),
            false => tree.name().to_string(),
        }
    }

    /// 在哪个分支。分支用清单里的：读各个工作树的情况要一会儿，分支先显示出来。
    fn tree_branch(tree: &Worktree) -> String {
        lay::branch_of(tree.branch.as_deref(), tree.head.as_deref())
    }

    fn render_worktree_row(
        &self,
        ix: usize,
        tree: &Worktree,
        on: bool,
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let gone = tree.prunable.is_some();
        let locked = tree.locked.as_ref().map(|_| {
            ui::icon_small(IconName::Lock)
                .flex_none()
                .text_color(look.muted)
        });
        let cells = match gone {
            true => vec![
                lay::cell(look)
                    .text_color(cx.theme().warning)
                    .child(tr("目录已不存在")),
            ],
            false => lay::state_cells(self.worktrees.summaries.get(&tree.path), look),
        };
        let path = tree.path.clone();
        let row = lay::row(("worktree-row", ix), on, look)
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.worktrees.picked = path.clone();
                if event.click_count() > 1 {
                    this.enter_worktree(&path, Then::Stay, window, cx);
                }
                cx.notify();
            }))
            .child(
                Icon::new(IconName::FolderGit2)
                    .size(px(16.))
                    .flex_none()
                    .text_color(look.muted),
            )
            .child(
                lay::words(
                    ("tree-name", ix),
                    Self::tree_name(tree),
                    Self::tree_branch(tree),
                    look,
                )
                .when(gone, |words| words.text_color(look.dim)),
            )
            .children(locked)
            .children(cells);
        lay::slot(row.context_menu(self.worktree_menu(tree, cx)))
    }

    fn render_worktree_detail(
        &self,
        tree: &Worktree,
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (gone, own) = (tree.prunable.is_some(), self.is_own_tree(tree));
        // 路径按这边的写法（本机的 Windows 路径用反斜杠），git 给的是正斜杠
        let place = self.tree_dir(&tree.path);
        let said: Vec<String> = [
            own.then(|| tr("当前").to_string()),
            worktree::made_by(&tree.path).map(String::from),
            (tree.locked.as_ref()).map(|reason| match reason.is_empty() {
                true => tr("已锁定：清理时保留").to_string(),
                false => tf!("已锁定：{reason}", reason),
            }),
        ]
        .into_iter()
        .flatten()
        .collect();
        let (enter, start) = (tree.path.clone(), tree.path.clone());
        let launch = child_launch(
            cx.entity().downgrade(),
            tree.name().to_string().into(),
            move |this, then, window, cx| this.enter_worktree(&start, then, window, cx),
        );
        let acts = lay::acts()
            .when(!own && !gone, |acts| {
                acts.child(
                    ui::note_button(Button::new("tree-enter").primary(), tr("进入此工作树"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.enter_worktree(&enter, Then::Stay, window, cx)
                        })),
                )
            })
            .when(!gone, |acts| {
                let button = Button::new("tree-terminal").secondary();
                acts.child(ui::note_button(button, tr("在此新建终端")).dropdown_menu(launch))
            })
            .when(gone, |acts| {
                let button = Button::new("tree-forget").secondary();
                acts.child(
                    ui::note_button(button, tr("移除记录…"))
                        .disabled(self.op.is_some())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.prune_worktrees_dialog(window, cx)
                        })),
                )
            })
            .child(lay::more("tree-more").dropdown_menu(self.worktree_menu(tree, cx)));
        let mono = |text: String| {
            div()
                .font_family(fr_ui::fonts::mono())
                .text_size(ui::text_px(12.5))
                .child(text)
                .into_any_element()
        };
        let mut facts = vec![
            (tr("分支"), Self::tree_branch(tree).into_any_element()),
            (tr("目录"), mono(place)),
        ];
        match gone {
            true => facts.push((tr("状态"), tr("目录已不存在").into_any_element())),
            false => {
                let summary = self.worktrees.summaries.get(&tree.path);
                facts.extend(lay::state_facts(summary, look));
            }
        }
        lay::info("worktree-detail")
            .child(lay::title("worktree-name", Self::tree_name(tree)))
            .when(!said.is_empty(), |info| {
                info.child(lay::meta(look).children(said))
            })
            .child(acts)
            .child(lay::facts(facts, look))
            .into_any_element()
    }

    /// 一个工作树的菜单：右键、详情里的「⋯」。
    fn worktree_menu(&self, tree: &Worktree, cx: &mut Context<Self>) -> super::menus::MenuFn {
        let view = cx.entity().downgrade();
        let entry = self.tree_entry(&tree.path);
        let (path, own, main) = (tree.path.clone(), self.is_own_tree(tree), tree.main);
        let (gone, locked) = (tree.prunable.is_some(), tree.locked.is_some());
        let app = self.app.clone();
        let name = tree.name().to_string();
        Box::new(move |menu, window, cx| {
            let copy = {
                let full = entry.path.clone();
                PopupMenuItem::new(tr("复制路径")).on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(full.clone()));
                })
            };
            if gone {
                let view = view.clone();
                return menu
                    .item(
                        PopupMenuItem::new(tr("移除记录…")).on_click(move |_, window, cx| {
                            view.update(cx, |this, cx| this.prune_worktrees_dialog(window, cx))
                                .ok();
                        }),
                    )
                    .separator()
                    .item(copy);
            }
            let go = |label: &'static str, then: Then| {
                let (view, path) = (view.clone(), path.clone());
                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    view.update(cx, |this, cx| {
                        this.enter_worktree(&path, then.clone(), window, cx)
                    })
                    .ok();
                })
            };
            let launch = {
                let path = path.clone();
                child_launch(
                    view.clone(),
                    name.clone().into(),
                    move |this, then, window, cx| this.enter_worktree(&path, then, window, cx),
                )
            };
            let menu = match own {
                true => menu,
                false => menu.item(go(tr("进入此工作树"), Then::Stay)),
            };
            let menu = menu
                .submenu(tr("在此新建终端"), window, cx, launch)
                .item(go(tr("在文件页中打开"), Then::Files));
            let menu = match own {
                true => menu,
                false => {
                    let (view, entry) = (view.clone(), entry.clone());
                    menu.separator()
                        .item(PopupMenuItem::new(tr("打开")).on_click(move |_, _, cx| {
                            view.update(cx, |_, cx| cx.emit(RepoEvent::Open(entry.clone())))
                                .ok();
                        }))
                }
            };
            // 服务器上的工作树：映射到本机了就有本机路径
            let menu = menu.separator().item(copy);
            let menu = fr_ui::mapping::entry_items(menu, &app, &entry, cx);
            if main {
                return menu;
            }
            let lock = {
                let (view, path) = (view.clone(), path.clone());
                let label = if locked {
                    tr("解除锁定")
                } else {
                    tr("锁定")
                };
                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    view.update(cx, |this, cx| {
                        this.lock_worktree(&path, !locked, window, cx)
                    })
                    .ok();
                })
            };
            let remove = {
                let (view, path) = (view.clone(), path.clone());
                PopupMenuItem::new(tr("移除…")).on_click(move |_, window, cx| {
                    view.update(cx, |this, cx| {
                        this.remove_worktree_dialog(&path, window, cx)
                    })
                    .ok();
                })
            };
            menu.separator().item(lock).item(remove)
        })
    }

    /// 目录已经不在、又没锁定的工作树：清理会移除它们的记录。
    fn stale_worktrees(&self) -> Vec<String> {
        let list = self.worktrees.list.iter();
        list.filter(|tree| tree.prunable.is_some() && tree.locked.is_none())
            .map(|tree| tree.path.clone())
            .collect()
    }

    fn prune_worktrees_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stale = self.stale_worktrees();
        if stale.is_empty() {
            let text = tr("没有可清理的工作树。");
            window.push_notification(Notification::info(text), cx);
            return;
        }
        let paths: Vec<String> = stale.iter().map(|path| self.tree_dir(path)).collect();
        let text = tf!(
            "将移除目录已不存在的工作树记录：\n{paths}",
            paths = paths.join("\n")
        );
        self.confirm_plain(
            tr("清理工作树"),
            text,
            tr("清理"),
            window,
            cx,
            move |this, window, cx| {
                let prune = Write::WorktreePrune(write::Nothing {});
                let ask = WriteAsk::new(&this.entry.path, prune);
                this.run_write(tr("清理工作树"), ask, window, cx, |_, _, _, _| {});
            },
        );
    }

    fn lock_worktree(
        &mut self,
        path: &str,
        lock: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = if lock {
            tr("锁定工作树")
        } else {
            tr("解除锁定")
        };
        let path = self.tree_dir(path);
        let lock = Write::WorktreeLock(write::WorktreeLock { path, lock });
        let ask = WriteAsk::new(&self.entry.path, lock);
        self.run_write(label, ask, window, cx, |_, _, _, _| {});
    }

    /// 移除一个工作树：目录会被删掉，所以先说清楚；里面有没提交的改动时要勾「仍然移除」。
    fn remove_worktree_dialog(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tree) = self.worktrees.list.iter().find(|tree| tree.path == path) else {
            return;
        };
        if tree.locked.is_some() {
            let text = tr("工作树已锁定，请先解锁。");
            window.push_notification(Notification::warning(text), cx);
            return;
        }
        let child = Child::Worktree(path.to_string());
        // 进过它：里面的终端还在跑、文件没保存，先处理完
        if let Some(view) = self.child_view(&child) {
            let view = view.read(cx);
            let problem = if view.terminals_running(cx) > 0 {
                Some(tr("工作树中有终端运行，请先结束。"))
            } else if view.unsaved_with_subs(cx) > 0 {
                Some(tr("工作树中有未保存的文件，请先保存或放弃修改。"))
            } else {
                None
            };
            if let Some(problem) = problem {
                window.push_notification(Notification::warning(problem), cx);
                return;
            }
        }
        // 作为仓库另开的标签页（这个窗口、别的窗口）：有没保存的文件、正在做操作的，先处理完
        let opened = RepoEntry {
            server: self.entry.server.clone(),
            path: self.tree_dir(path),
        };
        if fr_ui::hooks::repo_busy(&opened, cx) > 0 {
            let text = tr("工作树在其他标签页中有未保存的文件或正在进行的操作，请先处理。");
            window.push_notification(Notification::warning(text), cx);
            return;
        }
        let changes = self
            .worktrees
            .summaries
            .get(path)
            .map_or(0, |summary| summary.changes);
        let (name, dir) = (tree.name().to_string(), self.tree_dir(path));
        let branch = tree.branch.clone();
        let view = cx.entity().downgrade();
        let force = Rc::new(Cell::new(false));
        window.open_dialog(cx, move |dialog, _, cx| {
            let danger = cx.theme().danger;
            let gone = tf!("目录 {dir} 将被删除。", dir = &dir);
            let kept = (branch.as_ref())
                .map(|branch| tf!("分支 {branch} 保留。", branch))
                .unwrap_or_default();
            let text = fr_core::i18n::sentences([gone.as_str(), &kept]);
            let mut body = v_flex()
                .gap_3()
                .child(div().text_sm().whitespace_normal().child(text));
            if changes > 0 {
                let tick = force.clone();
                body = body.child(
                    v_flex()
                        .gap_2()
                        .p_3()
                        .rounded(px(ui::RADIUS))
                        .bg(danger.opacity(0.1))
                        .child(
                            div()
                                .text_sm()
                                .whitespace_normal()
                                .child(tf!("{n} 个未提交的改动，移除后无法恢复。", n = changes)),
                        )
                        .child(
                            Checkbox::new("remove-tree-force")
                                .label(tr("仍然移除"))
                                .checked(force.get())
                                .on_click(move |checked, window, _| {
                                    tick.set(*checked);
                                    window.refresh();
                                }),
                        ),
                );
            }
            let run = {
                let (view, child, dir) = (view.clone(), child.clone(), dir.clone());
                let force = force.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    window.close_dialog(cx);
                    let (child, dir) = (child.clone(), dir.clone());
                    let force = force.get();
                    view.update(cx, |this, cx| {
                        this.remove_worktree(child, dir, force, window, cx)
                    })
                    .ok();
                }
            };
            dialog
                .title(tf!("移除工作树 {name}？", name = &name))
                .w(px(520.))
                // 删目录不能撤销：按回车不执行，要明确点那个按钮
                .on_ok(|_, _, _| false)
                .child(body)
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel")
                                .secondary()
                                .label(tr("取消"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("ok")
                                .label(tr("移除"))
                                .with_variant(ButtonVariant::Danger)
                                .disabled(changes > 0 && !force.get())
                                .on_click(run),
                        ),
                )
        });
    }

    fn remove_worktree(
        &mut self,
        child: Child,
        dir: String,
        force: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let remove = Write::WorktreeDelete(write::WorktreeDelete { path: dir, force });
        let ask = WriteAsk::new(&self.entry.path, remove);
        self.run_write(
            tr("移除工作树"),
            ask,
            window,
            cx,
            move |this, _, _, cx| this.drop_child(&child, cx),
        );
    }

    /// 新建工作树：新建一个分支，或者检出一个已有的分支（已经在别的工作树里检出的选不了）。
    /// `branch` 是预先选好的已有分支（从分支的右键菜单来）；`far` 是照远程分支新建的（新分支的名字，
    /// 远程分支）。
    pub(super) fn new_worktree_dialog(
        &mut self,
        branch: Option<String>,
        far: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 能选的已有分支：没在任何工作树里检出的本地分支
        let held = |name: &str| {
            let mut trees = self.worktrees.list.iter();
            trees.any(|tree| tree.branch.as_deref() == Some(name))
        };
        let free: Rc<Vec<String>> = Rc::new(
            self.refs
                .branches
                .iter()
                .map(|branch| branch.name.clone())
                .filter(|name| !held(name))
                .collect(),
        );
        let preset = branch.filter(|name| free.contains(name));
        let existing = Rc::new(Cell::new(preset.is_some()));
        let picked: Rc<RefCell<Option<String>>> =
            Rc::new(RefCell::new(preset.or_else(|| free.first().cloned())));
        let current = self
            .status
            .as_ref()
            .and_then(|status| status.branch.clone());
        let repo = self.entry.path.clone();
        let name = cx
            .new(|cx| InputState::new(window, cx).placeholder(tr("分支名称，例如 feature/login")));
        let base = cx.new(|cx| InputState::new(window, cx).placeholder(tr("留空使用 HEAD")));
        // 照远程分支新建的：名字、从哪里起都填好
        let (called, from) = match far {
            Some((called, from)) => (Some(called), Some(from)),
            None => (None, current),
        };
        if let Some(called) = called {
            name.update(cx, |state, cx| state.set_value(called, window, cx));
        }
        if let Some(from) = from {
            base.update(cx, |state, cx| state.set_value(from, window, cx));
        }
        let place = cx.new(|cx| InputState::new(window, cx).placeholder(tr("工作树的目录")));
        // 位置跟着分支名变，直到用户自己改过它
        let auto: Rc<RefCell<String>> = Rc::default();
        let sync_place: Act = {
            let (name, place, auto) = (name.clone(), place.clone(), auto.clone());
            let (existing, picked, repo) = (existing.clone(), picked.clone(), repo.clone());
            Rc::new(move |window, cx| {
                if place.read(cx).value().as_ref() != auto.borrow().as_str() {
                    return;
                }
                let branch = match existing.get() {
                    true => picked.borrow().clone().unwrap_or_default(),
                    false => name.read(cx).value().to_string(),
                };
                let wanted = worktree::default_path(&repo, &branch);
                *auto.borrow_mut() = wanted.clone();
                place.update(cx, |state, cx| state.set_value(wanted, window, cx));
                // 位置长，要紧的是结尾的目录名
                ui::show_input_end(&place, window);
            })
        };
        sync_place(window, cx);
        let name_changed = {
            let sync_place = sync_place.clone();
            cx.subscribe_in(
                &name,
                window,
                move |_, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        sync_place(window, cx);
                    }
                },
            )
        };
        let open_after = Rc::new(Cell::new(true));
        let problem: Rc<RefCell<Option<SharedString>>> = Rc::default();
        let view = cx.entity().downgrade();
        let submit: Act = {
            let (name, base, place) = (name.clone(), base.clone(), place.clone());
            let (existing, picked) = (existing.clone(), picked.clone());
            let (open_after, problem, view) = (open_after.clone(), problem.clone(), view.clone());
            Rc::new(move |window, cx| {
                let read = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
                let (new_name, base, dir) = (read(&name), read(&base), read(&place));
                let branch = match existing.get() {
                    true => picked.borrow().clone(),
                    false => Some(new_name).filter(|name| !name.is_empty()),
                };
                let found = view.upgrade().and_then(|view| {
                    let this = view.read(cx);
                    let Some(branch) = &branch else {
                        return Some(match existing.get() {
                            true => tr("请选择分支").to_string(),
                            false => tr("请填写分支名称").to_string(),
                        });
                    };
                    if !existing.get()
                        && let Some(problem) =
                            ref_name_error(branch).or_else(|| this.branch_exists_error(branch))
                    {
                        return Some(problem);
                    }
                    if dir.is_empty() {
                        return Some(tr("请填写工作树路径").to_string());
                    }
                    let taken = this.worktree_paths();
                    taken
                        .iter()
                        .any(|path| worktree::same_path(path, &dir))
                        .then(|| tr("此位置已有工作树").to_string())
                });
                if let Some(found) = found {
                    *problem.borrow_mut() = Some(found.into());
                    window.refresh();
                    return;
                }
                let Some(branch) = branch else {
                    return;
                };
                window.close_dialog(cx);
                let (new, open) = (!existing.get(), open_after.get());
                view.update(cx, |this, cx| {
                    this.add_worktree(dir, branch, new.then_some(base), open, window, cx)
                })
                .ok();
            })
        };
        let first_build = Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            // 订阅跟着对话框：对话框关了就不再跟着分支名改位置
            let _keep = &name_changed;
            if first_build.replace(false) && !existing.get() {
                name.focus_handle(cx).focus(window, cx);
            }
            let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
            let use_existing = existing.get();
            // 两种做法二选一：没选的那一组禁用。选了新建分支时直接可以打名字
            let pick_mode = |to: bool| {
                let (existing, sync_place, name) =
                    (existing.clone(), sync_place.clone(), name.clone());
                move |_: &bool, window: &mut Window, cx: &mut App| {
                    existing.set(to);
                    sync_place(window, cx);
                    if !to {
                        name.focus_handle(cx).focus(window, cx);
                    }
                    window.refresh();
                }
            };
            let new_group = v_flex()
                .gap_2()
                .child(
                    Radio::new("tree-new-branch")
                        .label(tr("新建分支"))
                        .checked(!use_existing)
                        .on_click(pick_mode(false)),
                )
                .child(
                    h_flex()
                        .pl(px(24.))
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&name).disabled(use_existing)),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_sm()
                                .text_color(muted)
                                .child(tr("基于")),
                        )
                        .child(
                            div()
                                .w(px(150.))
                                .flex_none()
                                .child(Input::new(&base).disabled(use_existing)),
                        ),
                );
            let chosen = picked.borrow().clone();
            let branch_button: AnyElement = match chosen {
                None => div()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("本地分支均已在工作树中检出。"))
                    .into_any_element(),
                Some(chosen) => {
                    let (free, picked) = (free.clone(), picked.clone());
                    let (existing, sync_place) = (existing.clone(), sync_place.clone());
                    let now = chosen.clone();
                    Button::new("tree-branch-pick")
                        .secondary()
                        .w_full()
                        .disabled(!use_existing)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_left()
                                .child(chosen),
                        )
                        .dropdown_caret(true)
                        .dropdown_menu(move |mut menu, _, _| {
                            menu = menu.min_w(px(360.)).max_h(px(320.)).scrollable(true);
                            for branch in free.iter() {
                                let (picked, existing) = (picked.clone(), existing.clone());
                                let sync_place = sync_place.clone();
                                let to = branch.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(branch.clone())
                                        .checked(*branch == now)
                                        .on_click(move |_, window, cx| {
                                            *picked.borrow_mut() = Some(to.clone());
                                            existing.set(true);
                                            sync_place(window, cx);
                                            window.refresh();
                                        }),
                                );
                            }
                            menu
                        })
                        .into_any_element()
                }
            };
            // 没有能选的分支：这一项选不了，下面只说为什么，不再重复「不可选」的说明
            let none_free = free.is_empty();
            let existing_group = v_flex()
                .gap_2()
                .child(
                    Radio::new("tree-existing-branch")
                        .label(tr("已有分支"))
                        .checked(use_existing)
                        .disabled(none_free)
                        .on_click(pick_mode(true)),
                )
                .child(v_flex().pl(px(24.)).gap_1().child(branch_button).when(
                    !none_free,
                    |group| {
                        group.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(tr("已在其他工作树中检出的分支不可选。")),
                        )
                    },
                ));
            let tick = open_after.clone();
            let mut body = v_flex()
                .gap_3()
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(tr("为同一仓库同时检出多个分支。")),
                )
                .child(new_group)
                .child(existing_group)
                .child(
                    v_flex()
                        .gap_1()
                        .child(div().text_sm().child(tr("位置")))
                        .child(Input::new(&place)),
                )
                .child(
                    Checkbox::new("tree-open-after")
                        .label(tr("创建后打开"))
                        .checked(open_after.get())
                        .on_click(move |checked, window, _| {
                            tick.set(*checked);
                            window.refresh();
                        }),
                );
            if let Some(found) = problem.borrow().clone() {
                body = body.child(div().text_sm().text_color(danger).child(found));
            }
            let (on_click, on_enter) = (submit.clone(), submit.clone());
            dialog
                .title(tr("新建工作树"))
                .w(px(540.))
                .on_ok(move |_, window, cx| {
                    on_enter(window, cx);
                    false
                })
                .child(body)
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel")
                                .secondary()
                                .label(tr("取消"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("ok")
                                .primary()
                                .label(tr("创建"))
                                .on_click(move |_, window, cx| on_click(window, cx)),
                        ),
                )
        });
    }

    /// 执行 `git worktree add`。`base` 有值是新建分支（从它开始），没有是检出已有的分支。
    fn add_worktree(
        &mut self,
        dir: String,
        branch: String,
        base: Option<String>,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let create = match base {
            Some(base) => write::WorktreeCreate {
                path: dir,
                new_branch: Some(branch),
                base: Some(base),
                ..Default::default()
            },
            None => write::WorktreeCreate {
                path: dir,
                branch: Some(branch),
                ..Default::default()
            },
        };
        let ask = WriteAsk::new(&self.entry.path, Write::WorktreeCreate(create));
        self.run_write(
            tr("新建工作树"),
            ask,
            window,
            cx,
            move |this, data, window, cx| {
                // 建在哪由 kuaid 回：照 git 列出来的写法（填的可能是相对路径）
                if open && let Some(path) = data.as_ref().and_then(|data| data["path"].as_str()) {
                    this.enter_new_worktree(path, window, cx);
                }
            },
        );
    }

    /// 新建完进到那个工作树里。快照还没推来时清单里还没有它，直接进。
    fn enter_new_worktree(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let entry = self.tree_entry(path);
        self.enter_child(Child::Worktree(path.into()), entry, Then::Stay, window, cx);
    }

    /// 要检出的分支已经在别的工作树里检出了（git 不让同一个分支检出两处）：问要不要进那个工作树。
    /// 没有这回事返回假，调用的地方照常检出。
    pub(super) fn offer_tree_holding(
        &mut self,
        branch: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tree) = self.tree_holding(branch) else {
            return false;
        };
        let (path, name) = (tree.path.clone(), tree.name().to_string());
        let text = match tree.main {
            true => tf!("分支 {branch} 已在主工作树中检出。", branch),
            false => tf!("分支 {branch} 已在工作树 {name} 中检出。", branch, name),
        };
        // 从工作树总览进来的页面进不了别的工作树（那要先退回去）：只说明
        if !self.has_worktrees_item() {
            window.push_notification(Notification::warning(text), cx);
            return true;
        }
        self.confirm_plain(
            tr("分支已在其他工作树中检出"),
            text,
            tr("进入该工作树"),
            window,
            cx,
            move |this, window, cx| this.enter_worktree(&path, Then::Stay, window, cx),
        );
        true
    }
}
