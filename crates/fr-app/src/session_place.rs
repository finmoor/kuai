//! 新建会话页的「在哪里工作」：当前目录、新工作树、已有的工作树。新工作树由主机上的 kuaid 按仓库的
//! 设置建好、拷文件、运行准备命令（见 `kuaid/src/worktree.rs`）。只有仓库有，主机的 kuaid 要认得
//! `worktree`。

use fr_core::i18n::tr;
use fr_core::protocol::CAP_WORKTREE;
use fr_core::store::WorktreeSetup;
use fr_core::tasks::WorktreeBase;
use fr_core::tf;
use fr_core::worktree::{NewWorktree, Row};
use fr_term::term_board::BoardHandle;
use fr_ui::{fonts, ui};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{NewSession, parts};
use crate::workspace::scope;

/// 现有的工作树摆几个，多的在菜单里。
const TREES: usize = 4;

/// 会话开在哪（[`super::Begin::place`]）。
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Place {
    /// 仓库的目录
    #[default]
    Here,
    /// 新开工作树和这个分支
    New(NewWorktree),
    /// 已有的工作树的目录
    Tree(String),
}

/// 选着的。
#[derive(Clone, Default, PartialEq)]
pub(super) enum Spot {
    #[default]
    Here,
    New,
    /// 已有的工作树：目录、分支
    Tree(String, String),
}

/// 「在哪里工作」用不用得上：`repo` 选的是仓库，`can` 主机的 kuaid 认不认得 `worktree`（没连着是
/// None）。断线时不知道认不认得：已经选了工作树的（`chosen`）照样留着，启动时会重连、连不上就报错，
/// 不悄悄换成仓库的目录。
fn place_shown(repo: bool, can: Option<bool>, chosen: bool) -> bool {
    repo && can.unwrap_or(chosen)
}

/// 新工作树默认的分支名：`kuai/月日-时分`。
pub(super) fn default_branch() -> String {
    format!("kuai/{}", chrono::Local::now().format("%m%d-%H%M"))
}

/// 新工作树的分支名输入框：灰着写默认名 `default`。
pub(super) fn branch_input(default: &str, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    let placeholder = tf!("留空使用 {value}", value = default);
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
}

impl NewSession {
    /// 选着的是仓库（不是随便一个目录），主机的 kuaid 认得 `worktree`。
    fn place_on(&self, cx: &App) -> bool {
        let Some(entry) = &self.repo else {
            return false;
        };
        let app = self.app.read(cx);
        let can = (app.live_conn(&self.target())).map(|conn| conn.can(CAP_WORKTREE));
        place_shown(
            scope::candidates(app, &self.host).contains(entry),
            can,
            self.spot != Spot::Here,
        )
    }

    /// 这次开在哪。
    pub(super) fn place(&self, cx: &App) -> Place {
        if !self.place_on(cx) {
            return Place::Here;
        }
        match &self.spot {
            Spot::Here => Place::Here,
            Spot::New => Place::New(NewWorktree {
                branch: self.branch_name(cx),
                base: self.base,
            }),
            Spot::Tree(path, _) => Place::Tree(path.clone()),
        }
    }

    /// 换了仓库：回到当前目录，工作树重新读。
    pub(super) fn reset_place(&mut self) {
        self.spot = Spot::Here;
        self.trees = None;
        self.trees_asked = None;
    }

    /// 新工作树的分支名：没填是输入框里灰着的默认名。
    fn branch_name(&self, cx: &App) -> String {
        match self.branch.read(cx).value().trim() {
            "" => self.branch_default.clone(),
            typed => typed.to_string(),
        }
    }

    /// 仓库的工作树设置（存在会话所在的主机上）。
    fn setup(&self, cx: &App) -> WorktreeSetup {
        let (Some(entry), app) = (&self.repo, self.app.read(cx)) else {
            return WorktreeSetup::default();
        };
        (app.machine(&self.target()))
            .map(|machine| machine.store.worktree_of(&entry.path, machine.windows))
            .unwrap_or_default()
    }

    /// 读仓库的工作树。
    fn load_trees(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.repo.clone() else {
            return;
        };
        let Some(conn) = self.app.read(cx).live_conn(&self.target()) else {
            return;
        };
        let list = conn.worktree_list(&entry.path);
        cx.spawn(async move |this, cx| {
            let rows = list.await;
            this.update(cx, |this, cx| {
                match rows {
                    // 读的这一会儿换了仓库：不用
                    Ok(rows) if this.repo.as_ref() == Some(&entry) => {
                        this.trees = Some((entry, rows));
                    }
                    Ok(_) => {}
                    Err(err) => log::warn!("读取工作树列表失败：{err:#}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 没读过的读一次：摆出来时、换了仓库、连上以后画的时候叫。
    pub(super) fn sync_trees(&mut self, cx: &mut Context<Self>) {
        if !self.place_on(cx) || self.trees_asked == self.repo {
            return;
        }
        // 没连着读不了：不记成读过，连上后重画再来
        if self.app.read(cx).live_conn(&self.target()).is_none() {
            return;
        }
        self.trees_asked = self.repo.clone();
        self.load_trees(cx);
    }

    /// 「位置」一节：当前目录、新工作树、现有的工作树。主机不认得 `worktree`、选的不是仓库时没有。
    pub(super) fn render_places(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.place_on(cx) {
            return None;
        }
        let entry = self.repo.as_ref()?;
        let view = cx.entity().downgrade();
        let pick = |spot: Spot| {
            let view = view.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                view.update(cx, |this, cx| this.pick_spot(spot.clone(), window, cx))
                    .ok();
            }
        };
        let branch = self.look(entry, cx).map(|look| look.branch);
        let small = branch.unwrap_or_else(|| entry.path.clone().into());
        let (here, new) = (self.spot == Spot::Here, self.spot == Spot::New);
        let mut rows = vec![
            parts::choice("place-here", tr("当前目录"), small, (here, true), cx)
                .test_support()
                .on_click(pick(Spot::Here))
                .into_any_element(),
            parts::choice(
                "place-new",
                tr("新工作树"),
                tr("在单独的目录中修改"),
                (new, true),
                cx,
            )
            .test_support()
            .on_click(pick(Spot::New))
            .into_any_element(),
        ];
        // 现有的摆前几个，选着的总在里面，别的在后面的菜单里
        let trees = self.listed_trees();
        let mut more = Vec::new();
        let mut room = TREES;
        for (index, tree) in trees.iter().enumerate() {
            let on = matches!(&self.spot, Spot::Tree(path, _)
                if fr_core::worktree::same_path(path, &tree.path));
            let spot = Spot::Tree(tree.path.clone(), tree.branch.clone());
            if room == 0 && !on {
                more.push((tree_name(tree), spot));
                continue;
            }
            room = room.saturating_sub(1);
            let tip = tree.path.clone();
            rows.push(
                parts::choice(
                    ("place-tree", index),
                    tree_name(tree),
                    self.tree_small(tree, cx),
                    (on, true),
                    cx,
                )
                .test_support()
                .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                .on_click(pick(spot))
                .into_any_element(),
            );
        }
        let more = (!more.is_empty()).then(|| {
            Button::new("place-more")
                .ghost()
                .small()
                .mt(px(4.))
                .label(tf!("其他工作树（{n}）", n = more.len().to_string()))
                .dropdown_caret(true)
                .dropdown_menu(move |menu, _, _| {
                    let menu = ui::long_menu(menu.min_w(px(220.)), more.len(), 320.);
                    more.iter().fold(menu, |menu, (name, spot)| {
                        let (view, spot) = (view.clone(), spot.clone());
                        menu.item(PopupMenuItem::new(name.clone()).on_click(
                            move |_, window, cx| {
                                view.update(cx, |this, cx| {
                                    this.pick_spot(spot.clone(), window, cx)
                                })
                                .ok();
                            },
                        ))
                    })
                })
        });
        Some(
            v_flex()
                .items_start()
                .child(parts::choices(rows).w_full())
                .children(more)
                .when(new, |el| el.child(self.render_new_tree(cx)))
                .into_any_element(),
        )
    }

    fn pick_spot(&mut self, spot: Spot, window: &mut Window, cx: &mut Context<Self>) {
        let new = spot == Spot::New;
        self.spot = spot;
        self.menu.reset_files();
        match new {
            true => (self.branch).update(cx, |input, cx| input.focus(window, cx)),
            false => self.focus_input(window, cx),
        }
        cx.notify();
    }

    /// 读到的、能选的工作树：主工作树就是「当前目录」，目录没了的不列。
    fn listed_trees(&self) -> Vec<Row> {
        match &self.trees {
            Some((of, rows)) if Some(of) == self.repo.as_ref() => (rows.iter())
                .filter(|row| !row.main && !row.gone)
                .cloned()
                .collect(),
            _ => Vec::new(),
        }
    }

    /// 现有工作树下面的小字：有几个会话、几个文件没提交，都没有写「现有工作树」。
    fn tree_small(&self, tree: &Row, cx: &App) -> String {
        let machine = self.target();
        let sessions = cx.try_global::<BoardHandle>().map_or(0, |board| {
            board.0.read(cx).sessions_in(&machine, &tree.path, "")
        });
        match (sessions, tree.changed) {
            (0, 0) => tr("现有工作树").to_string(),
            (0, n) => tf!("{n} 个文件未提交", n = n.to_string()),
            (n, _) => tf!("{n} 个会话", n = n.to_string()),
        }
    }

    /// 新工作树要填的：分支、基于哪个提交，下面一行小字写建在哪、准备什么。
    fn render_new_tree(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let setup = self.setup(cx);
        let branch = self.branch_name(cx);
        let entry_path = self.repo.as_ref().map_or("", |entry| entry.path.as_str());
        let path = match setup.dir.is_empty() {
            true => fr_core::worktree::default_path(entry_path, &branch),
            false => fr_core::worktree::in_dir(&setup.dir, &branch),
        };
        let mut notes = vec![tf!("位置 {path}", path)];
        if !setup.prep.is_empty() {
            notes.push(tf!("准备：{command}", command = setup.prep.as_str()));
        }
        if !setup.copy.is_empty() {
            notes.push(tf!("复制：{files}", files = setup.copy.join("、")));
        }
        let base_name = |base: WorktreeBase| match base {
            WorktreeBase::Head => tr("仓库检出的提交"),
            WorktreeBase::Remote => tr("远程默认分支的最新提交（先获取）"),
        };
        let (view, now) = (cx.entity().downgrade(), self.base);
        let base = Button::new("place-base")
            .ghost()
            .small()
            .label(base_name(now))
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                [WorktreeBase::Head, WorktreeBase::Remote]
                    .into_iter()
                    .fold(menu, |menu, base| {
                        let view = view.clone();
                        menu.item(
                            PopupMenuItem::new(base_name(base))
                                .checked(base == now)
                                .on_click(move |_, _, cx| {
                                    view.update(cx, |this, cx| {
                                        this.base = base;
                                        cx.notify();
                                    })
                                    .ok();
                                }),
                        )
                    })
            });
        let label = |text: &'static str| div().flex_none().text_color(muted).child(text);
        v_flex()
            .w_full()
            .mt(px(8.))
            .gap(px(6.))
            .child(
                h_flex()
                    .w_full()
                    .min_h(px(34.))
                    .pl(px(12.))
                    .pr(px(6.))
                    .gap(px(10.))
                    .rounded(px(10.))
                    .bg(hover)
                    .text_size(fonts::chat_px(13.))
                    .child(label(tr("分支")))
                    .child(
                        div().flex_1().min_w(px(120.)).child(
                            Input::new(&self.branch)
                                .appearance(false)
                                .bordered(false)
                                .small()
                                .px_0(),
                        ),
                    )
                    .child(label(tr("基于")))
                    .child(base),
            )
            .child(
                div()
                    .px(px(12.))
                    .text_size(fonts::chat_px(12.))
                    .text_color(ui::tones(cx).dim)
                    .whitespace_normal()
                    .child(notes.join(" · ")),
            )
    }
}

/// 工作树的名字：检出的分支，分离的 HEAD 写目录名。
fn tree_name(tree: &Row) -> String {
    match tree.branch.is_empty() {
        true => short_dir(&tree.path),
        false => tree.branch.clone(),
    }
}

/// 目录的最后一段（工作树没有分支时写它）。
fn short_dir(path: &str) -> String {
    let path = path.trim_end_matches(['/', '\\']);
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
}

#[cfg(test)]
mod tests {
    use super::place_shown;

    #[test]
    fn 断线时已经选了的工作树不悄悄换成仓库的目录() {
        assert!(place_shown(true, Some(true), false));
        assert!(!place_shown(true, Some(false), true), "kuaid 不认得工作树");
        assert!(!place_shown(false, Some(true), true), "不是仓库");
        assert!(place_shown(true, None, true), "断线：选了的留着");
        assert!(!place_shown(true, None, false), "断线：没选的不显示");
    }
}
