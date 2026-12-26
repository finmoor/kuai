//! 看改动时三处（本地修改、提交详情、比较）共用的东西：忽略空白。
//!
//! 「忽略空白」是每个仓库标签页自己的开关，不存盘：它会让一部分改动不显示，
//! 下次打开时默认看到的应该是全部改动。开着的时候改动是用 `git diff -w` 取的，
//! 另外再取一份不带 `-w` 的，只拿来数少显示了多少行，写在改动上面。
//! `-w` 取出来的补丁和文件对不上，所以开着时不能按块、按行暂存。

use std::cell::Cell;
use std::rc::Rc;

use fr_channel::Channel;
use fr_core::i18n::tr;
use fr_core::repo::DiffAsk;
use fr_core::{patch, tf};
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{Diff, DiffFile, DiffFileStatus, DiffState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::RepoView;

/// 解码、解析一份补丁。在后台调：整个文件、超长的行解析要好一会儿，不能占着界面线程。返回全文
/// 和解析出来的文件，解析失败的是给用户看的原因。
pub(super) fn parse_patch(bytes: &[u8]) -> (String, Result<Vec<DiffFile>, SharedString>) {
    let text = fr_ui::text::expand_patch_tabs(&fr_ui::text::decode(bytes)).into_owned();
    let files = DiffFile::parse(&text)
        .map_err(|err| tf!("diff 解析失败：{message}", message = err.message()).into());
    (text, files)
}

/// 只改了名（或复制了一份），内容没动。
pub(super) fn only_renamed(file: &DiffFile) -> bool {
    matches!(
        file.status(),
        DiffFileStatus::Renamed | DiffFileStatus::Copied
    ) && file.additions() == 0
        && file.deletions() == 0
        && !file.is_binary()
}

/// 看改动时补丁最多取这么大（kuaid 默认只给 16 MiB），再往后的文件不给。
pub(super) const PATCH_MAX: u64 = fr_core::repo::PATCH_VIEW_MAX;

/// 读回来的补丁（[`read_patch`]）。
pub(super) struct ReadPatch {
    pub(crate) patch: Vec<u8>,
    /// 忽略空白时另取的不忽略的那份：说清少显示了多少行
    pub(crate) plain: Option<Vec<u8>>,
    /// 补丁太大没给的文件有几个
    pub(crate) omitted: usize,
    /// kuaid 回的这份补丁的散列（按块、按行操作时交回去核对）
    pub(crate) rev: String,
}

/// 取补丁；忽略空白时另取一份不忽略的，两份一起取。
pub(super) async fn read_patch(
    channel: &Channel,
    ask: &DiffAsk,
    ws: bool,
) -> anyhow::Result<ReadPatch> {
    let shown = channel.repo_diff(&DiffAsk {
        ignore_ws: ws,
        ..ask.clone()
    });
    let plain = ws.then(|| {
        channel.repo_diff(&DiffAsk {
            ignore_ws: false,
            ..ask.clone()
        })
    });
    let plain = async move {
        match plain {
            Some(read) => read.await.ok().map(|(_, bytes)| bytes),
            None => None,
        }
    };
    let (shown, plain) = futures::join!(shown, plain);
    let (result, patch) = shown?;
    Ok(ReadPatch {
        patch,
        plain,
        omitted: result.files.iter().filter(|file| file.omitted).count(),
        rev: result.rev,
    })
}

/// 要看的文件的补丁超过 [`PATCH_MAX`]、kuaid 没给内容时写的话（不能说成没有改动）。
pub(super) fn too_large() -> SharedString {
    let size = fr_core::files::human_size(PATCH_MAX);
    tf!("改动超过 {size}，无法显示。", size).into()
}

/// 忽略空白时不能按块、按行操作，按钮上的提示。
pub(super) fn ws_blocked() -> &'static str {
    tr("忽略空白：不支持块或行操作")
}

/// 改动上面写的那句话：忽略空白以后少显示了多少行。`plain` 是不忽略时的补丁。
pub(super) fn ws_note(plain: &[u8], ignored: &[u8]) -> SharedString {
    let (added, removed) = hidden_lines(plain, ignored);
    fr_core::diff_find::ws_note(added, removed).into()
}

/// 忽略空白以后少显示的增加、删除行数。
fn hidden_lines(plain: &[u8], ignored: &[u8]) -> (usize, usize) {
    let (all_added, all_removed) = patch::count_changed(plain);
    let (added, removed) = patch::count_changed(ignored);
    (
        all_added.saturating_sub(added),
        all_removed.saturating_sub(removed),
    )
}

/// 组件库的改动视图，放在圆角的面上：自己不要底色、边框。
pub(super) fn plain_diff(state: &Entity<DiffState>) -> Diff {
    Diff::new(state)
        .line_number(true)
        .syntax_highlight(true)
        .bg(transparent_black())
        .border_0()
        .size_full()
}

/// 改动上面的一行说明：一个图标一句话。
pub(super) fn info_strip(id: &'static str, text: SharedString, cx: &App) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .h(px(26.))
        .flex_none()
        .px(px(18.))
        .gap_2()
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(ui::icon_small(IconName::Info).flex_none())
        .child(ui::clipped(id, text).flex_1())
        .into_any_element()
}

/// 改动上方的图标按钮；`on` 是它管的开着。
pub(super) fn tool(
    id: impl Into<ElementId>,
    icon: IconName,
    on: bool,
    tip: impl Into<SharedString>,
    cx: &App,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let tip: SharedString = tip.into();
    ui::head_button(id, icon, on, cx)
        .aria_label(tip.clone())
        .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
        .on_click(click)
        .test_support()
        .into_any_element()
}

/// 并排开着、放不下时上面的那一行：`text` 是现在怎么画，点了「仍然并排」调 `force`。
pub(super) fn narrow_strip(
    id: &'static str,
    text: &'static str,
    cx: &App,
    force: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .h(px(28.))
        .flex_none()
        .px(px(18.))
        .gap_2()
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(
            ui::icon_small(IconName::Info)
                .flex_none()
                .text_color(theme.warning),
        )
        .child(ui::clipped(id, text).flex_1())
        .child(
            Button::new((id, 1usize))
                .secondary()
                .xsmall()
                .label(tr("仍然并排"))
                .on_click(force),
        )
        .into_any_element()
}

/// 改动视图上一次画出来的：哪一份、多宽（见 [`width_guard`]）。
pub(super) type Drawn = Rc<Cell<(Option<EntityId>, f32)>>;

/// 垫在改动视图 `state` 上的一层，只量宽度：和上一次画出来的（`drawn`）不一样就再画一帧。画别的（「选择
/// 文件以查看改动」）时不要垫：那时量到的不是它画出来的。
///
/// 组件按它上一次画出来的宽度排版（行、文件标题至少这么宽，并排时按它折行），宽度要到画的时候
/// 才知道；它在画的过程中发的重画通知不起作用（gpui 在画的过程中不安排下一帧）。平时拖窗口、
/// 动鼠标会接着画，看不出来；只画一帧的时候（头一次显示、收起侧栏、从上下排换回并排）不补，
/// 这一帧按旧宽度排：短 diff 的行和标题只有最长那行宽、文件名被省略，并排的一侧被挤出画面，
/// 要等鼠标动一下才对。
pub(super) fn width_guard(state: &Entity<DiffState>, drawn: Drawn) -> AnyElement {
    let id = Some(state.entity_id());
    canvas(
        move |bounds, window, _| {
            let width = f32::from(bounds.size.width);
            let (of, was) = drawn.replace((id, width));
            if of != id || (was - width).abs() >= 1. {
                window.request_animation_frame();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
    .into_any_element()
}

/// 组件库的改动视图在哪一处（各记各上一次画出来多宽，见 [`RepoView::width_guard`]）。
#[derive(Clone, Copy)]
pub(super) enum DiffAt {
    Changes = 0,
    History = 1,
    Compare = 2,
}

impl RepoView {
    /// 并排的设置开着时，这么宽的改动区真的并排（true），还是暂以上下排显示（false）：两侧各占一半，
    /// 不足 [`super::layout::SPLIT_MIN`] 时每侧放不下几个字。点过「仍然并排」的照并排。
    pub(super) fn split_fits(&self, width: f32) -> bool {
        self.split_forced || width >= super::layout::SPLIT_MIN
    }

    /// 比较页右边的改动区多宽（左边是侧栏和文件清单）。
    pub(super) fn details_diff_width(&self, cx: &App) -> f32 {
        let sizes = self.sizes(cx);
        f32::from(self.viewport.width) - sizes.sidebar - sizes.details_width - super::SHEET_GAP
    }

    /// 提交详情多宽：列表右边的，上下排时是整个右边。
    pub(super) fn commit_pane_width(&self, cx: &App) -> f32 {
        let sizes = self.sizes(cx);
        let main = f32::from(self.viewport.width) - sizes.sidebar;
        match super::layout::log_stacks(main) {
            true => main - super::SHEET_GAP * 2.,
            false => main - sizes.log_list - super::SHEET_GAP,
        }
    }

    pub(super) fn width_guard(&self, at: DiffAt) -> AnyElement {
        let state = match at {
            DiffAt::Changes => self.changes_split_state(),
            DiffAt::History => self.history_diff_state(),
            DiffAt::Compare => self.compare_diff_state(),
        };
        width_guard(&state, self.diff_seen[at as usize].clone())
    }

    /// 改动区不够宽也并排。
    pub(super) fn force_split(&mut self, cx: &mut Context<Self>) {
        self.split_forced = true;
        cx.notify();
    }

    /// 并排开着、改动区却不够宽时改动上面的那一行：说明为什么是上下排，给「仍然并排」。
    pub(super) fn narrow_split_strip(
        &self,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let force = cx.listener(|this, _, _, cx| this.force_split(cx));
        narrow_strip(id, tr("改动区过窄，暂用上下排列。"), cx, force)
    }

    /// 切换「忽略空白」，三处正在看的改动都重读。
    pub(super) fn toggle_ignore_ws(&mut self, cx: &mut Context<Self>) {
        self.ignore_ws = !self.ignore_ws;
        self.load_file_diff(cx);
        self.reload_details(cx);
        self.load_compare_diff(cx);
        cx.notify();
    }

    /// 改动上方「忽略空白」的开关。
    pub(super) fn ws_toggle(&self, id: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let on = cx.listener(|this, _, _, cx| this.toggle_ignore_ws(cx));
        tool(
            id,
            IconName::Pilcrow,
            self.ignore_ws,
            tr("忽略空白"),
            cx,
            on,
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::diff::{Diff, DiffState};
    use gpui_kit::prelude::*;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{Context, Entity, TestAppContext, Window, div};

    use super::{Drawn, hidden_lines, parse_patch, width_guard};

    /// 改动区：没选文件时写一句话。
    struct Pane {
        diff: Option<Entity<DiffState>>,
        drawn: Drawn,
    }

    impl Render for Pane {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().relative().map(|pane| match &self.diff {
                None => pane.child("选择文件"),
                Some(diff) => pane
                    .child(Diff::new(diff).size_full())
                    .child(width_guard(diff, self.drawn.clone())),
            })
        }
    }

    /// 改动视图照上一次画出来的宽度排版：头一次画、换了一份的都要再画一帧，之后不用。
    #[gpui_kit::test]
    fn 头一次画改动时补一帧(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let patch = b"diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-a\n+b\n";
        let files = parse_patch(patch).1.unwrap();
        let window = cx.add_window(|_, _| Pane {
            diff: None,
            drawn: Drawn::default(),
        });
        // 画一帧，回有没有要接着画的
        let mut draw = |fresh: bool| {
            let files = files.clone();
            (window.update(cx, |pane, window, cx| {
                if fresh {
                    pane.diff = Some(cx.new(|cx| DiffState::new(files, cx)));
                }
                window.defer(cx, |window, cx| window.render_frame(cx));
            }))
            .unwrap();
            (window.update(cx, |_, window, cx| window.simulate_next_frame(cx) > 0)).unwrap()
        };
        assert!(!draw(false), "还没有改动视图");
        for _ in 0..2 {
            assert!(draw(true), "刚换上的一份");
            assert!(!draw(false), "宽度没变");
        }
    }

    #[test]
    fn 数忽略空白以后少显示的行() {
        let plain = b"diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,3 +1,4 @@\n-fn a() {\n-  x\n+fn a()  {\n+    x\n+    y\n }\n";
        let ignored =
            b"diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,3 +1,4 @@\n fn a() {\n   x\n+    y\n }\n";
        assert_eq!(hidden_lines(plain, ignored), (2, 2));
        assert_eq!(hidden_lines(plain, plain), (0, 0));
        // 忽略以后一处改动都不剩
        assert_eq!(hidden_lines(plain, b""), (3, 2));
    }
}
