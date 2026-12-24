//! 新建会话页的「在哪里工作」：当前目录、新工作树、已有的工作树。新工作树由主机上的 kuaid 按仓库的
//! 设置建好、拷文件、运行准备命令（见 `kuaid/src/worktree.rs`）。只有仓库有，主机的 kuaid 要认得
//! `worktree`。

use fr_chat::chat::picker;
use fr_core::i18n::{tr, tr_key};
use fr_core::protocol::CAP_WORKTREE;
use fr_core::store::WorktreeSetup;
use fr_core::tasks::WorktreeBase;
use fr_core::tf;
use fr_core::worktree::{NewWorktree, Row};
use fr_term::term_board::BoardHandle;
use fr_ui::{fonts, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::radio::Radio;
use gpui_kit::component::{ActiveTheme as _, Icon, Selectable, Sizable as _, h_flex, v_flex};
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
    /// 已有的工作树的目录
    Tree(String),
}

/// 弹层里选着的。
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

    /// 读仓库的工作树（弹层打开时）。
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

    /// 仓库后面的「在哪里工作」：平时写分支，选了新工作树写「新工作树 分支名」。主机不认得
    /// `worktree`、不是仓库的是 None（照旧只写分支）。
    pub(super) fn render_place(
        &self,
        branch: Option<SharedString>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.place_on(cx) {
            return None;
        }
        let primary = cx.theme().primary;
        let content = match &self.spot {
            Spot::Here => h_flex()
                .gap(px(6.))
                .child(Icon::new(IconName::GitBranch).size(px(13.)))
                .children(branch.clone())
                .when(branch.is_none(), |el| el.child(tr("当前目录"))),
            Spot::New => h_flex()
                .gap(px(6.))
                .text_color(primary)
                .child(Icon::new(IconName::Plus).size(px(13.)))
                .child(tr("新工作树"))
                .child(div().font_family(fonts::mono()).child(self.branch_name(cx))),
            Spot::Tree(path, name) => h_flex()
                .gap(px(6.))
                .child(Icon::new(IconName::GitBranch).size(px(13.)))
                .child(match name.is_empty() {
                    true => short_dir(path),
                    false => name.clone(),
                }),
        };
        let view = cx.entity().downgrade();
        let opened = view.clone();
        let popover = Popover::new("new-place")
            .anchor(Anchor::TopLeft)
            .p_0()
            .when(self.spot == Spot::New, |popover| {
                popover.track_focus(&self.branch.focus_handle(cx))
            })
            .on_open_change(move |open, _, cx| {
                if *open {
                    opened.update(cx, |this, cx| this.load_trees(cx)).ok();
                }
            })
            .trigger(Chip::new(
                "new-place-chip",
                content.into_any_element(),
                (self.spot == Spot::New).then_some(primary),
            ))
            .content(move |_, window, cx| {
                let popover = cx.entity();
                place_menu(&view, &popover, window, cx)
            });
        Some(popover.into_any_element())
    }
}

/// 仓库后面点开弹层的小块（和仓库那块一样大小）：位置、运行环境。
#[derive(IntoElement)]
pub(super) struct Chip {
    id: &'static str,
    content: AnyElement,
    open: bool,
    /// 选了和平时不一样的：字是这个颜色，悬停也不变
    marked: Option<Hsla>,
    tip: Option<SharedString>,
    label: String,
}

impl Chip {
    pub(super) fn new(id: &'static str, content: AnyElement, marked: Option<Hsla>) -> Self {
        Self {
            id,
            content,
            open: false,
            marked,
            tip: None,
            label: String::new(),
        }
    }

    pub(super) fn tip(mut self, tip: SharedString) -> Self {
        self.tip = Some(tip);
        self
    }

    pub(super) fn label(mut self, label: String) -> Self {
        self.label = label;
        self
    }
}

impl Selectable for Chip {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for Chip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (fg, muted, hover) = (theme.foreground, theme.muted_foreground, theme.list_hover);
        h_flex()
            .id(self.id)
            .test_support()
            .when(!self.label.is_empty(), |el| el.aria_label(self.label))
            .min_w_0()
            .h(px(28.))
            .px(px(8.))
            .gap(px(6.))
            .rounded(px(8.))
            .cursor_pointer()
            .whitespace_nowrap()
            .text_color(self.marked.unwrap_or(muted))
            .when(self.open, |el| el.bg(hover))
            .hover(move |s| match self.marked {
                Some(_) => s.bg(hover),
                None => s.bg(hover).text_color(fg),
            })
            .when_some(self.tip, |el, tip| {
                el.tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
            })
            .child(self.content)
            .child(Icon::new(IconName::ChevronDown).size(px(13.)).flex_none())
    }
}

/// 弹层：当前目录、新工作树（分支、基于、位置和准备）、已有的工作树。选当前目录、已有的工作树关弹层；
/// 选新工作树留着填分支。
fn place_menu(
    view: &WeakEntity<NewSession>,
    popover: &Entity<PopoverState>,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(entity) = view.upgrade() else {
        return div().into_any_element();
    };
    let this = entity.read(cx);
    let spot = this.spot.clone();
    let base = this.base;
    let machine = this.target();
    let entry = this.repo.clone();
    let current = (this.branch_of.as_ref())
        .zip(entry.as_ref())
        .and_then(|(branch_of, entry)| branch_of(entry, cx))
        .filter(|branch| !branch.is_empty());
    let trees: Vec<Row> = match &this.trees {
        Some((of, rows)) if Some(of) == entry.as_ref() => (rows.iter())
            .filter(|row| !row.main && !row.gone)
            .cloned()
            .collect(),
        _ => Vec::new(),
    };
    let pick = |picked: Spot| {
        let (view, popover) = (view.clone(), popover.clone());
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            let new = picked == Spot::New;
            view.update(cx, |this, cx| {
                this.spot = picked.clone();
                this.menu.reset_files();
                if new {
                    this.branch.update(cx, |input, cx| input.focus(window, cx));
                }
                cx.notify();
            })
            .ok();
            if !new {
                popover.update(cx, |popover, cx| popover.dismiss(window, cx));
            }
        }
    };
    let trail = |sub: Option<SharedString>, on: bool, cx: &App| {
        h_flex()
            .ml_auto()
            .flex_none()
            .gap(px(6.))
            .children(sub.map(|sub| picker::sub(sub, cx)))
            .when(on, |el| el.child(picker::check(cx)))
    };
    let mut rows = v_flex().p(px(6.)).gap(px(2.));
    let here = spot == Spot::Here;
    rows = rows.child(
        picker::row("place-here", true, here, cx)
            .test_support()
            .child(Icon::new(IconName::GitBranch).size(px(13.)))
            .child(tr("当前目录"))
            .child(trail(current, here, cx))
            .on_click(pick(Spot::Here)),
    );
    let new = spot == Spot::New;
    rows = rows.child(
        picker::row("place-new", true, new, cx)
            .test_support()
            .child(Icon::new(IconName::Plus).size(px(13.)))
            .child(tr("新工作树"))
            .child(trail(None, new, cx))
            .on_click(pick(Spot::New)),
    );
    if new {
        rows = rows.child(new_form(view, this, base, cx));
    }
    let mut menu = v_flex()
        .w(px(380.))
        .child(picker::column_head(tr("位置"), None, cx))
        .child(rows);
    if !trees.is_empty() {
        let board = cx.try_global::<BoardHandle>().map(|board| board.0.clone());
        let items: Vec<AnyElement> = (trees.iter().enumerate())
            .map(|(index, tree)| {
                let sessions = (board.as_ref()).map_or(0, |board| {
                    board.read(cx).sessions_in(&machine, &tree.path, "")
                });
                let sub: Option<SharedString> = match (sessions, tree.changed) {
                    (0, 0) => None,
                    (0, n) => Some(tf!("{n} 个文件未提交", n = n.to_string()).into()),
                    (n, _) => Some(tf!("{n} 个会话", n = n.to_string()).into()),
                };
                let on = matches!(&spot, Spot::Tree(path, _)
                    if fr_core::worktree::same_path(path, &tree.path));
                let name = match tree.branch.is_empty() {
                    true => short_dir(&tree.path),
                    false => tree.branch.clone(),
                };
                let tip = tree.path.clone();
                picker::row(("place-tree", index), true, on, cx)
                    .test_support()
                    .child(Icon::new(IconName::GitBranch).size(px(13.)).flex_none())
                    .child(div().min_w_0().truncate().child(name))
                    .child(trail(sub, on, cx))
                    .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                    .on_click(pick(Spot::Tree(tree.path.clone(), tree.branch.clone())))
                    .into_any_element()
            })
            .collect();
        menu = menu
            .child(picker::column_head(tr("现有工作树"), None, cx).border_t_1())
            .child(
                v_flex()
                    .id("place-trees")
                    .p(px(6.))
                    .gap(px(2.))
                    .max_h(px(240.))
                    .overflow_y_scroll()
                    .children(items),
            );
    }
    menu.into_any_element()
}

/// 新工作树下面填的：分支、基于，一行小字写建在哪、准备什么。
fn new_form(view: &WeakEntity<NewSession>, this: &NewSession, base: WorktreeBase, cx: &App) -> Div {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let label = |text: &'static str| {
        div()
            .text_size(fonts::chat_px(12.))
            .text_color(muted)
            .child(tr(text))
    };
    let pick_base = |picked: WorktreeBase| {
        let view = view.clone();
        move |_: &bool, _: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| {
                this.base = picked;
                cx.notify();
            })
            .ok();
        }
    };
    let setup = this.setup(cx);
    let branch = this.branch_name(cx);
    let entry_path = this.repo.as_ref().map_or("", |entry| entry.path.as_str());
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
    v_flex()
        .pl(px(31.))
        .pr(px(10.))
        .pt(px(4.))
        .pb(px(8.))
        .gap(px(4.))
        .child(label(tr_key("分支")))
        .child(Input::new(&this.branch).small())
        .child(label(tr_key("基于")).mt(px(6.)))
        .child(
            Radio::new("place-base-head")
                .label(tr("仓库检出的提交"))
                .checked(base == WorktreeBase::Head)
                .on_click(pick_base(WorktreeBase::Head)),
        )
        .child(
            Radio::new("place-base-remote")
                .label(tr("远程默认分支的最新提交（先获取）"))
                .checked(base == WorktreeBase::Remote)
                .on_click(pick_base(WorktreeBase::Remote)),
        )
        .child(
            div()
                .mt(px(6.))
                .text_size(fonts::chat_px(12.))
                .text_color(ui::tones(cx).dim)
                .whitespace_normal()
                .child(notes.join(" · ")),
        )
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
