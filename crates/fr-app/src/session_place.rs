//! 新建会话页的「位置」：当前目录、新工作树。新工作树由主机上的 kuaid 按仓库的设置建好、拷文件、运行准备
//! 命令（见 `kuaid/src/worktree.rs`）。只有仓库有，主机的 kuaid 要认得 `worktree`。已经有的工作树在 Git 页
//! 「在此新建终端」。

use fr_core::i18n::tr;
use fr_core::protocol::CAP_WORKTREE;
use fr_core::store::WorktreeSetup;
use fr_core::tasks::WorktreeBase;
use fr_core::tf;
use fr_core::worktree::NewWorktree;
use fr_ui::ui::Faces as _;
use fr_ui::{fonts, ui};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::NewSession;
use crate::workspace::scope;

/// 会话开在哪（[`super::Begin::place`]）。
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Place {
    /// 仓库的目录
    #[default]
    Here,
    /// 新开工作树和这个分支
    New(NewWorktree),
}

/// 选着的。
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Spot {
    #[default]
    Here,
    New,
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
        match self.spot {
            Spot::New if self.place_on(cx) => Place::New(NewWorktree {
                branch: self.branch_name(cx),
                base: self.base,
            }),
            _ => Place::Here,
        }
    }

    /// 换了仓库：回到当前目录。
    pub(super) fn reset_place(&mut self) {
        self.spot = Spot::Here;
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

    /// 选了新工作树的：它建在哪。
    pub(super) fn new_tree_path(&self, cx: &App) -> Option<String> {
        let entry = (self.repo.as_ref()).filter(|_| self.spot == Spot::New)?;
        if !self.place_on(cx) {
            return None;
        }
        let (setup, branch) = (self.setup(cx), self.branch_name(cx));
        Some(match setup.dir.is_empty() {
            true => fr_core::worktree::default_path(&entry.path, &branch),
            false => fr_core::worktree::in_dir(&setup.dir, &branch),
        })
    }

    /// 「位置」：当前目录、新工作树。主机不认得 `worktree`、选的不是仓库时没有。
    pub(super) fn render_places(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.place_on(cx) {
            return None;
        }
        let seg = |id: &'static str, label: &'static str, spot: Spot| {
            let on = self.spot == spot;
            ui::seg(id, label, on, cx)
                .test_support()
                .aria_selected(on)
                .when(!on, |el| {
                    el.on_click(
                        cx.listener(move |this, _, window, cx| this.pick_spot(spot, window, cx)),
                    )
                })
        };
        let here = seg("place-here", tr("当前目录"), Spot::Here);
        let new = seg("place-new", tr("新工作树"), Spot::New);
        Some(
            v_flex()
                .flex_none()
                .w_full()
                .mt(px(12.))
                .items_center()
                .child(ui::segs(cx).child(here).child(new))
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

    /// 选新工作树时展开的一行：分支、基于哪个提交。
    pub(super) fn render_new_tree(&self, cx: &mut Context<Self>) -> Option<Div> {
        self.new_tree_path(cx)?;
        let muted = cx.theme().muted_foreground;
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
        let row = h_flex()
            .w_full()
            .min_h(px(34.))
            .pl(px(12.))
            .pr(px(6.))
            .gap(px(10.))
            .rounded(px(10.))
            .card_face(cx)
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
            .child(base);
        Some(row)
    }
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
