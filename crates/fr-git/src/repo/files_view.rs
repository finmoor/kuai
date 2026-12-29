//! 文件页的画法（`docs/design/git-files/`，同 Git 页）。
//!
//! 左栏：过滤框和「⋯」，固定的目录（有固定的才有），打开的文件（有打开的才有），目录树，最下面是
//! 正在进行的上传、下载。右边：顶栏（面包屑和状态；保存、改动、历史、新建会话；详情面板、「⋯」），
//! 下面一个圆角框：提示条（冲突、文件被删、只读的原因），内容（编辑器、图片，或者一张卡片），状态条。

use std::ops::Range;

use fr_core::i18n::tr;
use fr_core::status::Kind;
use fr_core::tf;
use fr_ui::enlarge::Enlarge;
use fr_ui::text::human_size;
use fr_ui::ui::{self, Faces as _};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Editor;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::files::{Body, Files, ImageDoc, Opaque, OpaqueDoc, OpenFile, TextDoc, TreeRow};
use super::files_ops::{file_commands, inside_menu, open_items, tree_menu, view_item};
use super::{HEAD_HEIGHT, Page, RepoView, file_tree};

/// 左栏一行的高度（第五版 `.tr`，同 Git 页左栏的分组）
const ROW_HEIGHT: f32 = 29.;
/// 每深一层往右缩这么多
const INDENT: f32 = 14.;
/// 状态条的高度
const STATUS_HEIGHT: f32 = 28.;
/// 打开的文件多了：那一节最多占窗口这么高，再多的在里面滚
const OPEN_MAX_SHARE: f32 = 0.3;
/// 没打开文件时列出改动的文件，最多这么多个
const EMPTY_MAX: usize = 12;

/// 顶栏只有图标的按钮（同 [`ui::head_button`]），停用时变淡、不响应。
fn icon_button(id: &'static str, icon: IconName, enabled: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let (fg, muted, hover) = (theme.foreground, theme.muted_foreground, theme.list_hover);
    div()
        .id(id)
        .flex_none()
        .size(px(28.))
        .rounded(px(7.))
        .flex()
        .items_center()
        .justify_center()
        .text_color(muted)
        .child(Icon::new(icon).size(px(16.)))
        .when(enabled, |button| {
            button
                .cursor_pointer()
                .hover(|s| s.bg(hover).text_color(fg))
        })
        .when(!enabled, |button| button.opacity(0.35))
}

/// 改动的种类在树里、打开的文件里标成什么：灰的字母，有冲突的写「冲突」（见 [`file_tree::kind_mark`]）。
fn mark_cell(kind: Kind, cx: &App) -> Div {
    file_tree::kind_mark(kind.letter(), kind == Kind::Conflicted, cx)
}

impl RepoView {
    // ---------- 侧栏 ----------

    /// 文件页的左栏。
    pub(super) fn render_files_side(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger, accent) = (theme.muted_foreground, theme.danger, theme.primary);
        let rows = self.files.rows();
        let count = rows.len();
        let filtering = self.files.filtering();
        let view = cx.entity().downgrade();
        let note = |text: SharedString, color: Hsla| {
            div()
                .px(px(18.))
                .py(px(6.))
                .text_xs()
                .text_color(color)
                .whitespace_normal()
                .child(text)
        };
        let body = if let Some(error) = self.files.error.clone() {
            v_flex()
                .child(note(error, danger))
                .child(
                    div().px(px(18.)).child(
                        Button::new("files-retry")
                            .secondary()
                            .xsmall()
                            .label(tr("重试"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.files.error = None;
                                cx.notify();
                            })),
                    ),
                )
                .into_any_element()
        } else if !self.files.loaded {
            let text = match self.channel.is_some() {
                true => tr("正在读取目录…"),
                false => tr("正在连接…"),
            };
            note(text.into(), muted).into_any_element()
        } else if count == 0 && filtering {
            note(tr("没有匹配的文件").into(), muted).into_any_element()
        } else if count == 0 {
            // 空仓库：看得见的地方给「新建文件…」，原来只有在空白处右键才有
            v_flex()
                .child(note(tr("此目录为空").into(), muted))
                .child(
                    div().px(px(18.)).pt(px(8.)).child(
                        Button::new("files-empty-new")
                            .secondary()
                            .small()
                            .icon(ui::icon(IconName::FilePlus))
                            .label(tr("新建文件…"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let dir = this.target_dir();
                                this.new_file_dialog(dir, window, cx);
                            })),
                    ),
                )
                .into_any_element()
        } else {
            uniform_list(
                "files-tree",
                count,
                cx.processor(move |this, range: Range<usize>, _window, cx| {
                    this.render_tree_rows(range, cx)
                }),
            )
            .track_scroll(&self.files.scroll)
            .size_full()
            .into_any_element()
        };
        let root_drop = self.files.drop_target.as_deref() == Some("");
        // 有固定的目录、打开的文件时上面各一节「已固定」「打开的文件」，目录树前面加一个「文件」标题，
        // 各节都能收起
        let pinned = self.pinned_dirs(cx);
        let open = !self.files.tabs.is_empty();
        let grouped = open || !pinned.is_empty();
        let tree_open = !(grouped && self.files.tree_folded);
        let tree_head = grouped.then(|| {
            self.files_group(
                "files-tree-head",
                tr("文件"),
                None,
                tree_open,
                |files| files.tree_folded = !files.tree_folded,
                cx,
            )
        });
        let pinned_dirs = (!pinned.is_empty()).then(|| self.render_pinned_dirs(pinned, cx));
        let open_files = open.then(|| self.render_open_files(cx));
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                h_flex()
                    .flex_none()
                    .px(px(8.))
                    .pb(px(2.))
                    .gap(px(2.))
                    .child(ui::filter_field(&self.files.filter, cx).flex_1())
                    .child(super::more_tools("files-more", self.files_more_menu(cx))),
            )
            .children(pinned_dirs)
            .children(open_files)
            .children(tree_head)
            .when(tree_open, |side| {
                side.child(
                    div()
                        .id("files-tree-area")
                        .flex_1()
                        .min_h_0()
                        .pt(px(2.))
                        .pb(px(6.))
                        .track_focus(&self.files.focus)
                        .on_key_down(cx.listener(Self::tree_key))
                        // 拖本机的文件进来：停在目录上传到那个目录，停在空白处传到仓库根
                        .when(root_drop, |area| area.bg(accent.opacity(0.08)))
                        .drag_over::<ExternalPaths>(|style, _, _, _| style)
                        .on_drag_move(cx.listener(
                            |this, event: &DragMoveEvent<ExternalPaths>, _, cx| {
                                // 行自己会标出来；在行外面（空白处）就是仓库根
                                let inside = event.bounds.contains(&event.event.position);
                                let target = inside.then(String::new);
                                let on_row = this
                                    .files
                                    .drop_target
                                    .as_deref()
                                    .is_some_and(|dir| !dir.is_empty());
                                if inside && on_row {
                                    return;
                                }
                                if this.files.drop_target != target {
                                    this.files.drop_target = target;
                                    cx.notify();
                                }
                            },
                        ))
                        .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                            let dir = this.files.drop_target.take().unwrap_or_default();
                            this.upload_paths(dir, paths.paths().to_vec(), window, cx);
                            cx.notify();
                        }))
                        .child(body)
                        .context_menu(tree_menu(view, None)),
                )
            })
            .children(self.render_transfers(cx))
    }

    /// 左栏的分节标题：名字，点了收起、展开；收着时后面写个数。
    fn files_group(
        &self,
        id: &'static str,
        title: &'static str,
        count: Option<usize>,
        open: bool,
        toggle: fn(&mut Files),
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        h_flex()
            .id(id)
            .flex_none()
            .group(id)
            .h(px(30.))
            .mt(px(6.))
            .px(px(18.))
            .gap(px(4.))
            .text_size(ui::text_px(12.))
            .text_color(muted)
            .cursor_pointer()
            .hover(|s| s.text_color(fg))
            .child(title)
            .children((count.filter(|_| !open)).map(|n| div().ml(px(2.)).child(n.to_string())))
            // 箭头：收着时一直在，展开着的悬停才出来
            .child(
                div()
                    .when(open, |el| el.invisible().group_hover(id, |s| s.visible()))
                    .child(
                        Icon::new(match open {
                            true => IconName::ChevronDown,
                            false => IconName::ChevronRight,
                        })
                        .size(px(12.))
                        .flex_none(),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                toggle(&mut this.files);
                cx.notify();
            }))
    }

    /// 左栏「已固定」：固定的目录（目录树里右键「固定到侧栏」），点了在目录树里显示出来、展开；鼠标
    /// 移上去行尾是取消固定，右键和目录树里的这个目录一样。目录不在了（删了、改了名）的画淡。
    fn render_pinned_dirs(&self, dirs: Vec<String>, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg, hover) = (theme.muted_foreground, theme.foreground, theme.list_hover);
        let (dim, icon) = (ui::tones(cx).dim, ui::tones(cx).icon_file);
        let folded = self.files.pinned_folded;
        let head = self.files_group(
            "pinned-dirs-head",
            tr("已固定"),
            Some(dirs.len()),
            !folded,
            |files| files.pinned_folded = !files.pinned_folded,
            cx,
        );
        if folded {
            return head.into_any_element();
        }
        let view = cx.entity().downgrade();
        let rows: Vec<AnyElement> = (dirs.into_iter().enumerate())
            .map(|(ix, dir)| {
                let (parent, name) = super::files::split(&dir);
                let (name, parent) = (name.to_string(), parent.to_string());
                let gone = self.files.loaded && !self.files.dir_known(&dir);
                let (unpin, go, tip) = (dir.clone(), dir.clone(), dir.clone());
                let menu_row = TreeRow {
                    path: dir.clone(),
                    name: name.clone().into(),
                    dir: true,
                    ..TreeRow::default()
                };
                let close = div()
                    .id(("pinned-dir-unpin", ix))
                    .flex_none()
                    .size(px(20.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(muted)
                    .hover(|s| s.bg(hover).text_color(fg))
                    .invisible()
                    .group_hover("pinned-dir", |s| s.visible())
                    .child(Icon::new(IconName::PinOff).size(px(13.)))
                    .tooltip(|window, cx| ui::tip(tr("取消固定"), window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_pinned_dir(unpin.clone(), cx);
                    }));
                h_flex()
                    .id(("pinned-dir", ix))
                    .group("pinned-dir")
                    .flex_none()
                    .h(px(ROW_HEIGHT))
                    .mx(px(8.))
                    .pl(px(10.))
                    .pr(px(5.))
                    .gap(px(8.))
                    .rounded(px(8.))
                    .text_size(ui::text_px(13.5))
                    .cursor_pointer()
                    .hover(|s| s.bg(hover))
                    .when(gone, |row| row.opacity(0.5))
                    .child(
                        Icon::new(IconName::Folder)
                            .size(px(15.))
                            .flex_none()
                            .text_color(icon),
                    )
                    .child(
                        div()
                            .flex_shrink(1.)
                            .min_w_0()
                            .truncate()
                            .child(ui::one_line(name)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(ui::text_px(12.))
                            .text_color(dim)
                            .child(ui::one_line(parent)),
                    )
                    .child(close)
                    .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.go_to_dir(go.clone(), window, cx)
                    }))
                    .context_menu(tree_menu(view.clone(), Some(menu_row)))
                    .into_any_element()
            })
            .collect();
        v_flex()
            .flex_none()
            .child(head)
            .children(rows)
            .into_any_element()
    }

    /// 左栏「打开的文件」（替掉原来的标签行）：正在看的垫一层底，预览的名字是斜体；没保存的行尾一个点，
    /// 鼠标移上去换成关闭。
    fn render_open_files(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg, active, act, hover) = (
            theme.muted_foreground,
            theme.foreground,
            theme.sidebar_accent,
            theme.link,
            theme.list_hover,
        );
        let (dim, icon) = (ui::tones(cx).dim, ui::tones(cx).icon_file);
        let folded = self.files.open_folded;
        let head = self.files_group(
            "open-files-head",
            tr("打开的文件"),
            Some(self.files.tabs.len()),
            !folded,
            |files| files.open_folded = !files.open_folded,
            cx,
        );
        if folded {
            return head.into_any_element();
        }
        let rows: Vec<AnyElement> = (self.files.tabs.iter().enumerate())
            .map(|(ix, tab)| {
                let on = ix == self.files.active;
                let id = tab.id;
                let dirty = tab.dirty();
                let mark = (self.files.mark(&tab.path))
                    .filter(|_| !tab.deleted)
                    .map(|kind| mark_cell(kind, cx).group_hover("open-file", |s| s.invisible()));
                // 预览的（斜体）：单击别的文件会被换掉，提示里说清楚怎么留下
                let tip: SharedString = match tab.preview {
                    true => format!(
                        "{}\n{}",
                        tab.path,
                        tr("预览：单击其他文件将替换此标签页。双击标签或编辑文件可保留。")
                    )
                    .into(),
                    false => tab.path.clone().into(),
                };
                let dir = super::files::split(&tab.path).0.to_string();
                let close = div()
                    .id(("open-file-close", ix))
                    .flex_none()
                    .size(px(20.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(muted)
                    .hover(|s| s.bg(hover).text_color(fg))
                    .map(|close| match dirty {
                        // 没保存：一个点，鼠标停在这一行上才是 ×
                        true => close
                            .child(
                                div()
                                    .size(px(7.))
                                    .rounded_full()
                                    .bg(fg.opacity(0.7))
                                    .group_hover("open-file", |s| s.invisible().absolute()),
                            )
                            .child(
                                div()
                                    .invisible()
                                    .absolute()
                                    .group_hover("open-file", |s| s.visible().relative())
                                    .child(ui::icon_small(IconName::X)),
                            ),
                        false => close
                            .child(ui::icon_small(IconName::X))
                            .invisible()
                            .group_hover("open-file", |s| s.visible()),
                    })
                    .tooltip(|window, cx| {
                        let tip = fr_ui::keymap::with_key(tr("关闭（Ctrl+W）"), "tab.close", cx);
                        ui::tip(tip, window, cx)
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_file_tab(id, window, cx);
                    }));
                h_flex()
                    .id(("open-file", ix))
                    .test_support()
                    .group("open-file")
                    .flex_none()
                    .h(px(ROW_HEIGHT))
                    .mx(px(8.))
                    .pl(px(10.))
                    .pr(px(5.))
                    .gap(px(8.))
                    .rounded(px(8.))
                    .text_size(ui::text_px(13.5))
                    .cursor_pointer()
                    .when(on, |row| row.bg(active).font_weight(FontWeight::MEDIUM))
                    .when(!on, |row| row.hover(|s| s.bg(hover)))
                    .child(
                        Icon::new(ui::file_icon(&tab.path))
                            .size(px(15.))
                            .flex_none()
                            .text_color(if on { act } else { icon }),
                    )
                    .child(
                        div()
                            .flex_shrink(1.)
                            .min_w_0()
                            .truncate()
                            .when(tab.preview, |d| d.italic())
                            .when(tab.deleted, |d| d.line_through())
                            .child(ui::one_line(tab.name().to_string())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(ui::text_px(12.))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(dim)
                            .child(ui::one_line(dir)),
                    )
                    // 改动的字母，鼠标停在这一行上换成 ×
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .min_w(px(20.))
                            .flex()
                            .justify_center()
                            .children(mark.filter(|_| !dirty))
                            .child(match dirty {
                                true => close.into_any_element(),
                                false => {
                                    let over = div().absolute().top_0().right_0().bottom_0();
                                    let over = over.flex().items_center().child(close);
                                    over.into_any_element()
                                }
                            }),
                    )
                    .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        // 双击预览的：留下
                        if event.click_count() >= 2
                            && let Some(tab) = this.files.tabs.get_mut(ix)
                        {
                            tab.preview = false;
                        }
                        this.select_file_tab(ix, window, cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| this.close_file_tab(id, window, cx)),
                    )
                    .into_any_element()
            })
            .collect();
        let max = f32::from(self.viewport.height) * OPEN_MAX_SHARE;
        v_flex()
            .flex_none()
            .child(head)
            .child(
                div()
                    .id("open-files")
                    .flex_none()
                    .max_h(px(max))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .into_any_element()
    }

    /// 侧栏「更多」里的几项：新建、上传、显示已忽略的文件、全部折叠、刷新。
    fn files_more_menu(
        &self,
        cx: &mut Context<Self>,
    ) -> impl Fn(
        gpui_kit::component::menu::PopupMenu,
        &mut Window,
        &mut Context<gpui_kit::component::menu::PopupMenu>,
    ) -> gpui_kit::component::menu::PopupMenu
    + 'static {
        let view = cx.entity().downgrade();
        let remote = self.entry.server.is_some();
        move |menu, _, cx| {
            let Some(this) = view.upgrade() else {
                return menu;
            };
            let (dir, show_ignored) = {
                let this = this.read(cx);
                (this.target_dir(), this.files.show_ignored)
            };
            let item = |label, run| view_item(&view, label, run);
            let (new_file, new_folder, upload) = (dir.clone(), dir.clone(), dir.clone());
            let place: SharedString = match dir.is_empty() {
                true => tr("位置：仓库根目录").into(),
                false => tf!("位置：{dir}", dir).into(),
            };
            menu.label(place)
                .item(item(
                    tr("新建文件…"),
                    Box::new(move |this, window, cx| {
                        this.new_file_dialog(new_file.clone(), window, cx)
                    }),
                ))
                .item(item(
                    tr("新建文件夹…"),
                    Box::new(move |this, window, cx| {
                        this.new_folder_dialog(new_folder.clone(), window, cx)
                    }),
                ))
                .item(item(
                    if remote {
                        tr("上传文件…")
                    } else {
                        tr("复制到此处…")
                    },
                    Box::new(move |this, window, cx| this.pick_upload(upload.clone(), window, cx)),
                ))
                .separator()
                .item(
                    item(
                        tr("显示已忽略的文件"),
                        Box::new(|this, _, cx| this.toggle_show_ignored(cx)),
                    )
                    .checked(show_ignored),
                )
                .item(item(
                    tr("全部折叠"),
                    Box::new(|this, _, cx| this.collapse_tree(cx)),
                ))
                .item(item(
                    tr("刷新"),
                    Box::new(|this, _, cx| {
                        this.refresh(cx);
                        this.refresh_files(cx);
                    }),
                ))
        }
    }

    fn render_tree_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let rows = self.files.rows();
        let tones = ui::tones(cx);
        let dim = tones.dim;
        let theme = cx.theme();
        let (fg, muted, active, act, hover, accent) = (
            theme.sidebar_foreground,
            theme.muted_foreground,
            theme.sidebar_accent,
            theme.link,
            theme.list_hover,
            theme.primary,
        );
        let view = cx.entity().downgrade();
        range
            .filter_map(|ix| {
                let row = rows.get(ix)?.clone();
                // 上面那个目录正在读、读不出来
                if let Some((text, bad)) = row.note {
                    let color = if bad { cx.theme().danger } else { muted };
                    return Some(
                        h_flex()
                            .id(("tree-note", ix))
                            .test_support()
                            .h(px(ROW_HEIGHT))
                            .mx(px(8.))
                            .pl(px(10. + INDENT * row.depth as f32))
                            .pr(px(10.))
                            .text_size(ui::text_px(12.))
                            .text_color(color)
                            .child(ui::clipped(("tree-note-text", ix), text).flex_1())
                            .into_any_element(),
                    );
                }
                let selected = self.files.selected.as_deref() == Some(row.path.as_str());
                let open_here = self
                    .files
                    .active_tab()
                    .is_some_and(|tab| tab.path == row.path);
                let mark = (!row.dir)
                    .then(|| self.files.mark(&row.path))
                    .flatten()
                    .map(|kind| mark_cell(kind, cx));
                let dirty_dir = row.dir && self.files.dir_dirty(&row.path);
                let dropping = row.dir && self.files.drop_target.as_deref() == Some(&row.path);
                // 目录：箭头和名字（原型 `.tr`），链接、子仓库多一个图标；文件：图标和名字
                let folder = row.dir || (row.zip && row.parent.is_none());
                let chevron = match (folder, row.open) {
                    (true, true) => Some(IconName::ChevronDown),
                    (true, false) => Some(IconName::ChevronRight),
                    (false, _) => None,
                };
                let glyph = match (row.dir, row.link) {
                    (true, true) => Some(IconName::FolderSymlink),
                    // 子仓库：和子仓库总览、工作区页里的仓库一个图标
                    (true, false) if row.repo => Some(IconName::FolderGit2),
                    (true, false) => None,
                    (false, true) => Some(IconName::FileSymlink),
                    (false, false) => Some(ui::file_icon(&row.path)),
                };
                let tip = row.path.clone();
                let inner = h_flex()
                    // 要有 id：悬停样式只有带 id 的元素才会在鼠标进出时重画，不然颜色要等别的事触发重画才变
                    .id("inner")
                    .h(px(ROW_HEIGHT))
                    .flex_1()
                    .min_w_0()
                    .mx(px(8.))
                    .pl(px(10. + INDENT * row.depth as f32))
                    .pr(px(10.))
                    .gap(px(8.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(gpui_kit::transparent_black())
                    .text_size(fr_ui::ui::text_px(13.5))
                    .text_color(fg)
                    .when(selected, |d| d.bg(active).font_weight(FontWeight::MEDIUM))
                    .when(open_here && !selected, |d| d.bg(active.opacity(0.5)))
                    .when(!selected, |d| d.hover(|s| s.bg(hover)))
                    .when(dropping, |d| {
                        d.border_color(accent).bg(accent.opacity(0.12))
                    })
                    .when(row.ignored, |d| d.opacity(0.5))
                    // 和文件的图标一样宽：同一层的名字对齐
                    .children(chevron.map(|chevron| {
                        h_flex()
                            .flex_none()
                            .w(px(15.))
                            .justify_center()
                            .child(Icon::new(chevron).size(px(12.)).text_color(dim))
                    }))
                    .children(glyph.map(|glyph| {
                        (Icon::new(glyph).size(px(15.)).flex_none()).text_color(if selected {
                            act
                        } else {
                            tones.icon_file
                        })
                    }))
                    .child(
                        ui::clipped_with_tip(("tree-name", ix), row.name.clone(), tip)
                            .flex_1()
                            .min_w_0(),
                    )
                    .when_some(row.parent.clone(), |d, parent| {
                        d.child(
                            ui::clipped(("tree-parent", ix), parent)
                                .flex_shrink(2.)
                                .max_w(px(120.))
                                .text_ellipsis_start()
                                .text_size(fr_ui::ui::text_px(11.))
                                .font_weight(FontWeight::NORMAL)
                                .text_color(muted),
                        )
                    })
                    .children(mark)
                    .when(dirty_dir, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .mx(px(3.))
                                .size(px(5.))
                                .rounded_full()
                                .bg(tones.icon_mark),
                        )
                    });
                let (click, target) = (row.clone(), row.clone());
                let drop_dir = match row.dir && !row.inside {
                    true => row.path.clone(),
                    false => self.files.dir_beside(&row.path).to_string(),
                };
                let (hover_dir, hover_is_dir) = (drop_dir.clone(), row.dir);
                Some(
                    h_flex()
                        .id(("tree-row", ix))
                        .test_support()
                        .aria_label(row.name.clone())
                        .h(px(ROW_HEIGHT))
                        .w_full()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            this.click_tree_row(&click, event.click_count(), window, cx);
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, _, _, cx| {
                                // 右键先选中这一行：菜单是对它的
                                this.files.selected = Some(target.path.clone());
                                cx.notify();
                            }),
                        )
                        .on_drag_move(cx.listener(
                            move |this, event: &DragMoveEvent<ExternalPaths>, _, cx| {
                                if !event.bounds.contains(&event.event.position) {
                                    return;
                                }
                                // 停在文件上：传到它所在的目录（仓库根的话整棵树亮）
                                let target = Some(hover_dir.clone());
                                if this.files.drop_target != target {
                                    this.files.drop_target = target;
                                    cx.notify();
                                }
                                let _ = hover_is_dir;
                            },
                        ))
                        .on_drop(cx.listener(move |this, paths: &ExternalPaths, window, cx| {
                            cx.stop_propagation();
                            this.files.drop_target = None;
                            this.upload_paths(drop_dir.clone(), paths.paths().to_vec(), window, cx);
                            cx.notify();
                        }))
                        .child(inner)
                        .context_menu(tree_menu(view.clone(), Some(row)))
                        .into_any_element(),
                )
            })
            .collect()
    }

    /// 侧栏最下面：正在进行的上传、下载，每个一条，带进度和取消。
    fn render_transfers(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.files.transfers.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let (muted, accent, track) = (theme.muted_foreground, theme.primary, theme.secondary);
        let rows = self.files.transfers.iter().map(|transfer| {
            let id = transfer.id;
            let ratio = match transfer.total {
                0 => 0.,
                total => (transfer.sent as f32 / total as f32).clamp(0., 1.),
            };
            let detail = match transfer.total {
                0 => String::new(),
                total => format!(
                    "{} / {} · {:.0}%",
                    human_size(transfer.sent),
                    human_size(total),
                    ratio * 100.
                ),
            };
            v_flex()
                .gap(px(4.))
                .child(
                    h_flex()
                        .gap(px(6.))
                        .child(
                            ui::clipped(("transfer-label", id as usize), transfer.label.clone())
                                .flex_1()
                                .text_xs(),
                        )
                        .child(
                            Button::new(("transfer-cancel", id as usize))
                                .ghost()
                                .xsmall()
                                .flex_none()
                                .icon(ui::icon_small(IconName::X))
                                .tooltip(tr("取消"))
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.cancel_transfer(id, cx)),
                                ),
                        ),
                )
                .child(
                    div().h(px(3.)).w_full().rounded_full().bg(track).child(
                        div()
                            .h_full()
                            .rounded_full()
                            .bg(accent)
                            .w(relative(ratio.max(0.02))),
                    ),
                )
                .child(
                    div()
                        .text_size(fr_ui::ui::text_px(11.))
                        .text_color(muted)
                        .child(detail),
                )
        });
        Some(
            v_flex()
                .flex_none()
                .px(px(18.))
                .py(px(10.))
                .gap(px(8.))
                .children(rows)
                .into_any_element(),
        )
    }

    // ---------- 右边 ----------

    /// 文件页的右边：顶栏，下面是打开的文件；没打开文件时列出改动的文件。
    pub(super) fn render_files_page(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.sync_page(cx);
        self.sync_outline(window, cx);
        let details = self.details_open.then(|| self.render_details(cx));
        let active = self.files.active;
        let web = match self.files.tabs.get(active) {
            Some(tab) if tab.is_pdf() => self.pdf_view(tab.id, window, cx),
            Some(tab) if tab.previewing() => self.html_preview(tab.id, window, cx),
            _ => None,
        };
        let outline = self.render_outline(cx);
        let content = match self.files.tabs.get(active) {
            None => self.render_files_empty(cx),
            Some(tab) => {
                let banner = self.render_file_banner(tab, cx);
                // 预览时不要状态条：行列、编码说的是源文件；插件转的写几行、几页
                let status = (!tab.previewing() || tab.via_plugin())
                    .then(|| self.render_file_status(tab, cx));
                let body = match &tab.body {
                    Body::Loading => self.render_file_note(tr("正在读取文件…").into(), false, cx),
                    Body::Failed(error) => self.render_file_note(error.clone(), true, cx),
                    Body::Text(_) if tab.via_plugin() => match (tab.shown(), &tab.side.why) {
                        (Some(shown), _) => shown.clone().into_any_element(),
                        (None, Some(why)) => self.render_file_note(why.clone(), true, cx),
                        (None, None) => {
                            self.render_file_note(tr("正在读取文件…").into(), false, cx)
                        }
                    },
                    Body::Text(doc) if tab.previewing() => match web {
                        Some(web) => web.into_any_element(),
                        None => self.render_markdown(tab, cx),
                    },
                    Body::Text(doc) => self.render_editor(doc),
                    Body::Image(doc) => self.render_image(tab, doc, cx),
                    Body::Opaque(doc) => match (&doc.shown, web) {
                        (Some(shown), _) => shown.clone().into_any_element(),
                        (None, Some(web)) => web.into_any_element(),
                        (None, None) => self.render_opaque(tab, doc, cx),
                    },
                };
                v_flex()
                    .size_full()
                    .overflow_hidden()
                    .children(banner)
                    .child(
                        h_flex()
                            .flex_1()
                            .min_h_0()
                            .items_stretch()
                            .relative()
                            .child(
                                div()
                                    .id("file-body")
                                    .test_support()
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .child(body),
                            )
                            .children(outline)
                            .child(self.width_probe(cx)),
                    )
                    .children(status)
                    .into_any_element()
            }
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(self.render_files_head(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(content)
                    .children(details),
            )
            .into_any_element()
    }

    /// 量内容那一块多宽：放不放得下大纲看它，变了要重画。
    fn width_probe(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (wide, this) = (self.files.page_width.clone(), cx.entity());
        canvas(
            move |bounds, window, _| {
                if wide.replace(bounds.size.width) != bounds.size.width {
                    window.on_next_frame(move |_, cx| this.update(cx, |_, cx| cx.notify()));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// 顶栏（同 Git 页）：左边面包屑「仓库 / 目录 / 文件名」和状态，右边保存、改动、历史、新建会话
    /// （Markdown、网页前面多「源文件｜预览」，网页还多「在浏览器中打开」，有标题的多「大纲」），最右详情
    /// 面板和「⋯」。
    fn render_files_head(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg, hover, warning) = (
            theme.muted_foreground,
            theme.foreground,
            theme.list_hover,
            theme.warning,
        );
        let tones = ui::tones(cx);
        let tab = self.files.active_tab();
        let path = tab.map(|tab| tab.path.clone());
        let text = tab.and_then(OpenFile::text);
        let (dirty, saving, readonly) = (
            text.is_some_and(|doc| doc.dirty),
            text.is_some_and(|doc| doc.saving),
            text.is_some_and(|doc| doc.readonly.is_some()),
        );
        let deleted = tab.is_some_and(|tab| tab.deleted);
        let mark = path.as_deref().and_then(|path| self.files.mark(path));
        let image = tab.and_then(OpenFile::image);
        let saving = saving || image.is_some_and(|doc| doc.saving);
        let can_save = match image {
            Some(doc) => doc.can_save(),
            None => text.is_some() && !readonly && !saving && (dirty || deleted),
        };
        // 图片转过了、存不回的
        let fixed = (image.filter(|doc| doc.turns != 0)).and_then(|doc| doc.fixed.clone());
        let rendered = tab.is_some_and(|tab| tab.previewing());
        let shown = (tab.filter(|tab| tab.converted())).map(|tab| tab.id);
        let inside = path.as_deref().and_then(|path| self.files.archive_of(path));
        let inside = inside.is_some();
        let by: Option<SharedString> = tab
            .filter(|tab| tab.by.kind == "preview" && !tab.by.plugin.is_empty())
            .map(|tab| tf!("由 {plugin} 预览", plugin = tab.by.plugin.as_str()).into());
        let slash = || div().flex_none().text_color(tones.dim).child("/");
        // 面包屑：一段一段的路径（点一段在目录树里显示出来），文件名不弱化；仓库名在窗口的标签行上
        let mut crumb = super::head::crumb_row();
        match &path {
            None => {
                crumb = crumb.child(
                    div()
                        .flex_none()
                        .text_color(tones.dim)
                        .child(tr("未打开文件")),
                );
            }
            Some(path) => {
                let parts: Vec<&str> = path.split('/').collect();
                let mut so_far = String::new();
                for (ix, part) in parts.iter().enumerate() {
                    so_far = super::files::join(&so_far, part);
                    let last = ix + 1 == parts.len();
                    let target = so_far.clone();
                    if ix > 0 {
                        crumb = crumb.child(slash());
                    }
                    crumb = crumb.child(
                        div()
                            .id(("crumb", ix))
                            .whitespace_nowrap()
                            .truncate()
                            .cursor_pointer()
                            .when(last, |d| {
                                d.text_color(fg)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .flex_shrink(1.)
                                    .min_w(px(40.))
                            })
                            .when(!last, |d| {
                                d.text_color(muted)
                                    .flex_shrink(4.)
                                    .min_w(px(18.))
                                    .hover(|s| s.text_color(fg))
                            })
                            .child(ui::one_line(part.to_string()))
                            .tooltip(|window, cx| ui::tip(tr("在目录树中显示"), window, cx))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.reveal_in_tree(&target, cx)),
                            ),
                    );
                }
            }
        }
        // 状态：几个字
        let state = |text: &'static str, color: Hsla| {
            div()
                .flex_none()
                .whitespace_nowrap()
                .text_size(ui::text_px(12.5))
                .text_color(color)
                .child(text)
        };
        let states = h_flex()
            .flex_none()
            .ml(px(8.))
            .gap(px(10.))
            .when(shown.is_some(), |d| {
                let by = by.clone();
                d.child(
                    state(tr("预览"), muted)
                        .id("file-preview-by")
                        .when_some(by, |state, by| {
                            state.tooltip(move |window, cx| ui::tip(by.clone(), window, cx))
                        }),
                )
            })
            .when(dirty, |d| d.child(state(tr("未保存"), fg)))
            .when(deleted, |d| d.child(state(tr("已删除"), muted)))
            .when(readonly, |d| d.child(state(tr("只读"), muted)))
            .when_some(mark.filter(|_| !deleted), |d, kind| {
                let (text, color) = match kind {
                    Kind::Untracked => (tr("未跟踪"), muted),
                    Kind::Added => (tr("新增"), muted),
                    Kind::Conflicted => (tr("有冲突"), warning),
                    _ => (tr("已修改"), muted),
                };
                d.child(state(text, color))
            });
        let on_file = path.is_some();
        // 不是仓库的目录没有历史
        let has_history = on_file && !self.is_plain() && !inside;
        let changed = mark.is_some();
        let (changes_path, history_path) = (path.clone(), path.clone());
        // 有两面的：「源文件｜预览」（原型 `.segs`）；插件预览的停上去写是哪个插件
        let segments = tab.is_some_and(OpenFile::has_preview).then(|| {
            let key = fr_ui::keymap::label("file.preview", cx);
            let side = |preview: bool, label: &'static str| {
                let on = preview == rendered;
                let tip = match (preview, on) {
                    (true, true) => by.clone(),
                    (true, false) => key.clone().map(Into::into).or_else(|| by.clone()),
                    (false, true) => None,
                    (false, false) => key.clone().map(SharedString::from),
                };
                let id = match preview {
                    true => "file-view-preview",
                    false => "file-view-source",
                };
                (ui::seg(id, label, on, cx).test_support())
                    .when(!on, |seg| {
                        seg.on_click(
                            cx.listener(|this, _, window, cx| this.toggle_preview(window, cx)),
                        )
                    })
                    .when_some(tip, |seg, tip| {
                        seg.tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                    })
            };
            ui::segs(cx)
                .mr(px(4.))
                .child(side(false, tr("源文件")))
                .child(side(true, tr("预览")))
        });
        // 大纲：Markdown 都有这个按钮，没有标题的按不动；转出来的有标题才有
        let heads = tab.is_some_and(|tab| !tab.outline.is_empty());
        let words = tab.is_some_and(|tab| {
            tab.text().is_some() && !tab.via_plugin() && fr_ui::open_with::is_markdown(&tab.path)
        });
        let outline = (heads || words).then(|| {
            let tip = if heads {
                tr("大纲")
            } else {
                tr("此文件没有标题")
            };
            let button = match heads {
                true => {
                    let on = self.outline_open(cx);
                    ui::head_button("file-outline", IconName::ListTree, on, cx)
                        .aria_selected(on)
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_outline(cx)))
                }
                false => icon_button("file-outline", IconName::ListTree, false, cx),
            };
            button
                .test_support()
                .tooltip(move |window, cx| ui::tip(tip, window, cx))
        });
        // 保存：有得存时是主按钮，没得存时变淡
        let save_tip: Option<SharedString> = match can_save {
            true => fr_ui::keymap::label("file.save", cx).map(Into::into),
            false if fixed.is_some() => fixed,
            false if text.is_some() && !readonly && !saving => Some(tr("无未保存的修改").into()),
            false => None,
        };
        let save = Button::new("file-save")
            .flex_none()
            .map(|button| match can_save || saving {
                true => button.primary(),
                false => button.secondary(),
            })
            .loading(saving)
            .disabled(!can_save)
            .on_click(cx.listener(|this, _, window, cx| this.save_active_file(window, cx)));
        let save = ui::page_button(save, tr("保存"));
        let save = div()
            .id("file-save-tip")
            .flex_none()
            .ml(px(4.))
            .child(save)
            .when_some(save_tip, |save, tip| {
                save.tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
            });
        // 预览着的改不了：保存的位置换成下载（主机上的）和用默认程序打开
        let converted = shown.is_some();
        let outside = shown.map(|id| {
            let act = |id: &'static str, icon: IconName, label: &'static str| {
                h_flex()
                    .id(id)
                    .test_support()
                    .flex_none()
                    .h(px(30.))
                    .px(px(8.))
                    .gap(px(7.))
                    .rounded(px(8.))
                    .text_size(ui::text_px(13.))
                    .text_color(muted)
                    .cursor_pointer()
                    .hover(|s| s.bg(hover).text_color(fg))
                    .child(Icon::new(icon).size(px(15.)))
                    .child(label)
            };
            let far = self.entry.server.is_some() || inside;
            let download = (path.clone().filter(|_| far)).map(|path| {
                act("preview-download", IconName::Download, tr("下载…")).on_click(cx.listener(
                    move |this, _, window, cx| this.download_file(path.clone(), window, cx),
                ))
            });
            let open = act("preview-open", IconName::ExternalLink, tr("用默认程序打开")).on_click(
                cx.listener(move |this, _, window, cx| this.open_externally(id, window, cx)),
            );
            h_flex()
                .flex_none()
                .gap(px(4.))
                .children(download)
                .children((!inside).then_some(open))
        });
        let changes = icon_button("file-changes", IconName::FileDiff, changed, cx)
            .tooltip(move |window, cx| {
                let text = match changed {
                    true => tr("在「本地修改」中查看改动"),
                    false => tr("无未提交的改动"),
                };
                ui::tip(text, window, cx)
            })
            .when(changed, |button| {
                button.on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(path) = changes_path.clone() {
                        this.show_file_changes(path, window, cx);
                    }
                }))
            });
        let history = icon_button("file-history", IconName::FileClock, has_history, cx)
            .tooltip(|window, cx| ui::tip(tr("查看改过此文件的提交"), window, cx))
            .when(has_history, |button| {
                button.on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(path) = history_path.clone() {
                        this.show_page(Page::Git, window, cx);
                        this.show_file_history(path, window, cx);
                    }
                }))
            });
        // 新建会话：开在文件所在的目录（没打开文件时在仓库根）
        let dir = path
            .as_deref()
            .map(|path| self.files.dir_beside(path).to_string())
            .unwrap_or_default();
        let session_tip = match on_file {
            true => tr("在文件所在目录新建会话"),
            false => tr("新建会话"),
        };
        let session = div()
            .id("file-session-tip")
            .flex_none()
            .tooltip(move |window, cx| ui::tip(session_tip, window, cx))
            .child(
                Button::new("file-session")
                    .ghost()
                    .small()
                    .w(px(28.))
                    .h(px(28.))
                    .rounded(px(7.))
                    .icon(
                        Icon::new(IconName::SquarePen)
                            .size(px(16.))
                            .text_color(muted),
                    )
                    .dropdown_menu_with_anchor(Anchor::TopRight, self.presets_menu_in(dir, cx)),
            );
        // 网页、SVG 多一个「在浏览器中打开」
        let web = path
            .as_deref()
            .filter(|path| fr_ui::open_with::is_web(path))
            .map(str::to_string);
        let browser = web.map(|web| {
            icon_button("file-browser", IconName::Globe, true, cx)
                .tooltip(|window, cx| ui::tip(tr("在浏览器中打开"), window, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_in_browser(web.clone(), window, cx)
                }))
        });
        let more = match path {
            Some(path) => {
                super::more_tools("file-more", self.file_head_menu(path, cx)).into_any_element()
            }
            None => icon_button("file-more", IconName::Ellipsis, false, cx).into_any_element(),
        };
        h_flex()
            .h(px(HEAD_HEIGHT))
            .flex_none()
            .pl(px(20.))
            .pr(px(14.))
            .gap(px(4.))
            .child(crumb)
            .child(states)
            .child(div().flex_1().min_w(px(12.)))
            .children(segments)
            .children(outline)
            .children(outside)
            .child(changes)
            .child(history)
            .child(session)
            .children(browser)
            .child(
                ui::head_button("repo-details", IconName::PanelRight, self.details_open, cx)
                    .tooltip(|window, cx| ui::tip(tr("详情面板"), window, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_details(cx))),
            )
            .child(more)
            .children((!converted && on_file).then_some(save))
            .into_any_element()
    }

    /// 顶栏「⋯」：逐行追溯，复制路径，打开方式，下载或在资源管理器中显示，VS Code，重命名、删除。
    fn file_head_menu(
        &self,
        path: String,
        cx: &mut Context<Self>,
    ) -> impl Fn(
        gpui_kit::component::menu::PopupMenu,
        &mut Window,
        &mut Context<gpui_kit::component::menu::PopupMenu>,
    ) -> gpui_kit::component::menu::PopupMenu
    + 'static {
        let view = cx.entity().downgrade();
        let remote = self.entry.server.is_some();
        // 不是仓库的目录没有历史
        let plain = self.is_plain();
        let server = self
            .entry
            .server
            .as_deref()
            .and_then(|id| self.app.read(cx).server(id))
            .map(|server| server.destination.clone());
        let (app, server_id, root) = (
            self.app.clone(),
            self.entry.server.clone(),
            self.entry.path.clone(),
        );
        move |menu, window, cx| {
            let Some(this) = view.upgrade() else {
                return menu;
            };
            if this.read(cx).files.archive_of(&path).is_some() {
                return inside_menu(menu, &view, &path, (false, false), window, cx);
            }
            let full_remote = format!("{}/{path}", root.trim_end_matches('/'));
            let item = |label, run| view_item(&view, label, run);
            let (blame, full, relative, download, reveal, vscode, rename, delete) = (
                path.clone(),
                path.clone(),
                path.clone(),
                path.clone(),
                path.clone(),
                path.clone(),
                path.clone(),
                path.clone(),
            );
            let server = server.clone();
            let menu = match plain {
                true => menu,
                false => menu
                    .item(item(
                        tr("逐行追溯"),
                        Box::new(move |this, window, cx| {
                            this.show_page(Page::Git, window, cx);
                            this.show_blame(blame.clone(), cx);
                        }),
                    ))
                    .separator(),
            };
            let mut menu = menu
                .item(item(
                    tr("复制路径"),
                    Box::new(move |this, _, cx| this.copy_path(&full, false, cx)),
                ))
                .item(item(
                    tr("复制相对路径"),
                    Box::new(move |this, _, cx| this.copy_path(&relative, true, cx)),
                ))
                .separator();
            menu = open_items(menu, &view, &path, window, cx);
            menu = match remote {
                true => {
                    let menu = match &server_id {
                        Some(server) => fr_ui::mapping::menu_items(
                            menu,
                            &app,
                            server,
                            &full_remote,
                            false,
                            &root,
                            cx,
                        ),
                        None => menu,
                    };
                    menu.item(item(
                        tr("下载…"),
                        Box::new(move |this, window, cx| {
                            this.download_file(download.clone(), window, cx)
                        }),
                    ))
                }
                false => menu.item(item(
                    fr_ui::shell::reveal_label(),
                    Box::new(move |this, window, cx| {
                        let path = this.full_path(&reveal);
                        let result = fr_ui::shell::reveal_in_explorer(&path);
                        fr_ui::shell::report(result, window, cx);
                    }),
                )),
            };
            // 经别的服务器连的（A>B）：本机连不到它，VS Code 打不开
            let relayed = remote && server.is_none();
            let menu = menu
                .when(!relayed, |menu| {
                    menu.item(item(
                        tr("在 VS Code 中打开"),
                        Box::new(move |this, window, cx| {
                            let path = this.full_path(&vscode);
                            let result = match &server {
                                Some(destination) => {
                                    fr_ui::shell::open_vscode_remote(destination, &path)
                                }
                                None => fr_ui::shell::open_vscode(&path),
                            };
                            fr_ui::shell::report(result, window, cx);
                        }),
                    ))
                })
                .separator()
                .item(item(
                    tr("重命名…"),
                    Box::new(move |this, window, cx| {
                        this.rename_dialog(rename.clone(), window, cx)
                    }),
                ))
                .item(item(
                    tr("删除…"),
                    Box::new(move |this, window, cx| {
                        this.delete_dialog(delete.clone(), window, cx)
                    }),
                ));
            file_commands(menu, &this, &path, cx)
        }
    }

    /// 编辑区上面的提示条：冲突、文件被删、只读的原因。
    fn render_file_banner(&self, tab: &OpenFile, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme();
        let (warning, muted) = (theme.warning, theme.muted_foreground);
        let id = tab.id;
        let doc = tab.text();
        let bar = |color: Hsla, icon: IconName, text: SharedString| {
            h_flex()
                .card_face(cx)
                .flex_none()
                .min_h(px(40.))
                .mx(px(12.))
                .mb(px(8.))
                .pl(px(14.))
                .pr(px(8.))
                .py(px(6.))
                .gap(px(8.))
                .rounded(px(12.))
                .text_size(ui::text_px(13.))
                .child(ui::icon(icon).flex_none().text_color(color))
                .child(div().flex_1().min_w_0().whitespace_normal().child(text))
        };
        if doc.is_some_and(|doc| doc.conflict) {
            let text = match tab.deleted {
                true => tr("磁盘文件已删除，仍有未保存的修改。"),
                false => tr("其他程序已修改磁盘文件，与未保存的修改冲突。"),
            };
            return Some(
                bar(warning, IconName::TriangleAlert, text.into())
                    .child(
                        Button::new("conflict-reload")
                            .secondary()
                            .small()
                            .label(tr("使用磁盘版本"))
                            .disabled(tab.deleted)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.reload_file(id, window, cx)
                            })),
                    )
                    .child(
                        Button::new("conflict-keep")
                            .secondary()
                            .small()
                            .label(tr("保留我的修改"))
                            .tooltip(tr("保存时将覆盖磁盘文件"))
                            .on_click(cx.listener(move |this, _, _, cx| this.keep_mine(id, cx))),
                    )
                    .child(
                        Button::new("conflict-overwrite")
                            .small()
                            .primary()
                            .label(tr("覆盖保存"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.save_file(id, true, window, cx)
                            })),
                    )
                    .into_any_element(),
            );
        }
        if tab.deleted {
            let text = match doc.is_some() {
                true => tr("磁盘文件已删除，保存时将重新创建。"),
                false => tr("磁盘文件已删除。"),
            };
            return Some(
                bar(warning, IconName::TriangleAlert, text.into())
                    .child(
                        Button::new("deleted-close")
                            .secondary()
                            .small()
                            .label(tr("关闭"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.close_file_tab(id, window, cx)
                            })),
                    )
                    .into_any_element(),
            );
        }
        // 预览着的用默认程序打开：下载、传回去的进度和提示写在这里（卡片上的那几样）
        if let Body::Opaque(card) = &tab.body
            && tab.converted()
        {
            if let Some((label, sent, total)) = &card.busy {
                let text = match total {
                    0 => label.clone(),
                    total => {
                        format!("{label} {} / {}", human_size(*sent), human_size(*total)).into()
                    }
                };
                return Some(
                    bar(muted, IconName::HardDriveDownload, text)
                        .child(
                            Button::new("preview-cancel")
                                .secondary()
                                .small()
                                .label(tr("取消"))
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.cancel_fetch(id, cx)),
                                ),
                        )
                        .into_any_element(),
                );
            }
            if card.local.as_ref().is_some_and(|copy| copy.changed) {
                let text = tr("本机副本已修改，尚未上传至远程主机。");
                return Some(
                    bar(warning, IconName::TriangleAlert, text.into())
                        .child(
                            Button::new("preview-upload-back")
                                .small()
                                .primary()
                                .label(tr("上传并覆盖"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.upload_back(id, window, cx)
                                })),
                        )
                        .into_any_element(),
                );
            }
        }
        // 插件转的是主机上存着的那份
        if tab.via_plugin() && doc.is_some_and(|doc| doc.dirty) {
            let bar = bar(muted, IconName::Info, tr("预览不含未保存的修改。").into());
            return Some(
                bar.id("file-preview-old")
                    .test_support()
                    .child(
                        Button::new("file-preview-save")
                            .secondary()
                            .small()
                            .label(tr("保存"))
                            .disabled(doc.is_some_and(|doc| doc.saving))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.save_file(id, false, window, cx)
                            })),
                    )
                    .into_any_element(),
            );
        }
        if tab.shown_web().is_some() && doc.is_some_and(|doc| doc.dirty) {
            let bar = bar(muted, IconName::Info, tr("预览显示已保存版本。").into());
            return Some(bar.id("file-saved-only").test_support().into_any_element());
        }
        let reason = doc.and_then(|doc| doc.readonly)?;
        let bar = bar(muted, IconName::Lock, reason.into()).id("file-readonly");
        Some(bar.test_support().aria_label(reason).into_any_element())
    }

    fn render_editor(&self, doc: &TextDoc) -> AnyElement {
        Editor::new(&doc.editor)
            .bordered(false)
            .readonly(doc.readonly.is_some())
            .size_full()
            .into_any_element()
    }

    /// 图片：在原处缩放、拖动、左右转（[`Enlarge::inline`]），工具条浮在下面，尺寸写在状态条上。
    fn render_image(&self, tab: &OpenFile, doc: &ImageDoc, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let id = tab.id;
        // 转过以后工具条上多一个「保存」；存不回的按不动，写明原因
        let save =
            (doc.turns != 0).then(|| {
                let ready = doc.can_save();
                let tip = match &doc.fixed {
                    Some(why) => why.clone(),
                    None => tr("保存旋转后的图片").into(),
                };
                div()
                    .id("image-save")
                    .test_support()
                    .aria_label(tip.clone())
                    .flex_none()
                    .h(px(30.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .rounded(px(8.))
                    .text_size(ui::text_px(12.5))
                    .bg(theme.primary)
                    .text_color(theme.primary_foreground)
                    .child(tr("保存"))
                    .tooltip(move |window, cx| ui::full_text_tip(tip.clone(), window, cx))
                    .when(!ready, |save| save.opacity(0.45))
                    .when(ready, |save| {
                        save.cursor_pointer()
                            .hover(|s| s.bg(theme.primary_hover))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.save_turned(id, window, cx)
                            }))
                    })
                    .into_any_element()
            });
        let view = cx.weak_entity();
        let image = Enlarge::inline(("file-image", id), doc.image.clone(), &doc.focus)
            .turns(doc.turns, move |turns, _, cx| {
                view.update(cx, |this, cx| this.turn_image(id, turns, cx))
                    .ok();
            })
            .still(doc.saving)
            .tools(save);
        div()
            .size_full()
            .bg(theme.foreground.opacity(0.04))
            .child(image)
            .into_any_element()
    }

    /// 不在这里显示的文件：一张卡片，说清楚是什么、多大，给出能做的事。
    fn render_opaque(&self, tab: &OpenFile, doc: &OpaqueDoc, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, accent, warning, track) = (
            theme.muted_foreground,
            theme.primary,
            theme.warning,
            theme.secondary,
        );
        let (ground, act) = (theme.list_active, theme.link);
        let id = tab.id;
        let remote = self.entry.server.is_some();
        let path = tab.path.clone();
        // 类型和「二进制文件」不另外解释（下面就是「用默认程序打开」）；大文件写上限
        let (kind, why): (SharedString, Option<String>) = match &doc.reason {
            Opaque::Kind(kind) => ((*kind).into(), None),
            Opaque::Refused(why) => (why.clone(), None),
            Opaque::Binary => (tr("二进制文件").into(), None),
            Opaque::Large => (
                tr("大文件").into(),
                Some(tf!(
                    "编辑器文件大小上限：{limit}。",
                    limit = human_size(match super::files::classify(&tab.path) {
                        super::files::Class::Image(_) => super::files::IMAGE_LIMIT,
                        _ => super::files::TEXT_LIMIT,
                    })
                )),
            ),
        };
        let busy = doc.busy.clone();
        let changed = doc.local.as_ref().is_some_and(|copy| copy.changed);
        let local = doc
            .local
            .as_ref()
            .map(|copy| copy.path.to_string_lossy().into_owned());
        let zip = tab.by.kind == "files" && self.files.is_archive(&tab.path);
        let inside = self.files.archive_of(&tab.path).is_some();
        // 不能嵌着看的 PDF：在浏览器里看
        let web = super::pdf::outside(&tab.path, cx);
        let browse = web.then(|| {
            let path = path.clone();
            Button::new("opaque-browser")
                .primary()
                .small()
                .label(tr("在浏览器中打开"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_in_browser(path.clone(), window, cx)
                }))
        });
        // 开着时插件才装上的压缩包：去树里展开。压缩包里的只能下载
        let expand =
            zip.then(|| {
                let path = tab.path.clone();
                Button::new("opaque-expand")
                    .primary()
                    .small()
                    .label(tr("在目录树中展开"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.go_to_dir(path.clone(), window, cx)
                    }))
            });
        let actions = match inside {
            true => h_flex().gap(px(8.)).children(browse).child({
                let path = path.clone();
                Button::new("opaque-download")
                    .secondary()
                    .when(!web, |button| button.primary())
                    .small()
                    .label(tr("下载…"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.download_file(path.clone(), window, cx)
                    }))
            }),
            false => h_flex()
                .gap(px(8.))
                .children(expand)
                .children(browse)
                .child(
                    Button::new("opaque-open")
                        .secondary()
                        .when(!zip && !web, |button| button.primary())
                        .small()
                        .label(tr("用默认程序打开"))
                        .disabled(busy.is_some())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_externally(id, window, cx)
                        })),
                )
                .map(|row| match remote {
                    true => row.child(
                        Button::new("opaque-download")
                            .secondary()
                            .small()
                            .label(tr("下载…"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.download_file(path.clone(), window, cx)
                            })),
                    ),
                    false => row.child(
                        Button::new("opaque-reveal")
                            .secondary()
                            .small()
                            .label(fr_ui::shell::reveal_label())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let full = this.full_path(&path);
                                let result = fr_ui::shell::reveal_in_explorer(&full);
                                fr_ui::shell::report(result, window, cx);
                            })),
                    ),
                }),
        };
        let progress = busy.map(|(label, sent, total)| {
            let ratio = match total {
                0 => 0.,
                total => (sent as f32 / total as f32).clamp(0., 1.),
            };
            v_flex()
                .w_full()
                .gap(px(6.))
                .child(
                    h_flex()
                        .gap(px(8.))
                        .text_xs()
                        .text_color(muted)
                        .child(fr_ui::marks::sticks(13.))
                        .child(div().flex_1().child(match total {
                            0 => label.to_string(),
                            total => format!(
                                "{label} {} / {} · {:.0}%",
                                human_size(sent),
                                human_size(total),
                                ratio * 100.
                            ),
                        }))
                        .child(
                            Button::new("opaque-cancel")
                                .secondary()
                                .xsmall()
                                .label(tr("取消"))
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.cancel_fetch(id, cx)),
                                ),
                        ),
                )
                .child(
                    div().h(px(3.)).w_full().rounded_full().bg(track).child(
                        div()
                            .h_full()
                            .rounded_full()
                            .bg(accent)
                            .w(relative(ratio.max(0.02))),
                    ),
                )
        });
        let upload_back =
            changed.then(|| {
                h_flex()
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .gap(px(8.))
                    .rounded(px(10.))
                    .card_face(cx)
                    .text_xs()
                    .child(
                        ui::icon(IconName::TriangleAlert)
                            .flex_none()
                            .text_color(warning),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .child(tr("本机副本已修改，尚未上传至远程主机。")),
                    )
                    .child(
                        Button::new("opaque-upload-back")
                            .xsmall()
                            .primary()
                            .label(tr("上传并覆盖"))
                            .disabled(doc.busy.is_some())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.upload_back(id, window, cx)
                            })),
                    )
            });
        let copy_note = local.filter(|_| remote).map(|local| {
            ui::clipped_with_tip(
                "opaque-local",
                tf!("本机副本：{local}", local = local.clone()),
                local,
            )
            .w_full()
            .text_ellipsis_start()
            .text_size(fr_ui::ui::text_px(11.))
            .text_color(muted)
        });
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .p(px(24.))
            .child(
                v_flex()
                    .w(px(420.))
                    .max_w_full()
                    .gap(px(14.))
                    .child(
                        h_flex()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(40.))
                                    .rounded(px(10.))
                                    .bg(ground)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        Icon::new(ui::file_icon(&tab.path))
                                            .size_5()
                                            .text_color(act),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.))
                                    .child(
                                        ui::clipped("opaque-name", tab.name().to_string())
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD),
                                    )
                                    .child(
                                        div().text_xs().text_color(muted).child(format!(
                                            "{kind} · {}",
                                            human_size(tab.stat.size)
                                        )),
                                    ),
                            ),
                    )
                    .children(
                        match remote && !inside {
                            true => Some(format!(
                                "{}{}",
                                why.unwrap_or_default(),
                                tr("打开时将下载到本机临时目录。")
                            )),
                            false => why,
                        }
                        .map(|note| {
                            div()
                                .text_xs()
                                .text_color(muted)
                                .whitespace_normal()
                                .child(note)
                        }),
                    )
                    .children(upload_back)
                    .children(progress)
                    .child(actions)
                    .children(copy_note),
            )
            .into_any_element()
    }

    /// 没有打开文件时右边的样子：列出改动的文件。仓库还是空的（目录树读完了、一个文件都没有）时说
    /// 「此目录为空」、给「新建文件…」。
    fn render_files_empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        if self.files.loaded && !self.files.filtering() && self.files.rows().is_empty() {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(14.))
                .child(ui::empty_mark(Icon::new(IconName::Files).size(px(28.)), cx))
                .child(
                    div()
                        .text_size(fr_ui::ui::text_px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg)
                        .child(tr("此目录为空")),
                )
                .child(
                    Button::new("files-empty-new-main")
                        .primary()
                        .icon(ui::icon(IconName::FilePlus))
                        .label(tr("新建文件…"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            let dir = this.target_dir();
                            this.new_file_dialog(dir, window, cx);
                        })),
                )
                .into_any_element();
        }
        // 列出改动的文件（原型 `.fempty`），点一个打开；删掉的打不开，不列
        let changed: Vec<(String, Kind)> = (self.files.marked().into_iter())
            .filter(|(_, kind)| *kind != Kind::Deleted)
            .collect();
        let rest = changed.len().saturating_sub(EMPTY_MAX);
        let dim = ui::tones(cx).dim;
        let hover = cx.theme().list_hover;
        let rows: Vec<AnyElement> = (changed.iter().take(EMPTY_MAX).enumerate())
            .map(|(ix, (path, kind))| {
                let open = path.clone();
                h_flex()
                    .id(("files-empty-changed", ix))
                    .h(px(30.))
                    .px(px(10.))
                    .gap(px(8.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(|s| s.bg(hover))
                    .text_size(ui::text_px(13.5))
                    .child(file_tree::file_name(
                        ("files-empty-name", ix),
                        path,
                        path.clone(),
                        false,
                        cx,
                    ))
                    .child(mark_cell(*kind, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_file(open.clone(), true, window, cx)
                    }))
                    .into_any_element()
            })
            .collect();
        let new = ui::page_button(Button::new("files-new").secondary(), tr("新建文件…"));
        v_flex()
            .id("files-empty")
            .size_full()
            .overflow_y_scroll()
            .items_center()
            .px(px(24.))
            .pt(relative(0.08))
            .pb(px(40.))
            .child(
                v_flex()
                    .w(px(560.))
                    .max_w_full()
                    .child(
                        div()
                            .px(px(10.))
                            .text_size(ui::text_px(20.))
                            .line_height(px(30.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg)
                            .child(tr("暂无打开的文件")),
                    )
                    .when(!changed.is_empty(), |list| {
                        list.child(
                            div()
                                .px(px(10.))
                                .pt(px(14.))
                                .pb(px(4.))
                                .text_size(ui::text_px(12.))
                                .text_color(muted)
                                .child(tf!("改动的文件 · {n}", n = changed.len())),
                        )
                        .children(rows)
                        .when(rest > 0, |list| {
                            list.child(
                                div()
                                    .px(px(10.))
                                    .pt(px(4.))
                                    .text_size(ui::text_px(12.5))
                                    .text_color(dim)
                                    .child(tf!("另有 {n} 个", n = rest)),
                            )
                        })
                    })
                    .child(
                        h_flex()
                            .px(px(10.))
                            .pt(px(18.))
                            .child(new.on_click(cx.listener(|this, _, window, cx| {
                                let dir = this.target_dir();
                                this.new_file_dialog(dir, window, cx);
                            }))),
                    ),
            )
            .into_any_element()
    }

    fn render_file_note(
        &self,
        text: SharedString,
        error: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let color = if error {
            theme.danger
        } else {
            theme.muted_foreground
        };
        let id = self.files.active_tab().map(|tab| tab.id);
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                div()
                    .max_w(px(560.))
                    .text_sm()
                    .text_color(color)
                    .whitespace_normal()
                    .child(text),
            )
            .when(error, |d| {
                d.child(
                    Button::new("file-retry")
                        .secondary()
                        .small()
                        .label(tr("重试"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let Some(id) = id else {
                                return;
                            };
                            // 转不了的重转就行，不用重读
                            match this.files.tab_mut(id).is_some_and(|tab| tab.via_plugin()) {
                                true => this.turn_side(id, window, cx),
                                false => this.load_file(id, window, cx),
                            }
                        })),
                )
            })
            .into_any_element()
    }

    /// 状态条：左边是行列、自动换行，服务器上的文件接着是本机路径或映射的入口；右边是编码、换行符、
    /// 语言（文字文件）和大小。路径在顶栏的面包屑里。
    fn render_file_status(&self, tab: &OpenFile, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let fg = theme.foreground;
        let mono = theme.mono_font_family.clone();
        let id = tab.id;
        let full = self.full_path(&tab.path);
        let cell = |text: String| div().flex_none().whitespace_nowrap().child(text);
        let mut bar = h_flex()
            .flex_none()
            .h(px(STATUS_HEIGHT))
            .pl(px(20.))
            .pr(px(16.))
            .gap(px(16.))
            .text_size(fr_ui::ui::text_px(12.))
            .text_color(theme.muted_foreground);
        // 左边：光标在哪、自动换行
        if let Body::Text(doc) = &tab.body
            && !tab.via_plugin()
        {
            let position = doc.editor.read(cx).cursor_position();
            let wrap = match doc.wrap {
                true => tr("自动换行：开"),
                false => tr("自动换行：关"),
            };
            bar = bar
                .child(cell(tf!(
                    "行 {line}，列 {column}",
                    line = position.line + 1,
                    column = position.character + 1
                )))
                .child(
                    div()
                        .id("file-wrap")
                        .test_support()
                        .flex_none()
                        .cursor_pointer()
                        .hover(|s| s.text_color(fg))
                        .child(wrap)
                        .on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.toggle_wrap(id, window, cx)
                            }),
                        ),
                );
        }
        // 服务器上的文件：映射到本机了就写出本机路径（点一下复制），没有就给一个去映射的入口
        if let Some(server) = self.entry.server.clone() {
            let app = self.app.clone();
            let state = app.read(cx);
            let link = |id: &'static str| {
                h_flex()
                    .id(id)
                    .flex_none()
                    .max_w(px(360.))
                    .gap(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.text_color(fg))
            };
            // 三种都带盘的图标、都有提示：点了会做什么，一看就知道
            let drive = || Icon::new(IconName::HardDrive).size_3().flex_none();
            let cell = if let Some(local) = state.local_path(&server, &full) {
                let copy = local.clone();
                let tip: SharedString = format!("{local}\n{}", tr("点击复制本机路径")).into();
                link("file-local-path")
                    .child(drive())
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_ellipsis_start()
                            .font_family(mono)
                            .child(local),
                    )
                    .tooltip(move |window, cx| ui::full_text_tip(tip.clone(), window, cx))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                    }))
            } else if let Some(mapping) = state.covering(&server, &full) {
                let id = mapping.id.clone();
                let app = app.clone();
                let tip: SharedString =
                    tf!("立即映射到 {local}", local = mapping.local_root()).into();
                link("file-map-now")
                    .child(drive())
                    .child(tr("立即映射"))
                    .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                    .on_click(move |_, _, cx| app.update(cx, |app, cx| app.mount_mapping(&id, cx)))
            } else {
                let (app, root) = (app.clone(), self.entry.path.clone());
                link("file-map")
                    .child(drive())
                    .child(tr("映射到本机…"))
                    .tooltip(|window, cx| ui::tip(tr("映射后可用本机程序打开"), window, cx))
                    .on_click(move |_, window, cx| {
                        fr_ui::mapping::map_dialog(
                            app.clone(),
                            server.clone(),
                            root.clone(),
                            None,
                            window,
                            cx,
                        )
                    })
            };
            bar = bar.child(cell);
        }
        if let Some((width, height)) = tab.image().and_then(ImageDoc::seen_size) {
            let size = format!("{width} × {height}");
            let size = cell(size.clone()).id("image-size").aria_label(size);
            bar = bar.child(size.test_support());
        }
        // 预览着的：几行、几页，哪些没给全
        if let Some(shown) = tab.shown() {
            let note = shown.read(cx).note(cx);
            bar = bar.child(
                ui::clipped("preview-note", note.clone())
                    .test_support()
                    .aria_label(note),
            );
        }
        bar = bar.child(div().flex_1());
        match &tab.body {
            Body::Text(_) if tab.via_plugin() => {
                bar = bar.child(cell(human_size(tab.stat.size)));
            }
            Body::Text(doc) => {
                bar = bar
                    .child(cell(match doc.bom {
                        true => format!("{} BOM", doc.encoding.label()),
                        false => doc.encoding.label().to_string(),
                    }))
                    .child(cell(if doc.crlf { "CRLF" } else { "LF" }.to_string()))
                    .child(cell(doc.language.to_string()))
                    .child(cell(human_size(tab.stat.size)));
            }
            Body::Image(_) | Body::Opaque(_) => {
                let size = human_size(tab.stat.size);
                let size = cell(size.clone()).id("file-size").aria_label(size);
                bar = bar.child(size.test_support());
            }
            Body::Loading | Body::Failed(_) => {}
        }
        bar.into_any_element()
    }
}
