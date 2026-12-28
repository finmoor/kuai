//! 仓库页里几块的大小，和改它们的分隔条：侧栏的宽度、本地修改里文件列表的宽度、提交列表和下面
//! 详情的比例（详情里还有两条竖的）、比较页左边一栏的宽度。
//!
//! 大小存在设置里（所有标签页共用），拖分隔条时改，双击分隔条回到默认值。存的是用户拖出来的数；
//! 用的时候再按窗口现在的大小收一收（见 [`sizes`]），窗口变小了也不会把别的块挤没。
//!
//! 侧栏收起就整个藏起（同会话页，`docs/design/git-files/`）：把侧栏的分隔条往左拖到头，或者点
//! 标题栏左上角的按钮、按 Ctrl+Shift+B。存的宽度不动，展开时回到原来的宽度。
//!
//! 窄窗口逐级让位（`docs/design/narrow-and-changes/` 方向 A）：窗口窄于 1100 时侧栏自动藏起
//! （手动展开的在这次运行里保持展开，见 [`side_hidden`]）、文件列表最多 300；窄于 900 时文件列表
//! 最多 240、提交框收成一行；窄于 760 时文件列表和改动上下排；矮于 640 时提交框也收成一行。
//!
//! 并排对比再让一级（`docs/design/sandbox-1126/` 第 1 题方向 C）：本地修改页并排着看时，侧栏展开着
//! 改动区不足 680，侧栏也自动藏起（[`auto_hide`]）；藏了仍不足 560，暂以上下排显示
//! （[`super::diff_tools`] 的 `split_fits`）。
//!
//! 提交列表和详情（`docs/design/commit-files/规格.md`）：详情按比例分高，拖到顶上占满、拖到底下
//! 收成一条（[`Pane`]，只在这次运行里记着）。

use fr_core::i18n::tr;
use fr_ui::settings::Layout;
use fr_ui::ui;
use gpui_kit::component::resizable::{HandleEdge, resize_handle};
use gpui_kit::component::{ActiveTheme as _, InteractiveElementExt as _};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::RepoView;
use fr_ui::side_split::quiet_line;
pub(crate) use fr_ui::side_split::sidebar_open;

/// 哪一条分隔条。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Split {
    /// 侧栏的右边
    Sidebar,
    /// 本地修改里文件列表的右边
    ChangesList,
    /// 提交列表和下面详情之间
    DetailsShare,
    /// 提交详情里文件清单的右边
    CommitFiles,
    /// 提交详情「提交」一页里说明的右边
    CommitSaid,
    /// 比较页左边一栏的右边
    DetailsWidth,
}

/// 提交列表和详情怎么分：各占几成，还是一块占满、另一块收成一条。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Pane {
    #[default]
    Half,
    /// 详情占满，列表收成一条
    Max,
    /// 列表占满，详情收成一条
    Min,
}

/// 拖分隔条时带着走的东西：哪一条，和开始拖时存的侧栏宽度、详情的比例（拖到收起时还原成它）。
/// GPUI 按这个类型认是哪一种拖动；它自己不用画出来。
#[derive(Clone, Copy)]
pub(super) struct DragSplit(Split, Option<f32>);

impl Render for DragSplit {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// 窗口窄于这么多时侧栏自动藏起
pub(super) const AUTO_HIDE_BELOW: f32 = 1100.;
/// 窗口窄于这么多时本地修改的文件列表和改动上下排
pub(super) const STACK_BELOW: f32 = 760.;
/// 窗口窄于这么多（或者矮于 [`COMPACT_COMMIT_LOWER`]）时提交框收成一行
pub(super) const COMPACT_COMMIT_BELOW: f32 = 900.;
pub(super) const COMPACT_COMMIT_LOWER: f32 = 640.;
/// 本地修改页并排对比时，侧栏展开着改动区不足这么宽，侧栏自动藏起
pub(super) const SPLIT_HIDE_BELOW: f32 = 680.;
/// 并排对比时改动区不足这么宽（每侧不到一半），暂以上下排显示
pub(super) const SPLIT_MIN: f32 = 560.;
/// 拖侧栏的分隔条：离左边不到这么远就藏起
const COLLAPSE_AT: f32 = 100.;
pub(super) const CHANGES_LIST_DEFAULT: f32 = 300.;
/// 详情的比例没拖过时：各占一半
const DETAILS_SHARE: f32 = 0.5;
/// 提交列表至少留这么高（三行）
pub(super) const COMMIT_LIST_MIN: f32 = 102.;
/// 详情（连同下面让开的）至少这么高
pub(super) const DETAILS_MIN: f32 = 160. + super::SHEET_GAP;
/// 列表和详情之间的横条多高
pub(super) const DETAILS_BAR: f32 = 11.;
/// 拖横条：离顶上、底下不到这么远，就一块占满
const DETAILS_MAX_AT: f32 = 70.;
const DETAILS_MIN_AT: f32 = 90.;
/// 详情窄于这么多时，文件清单和改动不并排
pub(super) const COMMIT_SPLIT_BELOW: f32 = 560.;

/// 各块现在实际用的大小（逻辑像素）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Sizes {
    pub(crate) sidebar: f32,
    pub(crate) changes_list: f32,
    /// 提交详情那块面多宽，里面的文件清单、说明各多宽
    pub(crate) commit_pane: f32,
    pub(crate) commit_files: f32,
    pub(crate) commit_said: f32,
    pub(crate) details_width: f32,
}

/// 详情占几成：存着的，没拖过各占一半。
pub(super) fn details_share(layout: &Layout) -> f32 {
    layout
        .details_share
        .unwrap_or(DETAILS_SHARE)
        .clamp(0.05, 0.95)
}

/// 拖横条到离顶上 `at` 的地方，两块一共 `high` 高：怎么分，各占几成（收到两块都看得清）。
fn drag_details(at: f32, high: f32) -> (Pane, f32) {
    let pane = match at {
        at if at < DETAILS_MAX_AT => Pane::Max,
        at if at > high - DETAILS_MIN_AT => Pane::Min,
        _ => Pane::Half,
    };
    let room = (high - DETAILS_BAR).max(1.);
    let most = (room - DETAILS_MIN).max(COMMIT_LIST_MIN);
    let list = (at - DETAILS_BAR / 2.).clamp(COMMIT_LIST_MIN, most);
    (pane, 1. - (list / room).min(1.))
}

/// 该不该自动藏起（不看手动收起、展开）：窗口窄于 [`AUTO_HIDE_BELOW`]；或者本地修改页正并排着
/// 对比（`split`），侧栏展开着的话改动区不足 [`SPLIT_HIDE_BELOW`]。
pub(super) fn auto_hide(layout: &Layout, vw: f32, split: bool) -> bool {
    vw < AUTO_HIDE_BELOW
        || (split && changes_diff(layout, vw, sidebar_open(layout, vw)) < SPLIT_HIDE_BELOW)
}

/// 侧栏现在藏着：手动收起的，或者该自动藏起（见 [`auto_hide`]）、又没手动展开的。
pub fn side_hidden(layout: &Layout, vw: f32, split: bool) -> bool {
    layout.sidebar_collapsed || (auto_hide(layout, vw, split) && !layout.narrow_open)
}

/// 本地修改的文件列表多宽（侧栏占 `sidebar` 时）：右边至少留 300 看改动；窗口窄时再收一收
/// （存的宽度不动）。
fn changes_list(layout: &Layout, vw: f32, sidebar: f32) -> f32 {
    let cap = match vw {
        w if w < COMPACT_COMMIT_BELOW => 240.,
        w if w < AUTO_HIDE_BELOW => 300.,
        _ => f32::MAX,
    };
    let max = vw - sidebar - 300.;
    layout
        .changes_list
        .unwrap_or(CHANGES_LIST_DEFAULT)
        .min(cap)
        .clamp(220., max.max(220.))
}

/// 本地修改里右边的改动区多宽（侧栏占 `sidebar` 时）；文件列表和改动上下排时占满右边。
pub(super) fn changes_diff(layout: &Layout, vw: f32, sidebar: f32) -> f32 {
    match vw < STACK_BELOW {
        true => vw - sidebar,
        false => vw - sidebar - changes_list(layout, vw, sidebar),
    }
}

/// 按设置里存的数和窗口的大小算各块的大小。没拖过的用默认值（详情区按窗口的比例）；
/// 每一块都夹在「自己还看得清」和「别的块还看得清」之间。`split`：本地修改页正并排着对比
/// （侧栏据此让位，见 [`auto_hide`]）。
pub(super) fn sizes(layout: &Layout, viewport: Size<Pixels>, split: bool) -> Sizes {
    let vw = f32::from(viewport.width);
    let fit = |value: f32, min: f32, max: f32| value.clamp(min, max.max(min));
    // 侧栏：藏着时不占地方
    let sidebar = match side_hidden(layout, vw, split) {
        true => 0.,
        false => sidebar_open(layout, vw),
    };
    let main = vw - sidebar;
    let changes_list = changes_list(layout, vw, sidebar);
    // 提交详情：里面的两栏各自至少看得清
    let commit_pane = main - super::SHEET_GAP * 2.;
    let commit_files = fit(
        layout.commit_files.unwrap_or(340f32.min(commit_pane * 0.4)),
        180.,
        commit_pane - 320.,
    );
    let commit_said = fit(
        layout.commit_said.unwrap_or(520f32.min(commit_pane * 0.5)),
        280.,
        commit_pane - 260.,
    );
    // 比较页左边一栏：默认占窗口宽度的三成
    let details_width = fit(
        layout.details_width.unwrap_or((vw * 0.3).clamp(250., 380.)),
        200.,
        main - 260.,
    );
    Sizes {
        sidebar,
        changes_list,
        commit_pane,
        commit_files,
        commit_said,
        details_width,
    }
}

impl RepoView {
    /// 各块现在的大小。
    pub(super) fn sizes(&self, cx: &App) -> Sizes {
        sizes(
            &self.app.read(cx).settings.layout,
            self.content_viewport(),
            self.split_gives_way(cx),
        )
    }

    /// 本地修改页正并排着对比（设置开着、现在显示的是本地修改）：侧栏据此让位。
    pub(super) fn split_gives_way(&self, cx: &App) -> bool {
        self.page == super::Page::Git
            && self.mode == super::Mode::Changes
            && self.app.read(cx).settings.diff_split
    }

    /// 侧栏现在该不该自动藏起（窗口窄，或并排对比要地方）。
    fn auto_hide(&self, cx: &App) -> bool {
        auto_hide(
            &self.app.read(cx).settings.layout,
            f32::from(self.viewport.width),
            self.split_gives_way(cx),
        )
    }

    /// 窗口内容区扣掉底部的「输出」（开着时）：各块的大小按它算。
    pub(super) fn content_viewport(&self) -> Size<Pixels> {
        let mut viewport = self.viewport;
        viewport.height = (viewport.height - px(self.output_height())).max(px(0.));
        viewport
    }

    /// 一条分隔条：贴在它所属那一块的边上（那一块要是 `relative` 的）。拖动改大小，双击回到默认。
    pub(super) fn split_handle(&self, split: Split, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let sidebar = self.app.read(cx).settings.layout.sidebar;
        resize_handle::<DragSplit, DragSplit>(("split", split as usize), Axis::Horizontal)
            .with_appearance(quiet_line())
            .inside(HandleEdge::Trailing)
            .on_drag(DragSplit(split, sidebar), |drag, _, _, cx| {
                cx.new(|_| *drag)
            })
            .on_double_click(move |_, _, cx| {
                view.update(cx, |this, cx| this.reset_split(split, cx)).ok();
            })
    }

    /// 提交列表和详情之间的横条：中间一个小把手。拖动分高，双击各占一半。
    pub(super) fn details_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let share = self.app.read(cx).settings.layout.details_share;
        let theme = cx.theme();
        let (rest, hot) = (theme.border, theme.primary);
        div()
            .id("details-bar")
            .group("details-bar")
            .flex_none()
            .h(px(DETAILS_BAR))
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_row_resize()
            .test_support()
            .child(
                div()
                    .w(px(56.))
                    .h(px(3.))
                    .rounded(px(2.))
                    .bg(rest)
                    .group_hover("details-bar", move |bar| bar.bg(hot)),
            )
            .tooltip(|window, cx| ui::tip(tr("拖动调整，双击各占一半"), window, cx))
            .on_drag(DragSplit(Split::DetailsShare, share), |drag, _, _, cx| {
                cx.new(|_| *drag)
            })
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    this.reset_split(Split::DetailsShare, cx);
                }
            }))
    }

    /// 拖着横条走：`bounds` 是列表和详情一共占的地方。
    pub(super) fn drag_details(
        &mut self,
        event: &DragMoveEvent<DragSplit>,
        cx: &mut Context<Self>,
    ) {
        let DragSplit(split, before) = *event.drag(cx);
        if split != Split::DetailsShare {
            return;
        }
        let at = f32::from(event.event.position.y - event.bounds.top());
        let (pane, share) = drag_details(at, f32::from(event.bounds.size.height));
        // 一块占满时比例回到开始拖之前的：还原以后是原来的大小
        let share = match pane {
            Pane::Half => Some(share),
            Pane::Max | Pane::Min => before,
        };
        self.app.update(cx, |app, cx| {
            app.edit_layout(cx, |layout| layout.details_share = share)
        });
        self.set_details_pane(pane, cx);
    }

    /// 拖着分隔条走：按鼠标的位置改那一块的大小。`bounds` 是整个仓库页的范围。
    pub(super) fn drag_split(&mut self, event: &DragMoveEvent<DragSplit>, cx: &mut Context<Self>) {
        let DragSplit(split, sidebar_before) = *event.drag(cx);
        // 列表和详情那条按它们自己那块地方算，见 [`Self::drag_details`]
        if split == Split::DetailsShare {
            return;
        }
        let (pos, bounds) = (event.event.position, event.bounds);
        let now = self.sizes(cx);
        let sidebar = now.sidebar;
        let from_left = f32::from(pos.x - bounds.left());
        // 侧栏往左拖到头就藏起
        if split == Split::Sidebar {
            let collapse = from_left < COLLAPSE_AT;
            let narrow = self.auto_hide(cx);
            self.app.update(cx, |app, cx| {
                app.edit_layout(cx, |layout| {
                    // 自动收起时（窗口窄，或并排对比要地方）：拖开只在这次运行里记着，拖回去回到自动收起
                    match narrow {
                        true => layout.narrow_open = !collapse,
                        false => layout.sidebar_collapsed = collapse,
                    }
                    if narrow && !collapse {
                        layout.sidebar_collapsed = false;
                    }
                    // 拖到头之前经过的那些宽度不算：展开时回到开始拖之前的宽度
                    if collapse {
                        layout.sidebar = sidebar_before;
                    }
                })
            });
            if collapse {
                cx.notify();
                return;
            }
        }
        let value = match split {
            Split::Sidebar => from_left,
            Split::CommitFiles | Split::CommitSaid => from_left - sidebar - super::SHEET_GAP,
            _ => from_left - sidebar,
        };
        // 存之前先按现在的窗口收一下：拖到头以后再往回拖，马上就跟手
        let mut layout = self.app.read(cx).settings.layout;
        set(&mut layout, split, Some(value.max(0.)));
        let fitted = sizes(&layout, self.content_viewport(), self.split_gives_way(cx));
        let value = match split {
            Split::Sidebar => fitted.sidebar,
            Split::ChangesList => fitted.changes_list,
            Split::CommitFiles => fitted.commit_files,
            Split::CommitSaid => fitted.commit_said,
            Split::DetailsWidth => fitted.details_width,
            Split::DetailsShare => return,
        };
        self.app.update(cx, |app, cx| {
            app.edit_layout(cx, |layout| set(layout, split, Some(value.round())))
        });
        cx.notify();
    }

    fn reset_split(&mut self, split: Split, cx: &mut Context<Self>) {
        self.app.update(cx, |app, cx| {
            app.edit_layout(cx, |layout| set(layout, split, None))
        });
        cx.notify();
    }

    /// 侧栏现在藏着。
    pub fn sidebar_hidden(&self, cx: &App) -> bool {
        side_hidden(
            &self.app.read(cx).settings.layout,
            f32::from(self.viewport.width),
            self.split_gives_way(cx),
        )
    }

    /// 收起、展开侧栏（标题栏左上角的按钮、Ctrl+Shift+B）。所有标签页一起变。
    pub fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let collapse = !self.sidebar_hidden(cx);
        // 焦点在侧栏的列表、过滤框里的话，收起以后它们看不见了，键盘就没反应了
        if collapse && self.sidebar_has_focus(window, cx) {
            window.blur(cx);
        }
        // 自动收起时（窗口窄，或并排对比要地方）：展开只在这次运行里记着，收起回到自动收起，不改存着的
        let narrow = self.auto_hide(cx);
        self.app.update(cx, |app, cx| {
            app.edit_layout(cx, |layout| match narrow {
                true => {
                    layout.narrow_open = !collapse;
                    if !collapse {
                        layout.sidebar_collapsed = false;
                    }
                }
                false => layout.sidebar_collapsed = collapse,
            })
        });
        cx.notify();
    }

    /// 窗口宽到不用自动收起了：清掉「窄时手动展开」，下次变窄照样自动收起。画之前调。
    ///
    /// 并排对比让位的那一档不看现在在哪一页（只看设置和宽度）：不然在本地修改页手动展开了侧栏，
    /// 去别的页转一圈回来又被收起。
    pub(super) fn forget_narrow_open(&mut self, cx: &mut Context<Self>) {
        let settings = &self.app.read(cx).settings;
        let wide = !auto_hide(
            &settings.layout,
            f32::from(self.viewport.width),
            settings.diff_split,
        );
        if wide && self.app.read(cx).settings.layout.narrow_open {
            let app = self.app.clone();
            cx.defer(move |cx| {
                app.update(cx, |app, cx| {
                    app.edit_layout(cx, |layout| layout.narrow_open = false)
                })
            });
        }
    }

    /// 本地修改的文件列表和改动上下排（窗口窄于 [`STACK_BELOW`]）。
    pub(super) fn stacked_changes(&self) -> bool {
        f32::from(self.viewport.width) < STACK_BELOW
    }

    /// 提交框收成一行（窗口窄于 [`COMPACT_COMMIT_BELOW`] 或矮于 [`COMPACT_COMMIT_LOWER`]）。
    pub(super) fn compact_commit(&self) -> bool {
        f32::from(self.viewport.width) < COMPACT_COMMIT_BELOW
            || f32::from(self.content_viewport().height) < COMPACT_COMMIT_LOWER
    }
}

fn set(layout: &mut Layout, split: Split, value: Option<f32>) {
    match split {
        Split::Sidebar => layout.sidebar = value,
        Split::ChangesList => layout.changes_list = value,
        Split::DetailsShare => layout.details_share = value,
        Split::CommitFiles => layout.commit_files = value,
        Split::CommitSaid => layout.commit_said = value,
        Split::DetailsWidth => layout.details_width = value,
    }
}

#[cfg(test)]
mod tests {
    use fr_ui::settings::Layout;

    use super::{
        COMMIT_LIST_MIN, DETAILS_BAR, DETAILS_MIN, Pane, SPLIT_MIN, Sizes, changes_diff,
        details_share, drag_details, sizes,
    };
    use gpui_kit::{px, size};

    fn at(layout: Layout, width: f32, height: f32) -> Sizes {
        sizes(&layout, size(px(width), px(height)), false)
    }

    /// 本地修改页并排着对比时各块的大小，和改动区的宽度。
    fn split_at(layout: Layout, width: f32) -> (Sizes, f32) {
        let s = sizes(&layout, size(px(width), px(752.)), true);
        (s, changes_diff(&layout, width, s.sidebar))
    }

    #[test]
    fn 并排对比时改动区不够宽_侧栏先藏起() {
        // 1400 宽：侧栏 264、文件列表 300，改动区 836，够，不动
        let (s, diff) = split_at(Layout::default(), 1400.);
        assert_eq!((s.sidebar, diff), (264., 836.));
        // 1180 宽：改动区本来只有 638，侧栏藏起后 880
        let (s, diff) = split_at(Layout::default(), 1180.);
        assert_eq!((s.sidebar, diff), (0., 880.));
        // 不并排时 1180 宽不藏
        assert_eq!(at(Layout::default(), 1180., 752.).sidebar, 242.);
        // 手动展开了就不再藏（只在这次运行里记着）
        let open = Layout {
            narrow_open: true,
            ..Layout::default()
        };
        assert_eq!(split_at(open, 1180.).0.sidebar, 242.);
        // 790 宽：侧栏本来就藏着，改动区 550，不足并排的下限（暂以上下排显示）
        let (s, diff) = split_at(Layout::default(), 790.);
        assert_eq!((s.sidebar, diff), (0., 550.));
        assert!(diff < SPLIT_MIN);
        // 窄到上下排：改动区占满右边，又够并排了
        let (_, diff) = split_at(Layout::default(), 750.);
        assert_eq!(diff, 750.);
        // 侧栏、文件列表拖宽了：1280 也要藏
        let wide = Layout {
            sidebar: Some(300.),
            changes_list: Some(400.),
            ..Layout::default()
        };
        let (s, diff) = split_at(wide, 1280.);
        assert_eq!((s.sidebar, diff), (0., 1280. - 400.));
    }

    #[test]
    fn 拖横条_中间按比例分_拖到顶上底下一块占满() {
        // 一共 711 高：去掉横条正好 700
        let (pane, share) = drag_details(350. + DETAILS_BAR / 2., 711.);
        assert_eq!((pane, share), (Pane::Half, 0.5));
        assert_eq!(drag_details(69., 711.).0, Pane::Max);
        assert_eq!(drag_details(622., 711.).0, Pane::Min);
        // 两块各有下限：列表三行、详情 170
        let (pane, share) = drag_details(80., 711.);
        assert_eq!(pane, Pane::Half);
        assert!((share - (1. - COMMIT_LIST_MIN / 700.)).abs() < 1e-4);
        let (pane, share) = drag_details(610., 711.);
        assert_eq!(pane, Pane::Half);
        assert!((share - DETAILS_MIN / 700.).abs() < 1e-4);
        // 矮得放不下：也不会算出怪数
        let (_, share) = drag_details(60., 120.);
        assert!((0. ..=1.).contains(&share));
        assert_eq!(details_share(&Layout::default()), 0.5);
    }

    #[test]
    fn 提交详情里的两栏_没拖过按默认_窄了收着() {
        // 1400 宽：侧栏 264，两边各让 10，面 1116
        let s = at(Layout::default(), 1400., 900.);
        assert_eq!(
            (s.commit_pane, s.commit_files, s.commit_said),
            (1116., 340., 520.)
        );
        // 窄的窗口：清单四成，说明一半
        let s = at(Layout::default(), 720., 900.);
        assert_eq!(
            (s.commit_pane, s.commit_files, s.commit_said),
            (700., 280., 350.)
        );
        let wide = Layout {
            commit_files: Some(2000.),
            commit_said: Some(2000.),
            ..Layout::default()
        };
        let s = at(wide, 1400., 900.);
        assert_eq!((s.commit_files, s.commit_said), (796., 856.));
    }

    #[test]
    fn 没拖过时用默认值() {
        let s = at(Layout::default(), 1400., 900.);
        assert_eq!(s.sidebar, 264.);
        assert_eq!(s.changes_list, 300.);
        assert_eq!(s.details_width, 380.);
        // 窄的窗口：侧栏自动藏起，手动展开了是原来的宽度
        let s = at(Layout::default(), 900., 560.);
        assert_eq!(s.sidebar, 0.);
        assert_eq!(s.details_width, 270.);
        let open = Layout {
            narrow_open: true,
            ..Layout::default()
        };
        assert_eq!(at(open, 900., 560.).sidebar, 242.);
    }

    #[test]
    fn 拖出来的大小不会把别的块挤没() {
        // 窄的窗口里手动展开了侧栏（不然自动藏起）
        let wide = Layout {
            sidebar: Some(2000.),
            changes_list: Some(2000.),
            details_width: Some(2000.),
            narrow_open: true,
            ..Layout::default()
        };
        let s = at(wide, 900., 560.);
        // 侧栏右边留 560；文件列表右边留 300
        assert_eq!(s.sidebar, 340.);
        assert_eq!(s.changes_list, 900. - 340. - 300.);
        assert_eq!(s.details_width, 900. - 340. - 260.);
        // 同样的设置，窗口大了就给得多
        let s = at(wide, 2000., 1200.);
        assert_eq!(s.sidebar, 480.);
        assert_eq!(s.changes_list, 2000. - 480. - 300.);
        // 太小的收到下限
        let narrow = Layout {
            sidebar: Some(10.),
            changes_list: Some(10.),
            details_width: Some(10.),
            ..Layout::default()
        };
        let s = at(narrow, 1400., 900.);
        assert_eq!(
            (s.sidebar, s.changes_list, s.details_width),
            (160., 220., 200.)
        );
    }

    #[test]
    fn 收起时侧栏不占地方_展开回到原来的宽度() {
        let collapsed = Layout {
            sidebar: Some(300.),
            changes_list: Some(2000.),
            sidebar_collapsed: true,
            ..Layout::default()
        };
        let s = at(collapsed, 1400., 900.);
        assert_eq!(s.sidebar, 0.);
        // 别的块按整个窗口算：文件列表最宽到右边还留 300
        assert_eq!(s.changes_list, 1400. - 300.);
        // 展开：还是收起前的宽度
        let open = Layout {
            sidebar_collapsed: false,
            ..collapsed
        };
        assert_eq!(at(open, 1400., 900.).sidebar, 300.);
    }
}
