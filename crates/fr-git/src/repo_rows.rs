//! 「管理此主机 → 仓库」里一个仓库和它的子仓库的那几行。
//!
//! 仓库那一行：小箭头（有子仓库才有，悬停写几个）、名字和路径（映射到本机的后面写本机的路径）、它在哪些
//! 工作区里、几个会话、分支、改动数，最后「⋯」和右键是同一个菜单。展开的子仓库排在下面，缩进一格。各格占
//! 固定的宽度，没有的也留着位置，所以各行对得齐；窗口窄时不列分支。

use std::rc::Rc;

use fr_core::i18n::tr;
use fr_core::tf;
use fr_term::term_board::TermState;
use fr_ui::app_state::AppState;
use fr_ui::lay::Look;
use fr_ui::settings::RepoEntry;
use fr_ui::{prefs, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::repo::Summary;
use crate::repo_scan::{Scanned, sub_entry, sub_name};

/// 各格的宽度：工作区、会话、分支、改动、「⋯」
const SPACES: f32 = 148.;
const TERMS: f32 = 70.;
const BRANCH: f32 = 140.;
const CHANGES: f32 = 84.;
const MORE: f32 = 28.;
/// 名字和路径最窄缩到这么宽
const NAME_MIN: f32 = 120.;
/// 窗口窄于这个宽度时不列分支
pub const COMPACT_BELOW: f32 = 1100.;

/// 一页上各行怎么分列（同一页的行一样，才对得齐）。
#[derive(Clone, Copy)]
pub struct Columns {
    /// 有仓库开着终端时才留「几个会话」那一格
    terms: bool,
    /// 窗口窄
    compact: bool,
    /// 有仓库带子仓库时才留箭头那一格
    folds: bool,
}

impl Columns {
    pub fn for_blocks(blocks: &[Block], compact: bool) -> Self {
        Self {
            terms: blocks.iter().any(|block| block.terms.is_some()),
            compact,
            folds: (blocks.iter()).any(|block| {
                let scanned = block.scanned.as_ref();
                scanned.is_some_and(|one| one.subs.as_ref().is_some_and(|subs| !subs.is_empty()))
            }),
        }
    }
}

/// 点了一行里的什么：在哪个页面上由调用的地方决定做什么。
pub(crate) type OnEntry<T> = Rc<dyn Fn(&mut T, RepoEntry, &mut Window, &mut Context<T>)>;

/// 「⋯」、右键菜单。参数是那一行的仓库（子仓库那一行是子仓库）和它是不是子仓库。
pub type MenuFor =
    Rc<dyn Fn(PopupMenu, RepoEntry, bool, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

/// 一个仓库要画的东西。
pub struct Block {
    pub entry: RepoEntry,
    pub name: SharedString,
    /// 读到的子仓库、分支、改动数
    pub scanned: Option<Scanned>,
    /// 子仓库显示的名字（和 `scanned` 里的子仓库一一对应，起过名字的用起的名字），见 [`sub_names`]
    pub sub_names: Vec<SharedString>,
    /// 还在读
    pub loading: bool,
    /// 那台服务器没连着：读不了
    pub offline: bool,
    /// 子仓库收起了
    pub folded: bool,
    /// 这个仓库的会话：几个、最要紧的那个的状态（有新回复、运行中、空闲），有没有要人处理的
    pub terms: Option<(usize, TermState, bool)>,
    /// 映射到了本机的哪里
    pub local: Option<String>,
    /// 它在哪些工作区里（点了改）
    pub spaces: AnyElement,
}

/// 一行里能点的几样。
pub struct Handlers<T> {
    pub open: OnEntry<T>,
    pub fold: OnEntry<T>,
    /// 点会话个数
    pub terms: OnEntry<T>,
    pub menu: MenuFor,
}

/// 画一个仓库和它下面的子仓库。`key` 让每一行的元素 id 不重；`columns` 见 [`Columns`]。
pub fn render_block<T: 'static>(
    key: usize,
    block: Block,
    columns: Columns,
    handlers: &Handlers<T>,
    cx: &mut Context<T>,
) -> AnyElement {
    let look = Look::of(cx);
    let subs: Vec<String> = (block.scanned.as_ref())
        .and_then(|scanned| scanned.subs.clone())
        .unwrap_or_default();
    let unfolded = !subs.is_empty() && !block.folded;
    let own = block.scanned.as_ref().and_then(Scanned::own).cloned();
    let entry = block.entry.clone();
    // 没找全（子仓库太多）：写「至少」，不当成全部
    let truncated = (block.scanned.as_ref()).is_some_and(|scanned| scanned.truncated);
    let caret = div()
        .id(("block-caret", key))
        .flex_none()
        .w(px(22.))
        .h(px(28.))
        .mr(px(-6.))
        .rounded(px(7.))
        .flex()
        .items_center()
        .justify_center()
        .text_color(look.muted)
        .when(!subs.is_empty(), |caret| {
            let (fold, entry, n) = (handlers.fold.clone(), entry.clone(), subs.len());
            caret
                .cursor_pointer()
                .hover(move |s| s.bg(look.hover).text_color(look.fg))
                .child(ui::icon_small(match unfolded {
                    true => IconName::ChevronDown,
                    false => IconName::ChevronRight,
                }))
                .tooltip(move |window, cx| {
                    let text = match truncated {
                        true => tf!("至少 {n} 个子仓库", n),
                        false => tf!("{n} 个子仓库", n),
                    };
                    ui::tip(text, window, cx)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    fold(this, entry.clone(), window, cx)
                }))
        });
    let terms = block.terms.map(|(count, state, needs)| {
        let mark = match (needs, state) {
            (true, _) => Some(dot(cx.theme().warning).into_any_element()),
            (_, TermState::Waiting) => Some(dot(ui::tones(cx).fresh).into_any_element()),
            (_, TermState::Running) => Some(fr_ui::marks::sticks(13.).into_any_element()),
            _ => None,
        };
        let (go, entry) = (handlers.terms.clone(), entry.clone());
        h_flex()
            .id(("block-terms", key))
            .gap(px(5.))
            .cursor_pointer()
            .hover(move |s| s.text_color(look.fg).underline())
            .children(mark)
            .child(tf!("{n} 个会话", n = count))
            .tooltip(|window, cx| ui::tip(tr("在会话页中查看"), window, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                go(this, entry.clone(), window, cx)
            }))
    });
    let menu = {
        let (menu, entry) = (handlers.menu.clone(), entry.clone());
        // 行本身点了是打开仓库：按下的事件到这里为止
        div()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Button::new(("block-more", key))
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::Ellipsis).text_color(look.muted))
                    .tooltip(tr("更多"))
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |popup, window, cx| {
                        menu(popup, entry.clone(), false, window, cx)
                    }),
            )
    };
    let head = Line {
        id: ("block-row", key).into(),
        entry: block.entry.clone(),
        sub: false,
        name: block.name.clone(),
        path: block.entry.path.clone(),
        local: block.local,
        spaces: Some(block.spaces),
        terms: terms.map(|terms| terms.into_any_element()),
        state: own,
        loading: block.loading,
        offline: block.offline,
        menu: Some(menu.into_any_element()),
    };
    let head = head.draw(
        columns.folds.then(|| caret.into_any_element()),
        columns,
        handlers,
        cx,
    );
    let rows = subs
        .iter()
        .enumerate()
        .filter(|_| unfolded)
        .map(|(at, relative)| {
            let state = (block.scanned.as_ref())
                .and_then(|scanned| scanned.states.get(relative))
                .cloned();
            let name = (block.sub_names.get(at).cloned())
                .unwrap_or_else(|| sub_name(relative).to_string().into());
            let line = Line {
                id: ("sub-row", key * 10_000 + at).into(),
                entry: sub_entry(&block.entry, relative),
                sub: true,
                name,
                path: relative.clone(),
                local: None,
                spaces: None,
                terms: None,
                state,
                loading: block.loading,
                offline: block.offline,
                menu: None,
            };
            line.draw(None, columns, handlers, cx)
        });
    let rows: Vec<AnyElement> = rows.collect();
    v_flex()
        .w_full()
        .child(head)
        .children(rows)
        .into_any_element()
}

fn dot(color: Hsla) -> Div {
    div().flex_none().size(px(7.)).rounded_full().bg(color)
}

/// 一行。
struct Line {
    id: ElementId,
    entry: RepoEntry,
    sub: bool,
    name: SharedString,
    path: String,
    local: Option<String>,
    spaces: Option<AnyElement>,
    terms: Option<AnyElement>,
    state: Option<Summary>,
    loading: bool,
    offline: bool,
    menu: Option<AnyElement>,
}

impl Line {
    fn draw<T: 'static>(
        self,
        caret: Option<AnyElement>,
        columns: Columns,
        handlers: &Handlers<T>,
        cx: &mut Context<T>,
    ) -> AnyElement {
        let look = Look::of(cx);
        let (open, menu) = (handlers.open.clone(), handlers.menu.clone());
        let (open_entry, menu_entry, sub) = (self.entry.clone(), self.entry, self.sub);
        let cell = |width: f32| {
            h_flex()
                .flex_none()
                .w(ui::text_px(width))
                .justify_end()
                .whitespace_nowrap()
                .text_size(ui::text_px(12.5))
                .text_color(look.muted)
        };
        let (branch, changes) = said(self.state.as_ref(), self.loading, self.offline);
        let small = h_flex()
            .min_w_0()
            .gap(px(8.))
            .text_size(ui::text_px(12.))
            .text_color(look.muted)
            .child(ui::clipped("path", self.path).flex_shrink(1.))
            .children(self.local.map(|local| {
                h_flex()
                    .flex_shrink(1.)
                    .min_w_0()
                    .gap(px(4.))
                    .child(Icon::new(IconName::HardDrive).size(px(12.)).flex_none())
                    .child(ui::clipped("local", local).text_ellipsis_start())
            }));
        prefs::list_row(self.id, cx)
            .cursor_pointer()
            .gap(px(10.))
            .pl(px(match (sub, columns.folds) {
                (true, _) => 40.,
                (false, true) => 8.,
                (false, false) => 16.,
            }))
            .children(caret)
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(NAME_MIN))
                    .child(ui::clipped("name", self.name).text_size(ui::text_px(13.5)))
                    .child(small),
            )
            .child(
                h_flex()
                    .flex_none()
                    .w(px(SPACES))
                    .overflow_hidden()
                    .children(self.spaces),
            )
            .when(columns.terms, |row| {
                row.child(cell(TERMS).children(self.terms))
            })
            .when(!columns.compact, |row| {
                row.child(
                    cell(BRANCH)
                        .children(branch.map(|branch| ui::clipped("branch", branch).max_w_full())),
                )
            })
            .child(cell(CHANGES).children(changes))
            .child(div().flex_none().w(px(MORE)).children(self.menu))
            .on_click(
                cx.listener(move |this, _, window, cx| open(this, open_entry.clone(), window, cx)),
            )
            .context_menu(move |popup, window, cx| menu(popup, menu_entry.clone(), sub, window, cx))
            .into_any_element()
    }
}

/// 一个仓库下面各个子仓库显示的名字：给子仓库起过名字的（标签页右键「重命名…」）用起的名字，
/// 没起过的是目录名。
pub fn sub_names(app: &AppState, root: &RepoEntry, scanned: Option<&Scanned>) -> Vec<SharedString> {
    scanned
        .and_then(|scanned| scanned.subs.as_ref())
        .map(|subs| {
            subs.iter()
                .map(|relative| app.repo_name(&sub_entry(root, relative)))
                .collect()
        })
        .unwrap_or_default()
}

/// 分支、改动两格写什么。还没读到的空着（在读时写「…」）；那台没连着写「未连接」。
fn said(
    state: Option<&Summary>,
    loading: bool,
    offline: bool,
) -> (Option<SharedString>, Option<SharedString>) {
    match state {
        Some(state) if state.error.is_some() => (None, Some(tr("无法读取").into())),
        Some(state) => {
            let branch = match (&state.branch, &state.head) {
                (Some(branch), _) => branch.clone().into(),
                // 分离的 HEAD：写提交号的前几位
                (None, Some(head)) => head.chars().take(8).collect::<String>().into(),
                (None, None) => tr("暂无提交").into(),
            };
            let changes = match state.changes {
                0 => tr("无改动").into(),
                n => tf!("{n} 个改动", n).into(),
            };
            (Some(branch), Some(changes))
        }
        None if offline => (None, Some(tr("未连接").into())),
        None if loading => (None, Some("…".into())),
        None => (None, None),
    }
}
