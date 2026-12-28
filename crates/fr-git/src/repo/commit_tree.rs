//! 提交详情里看那个提交时的全部文件：左边按目录排、目录先收着，点一个文件右边是它那时的内容（只读），
//! 可以另存到本机。
//!
//! 文件清单是 `git ls-tree -r`，内容是 `git show 提交:路径`，本机和服务器上的仓库一样。

use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;

use fr_core::i18n::tr;
use fr_core::repo::{BlobAsk, TreeAsk};
use fr_core::tf;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::RepoView;
use super::diff_tools::tool;
use super::file_tree::{self, Row as ListRow};
use super::history::{Look, note, small_row};

/// 预览最多读这么大
const MAX_PREVIEW: usize = 4 * 1024 * 1024;
/// 另存时最多取这么大
const SAVE_MAX: u64 = 512 << 20;

/// 一个提交时的全部文件。
pub(super) struct CommitTree {
    commit: String,
    paths: Vec<String>,
    loading: bool,
    error: Option<SharedString>,
    /// 展开了的目录
    open: HashSet<String>,
    /// 照过滤框里的字排好的行；清单、展开的变了清掉重排
    rows: Option<(String, Rc<Vec<ListRow>>)>,
    _task: Option<Task<()>>,
}

impl CommitTree {
    /// 照过滤框里的字排的行：没变就用排好的。
    fn shown_rows(&mut self, needle: &str) -> Rc<Vec<ListRow>> {
        if let Some((by, rows)) = &self.rows
            && by == needle
        {
            return rows.clone();
        }
        let files: Vec<(&str, usize)> = (self.paths.iter().enumerate())
            .filter(|(_, path)| file_tree::matches(path, needle))
            .map(|(ix, path)| (path.as_str(), ix))
            .collect();
        let open = &self.open;
        let folded = |path: &str| needle.is_empty() && !open.contains(path);
        let rows = Rc::new(file_tree::rows(&files, true, &folded));
        self.rows = Some((needle.to_string(), rows.clone()));
        rows
    }
}

/// 点开看的一个文件。
pub(super) struct Preview {
    path: String,
    editor: Option<Entity<EditorState>>,
    /// 显示不了时的说明（二进制、太大、读不出来）
    note: Option<SharedString>,
    loading: bool,
    _task: Option<Task<()>>,
}

impl RepoView {
    /// 看着的提交换了：全部文件开着的话重读清单，预览收起。
    pub(super) fn commit_tree_follow(&mut self, cx: &mut Context<Self>) {
        self.history.preview = None;
        if self.history.on_all_files() {
            self.ensure_commit_tree(cx);
        }
    }

    /// 读看着的那个提交的全部文件（读过的不再读）。
    pub(super) fn ensure_commit_tree(&mut self, cx: &mut Context<Self>) {
        let Some(commit) = self.history.details_id() else {
            return;
        };
        if self
            .history
            .tree
            .as_ref()
            .is_some_and(|tree| tree.commit == commit)
        {
            return;
        }
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let request = channel.repo_tree(&TreeAsk {
            repo: self.entry.path.clone(),
            rev: commit.clone(),
        });
        let task = cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |this, cx| {
                let Some(tree) = &mut this.history.tree else {
                    return;
                };
                tree.loading = false;
                tree.rows = None;
                match result {
                    Ok(paths) => tree.paths = paths,
                    Err(err) => tree.error = Some(format!("{err:#}").into()),
                }
                cx.notify();
            })
            .ok();
        });
        self.history.tree = Some(CommitTree {
            commit,
            paths: Vec::new(),
            loading: true,
            error: None,
            open: HashSet::new(),
            rows: None,
            _task: Some(task),
        });
    }

    /// 全部文件的清单（目录先收着；过滤时全展开）。
    pub(super) fn render_commit_tree(
        &mut self,
        needle: &str,
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let said = |text: SharedString, color: Hsla| {
            div()
                .px(px(20.))
                .py(px(4.))
                .text_size(ui::text_px(12.5))
                .text_color(color)
                .whitespace_normal()
                .child(text)
                .into_any_element()
        };
        let Some(tree) = &mut self.history.tree else {
            return div().into_any_element();
        };
        if tree.loading {
            return said(tr("正在读取文件清单…").into(), look.muted);
        }
        if let Some(error) = &tree.error {
            let text = tf!("读取文件清单失败：{err}", err = error.to_string());
            return said(text.into(), look.danger);
        }
        let rows = tree.shown_rows(needle);
        if rows.is_empty() {
            return said(tr("没有匹配的文件").into(), look.muted);
        }
        uniform_list(
            "details-tree",
            rows.len(),
            cx.processor(move |this, range: Range<usize>, _window, cx| {
                range
                    .filter_map(|ix| {
                        let row = this.render_tree_row(ix, rows.get(ix)?, look, cx)?;
                        Some(div().w_full().h(px(28.)).px(px(6.)).child(row))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .size_full()
        .pb(px(8.))
        .into_any_element()
    }

    fn render_tree_row(
        &self,
        row_ix: usize,
        row: &ListRow,
        look: Look,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tree = self.history.tree.as_ref()?;
        Some(match row {
            ListRow::Dir {
                path,
                label,
                depth,
                files,
                open,
            } => {
                let key = path.clone();
                // 收着、打开的文件在里面
                let on = !open
                    && (self.history.preview.as_ref())
                        .is_some_and(|shown| file_tree::within(&shown.path, path));
                small_row(("tree-dir", row_ix), *depth, on, look)
                    .w_full()
                    .aria_label(path.clone())
                    .aria_selected(on)
                    .test_support()
                    .children(file_tree::dir_cells(
                        ("tree-dir-name", row_ix),
                        label,
                        path,
                        *files,
                        *open,
                        cx,
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(tree) = &mut this.history.tree {
                            if !tree.open.remove(&key) {
                                tree.open.insert(key.clone());
                            }
                            tree.rows = None;
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            }
            ListRow::File { index, depth } => {
                let path = tree.paths.get(*index)?.clone();
                let name = file_tree::split_name(&path).1.to_string();
                let on = (self.history.preview.as_ref()).is_some_and(|shown| shown.path == path);
                let menu =
                    self.tree_file_menu(path.clone(), Some((tree.commit.clone(), false)), cx);
                small_row(("tree-file", row_ix), *depth, on, look)
                    .w_full()
                    .aria_label(path.clone())
                    .aria_selected(on)
                    .test_support()
                    .child(div().flex_none().w(px(file_tree::FILE_LEAD)))
                    .child(ui::icon(IconName::File).flex_none().text_color(look.muted))
                    .child(ui::clipped(("tree-file-name", row_ix), name).flex_1())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_tree_file(path.clone(), window, cx)
                    }))
                    .context_menu(menu)
                    .into_any_element()
            }
        })
    }

    /// 全部文件里一个文件的右键菜单：看历史、逐行追溯（原有的），加上另存。
    fn tree_file_menu(
        &self,
        path: String,
        at: Option<(String, bool)>,
        cx: &mut Context<Self>,
    ) -> super::menus::MenuFn {
        let base = self.tracked_file_menu(path.clone(), at, cx);
        let view = cx.entity().downgrade();
        let commit = self.history.tree.as_ref().map(|tree| tree.commit.clone());
        Box::new(move |menu, window, cx| {
            let menu = base(menu, window, cx);
            // 全部文件里的都在这个提交里有：只给「恢复到此提交中的版本」那一组
            let menu = match &commit {
                Some(commit) => {
                    super::restore::restore_items(menu.separator(), &view, &path, commit)
                }
                None => menu,
            };
            let (view, path) = (view.clone(), path.clone());
            menu.separator().item(
                gpui_kit::component::menu::PopupMenuItem::new(tr("另存此版本…")).on_click(
                    move |_, window, cx| {
                        view.update(cx, |this, cx| this.save_tree_file(path.clone(), window, cx))
                            .ok();
                    },
                ),
            )
        })
    }

    /// 在右边打开看着的提交里的一个文件（只读）。
    fn open_tree_file(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(commit) = self.history.tree.as_ref().map(|tree| tree.commit.clone()) else {
            return;
        };
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let request = channel.repo_blob(&BlobAsk {
            repo: self.entry.path.clone(),
            path: path.clone(),
            rev: Some(commit.clone()),
            max_bytes: Some(MAX_PREVIEW as u64),
            ..Default::default()
        });
        let shown = path.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = request.await;
            this.update_in(cx, |this, window, cx| {
                let Some(preview) = &mut this.history.preview else {
                    return;
                };
                if preview.path != shown {
                    return;
                }
                preview.loading = false;
                match result {
                    Err(err) => {
                        preview.note = Some(tf!("无法读取：{err}", err = format!("{err:#}")).into())
                    }
                    Ok((blob, _)) if blob.truncated => {
                        preview.note = Some(
                            tf!(
                                "文件过大（{size}）",
                                size = fr_ui::text::human_size(blob.size)
                            )
                            .into(),
                        )
                    }
                    Ok((_, bytes)) if bytes[..bytes.len().min(8000)].contains(&0) => {
                        preview.note = Some(tr("二进制文件").into())
                    }
                    Ok((_, bytes)) => {
                        let text = fr_ui::text::decode(&bytes).replace("\r\n", "\n");
                        let (lang, _) = super::files::language(&shown);
                        let editor = cx.new(|cx| {
                            EditorState::new(window, cx)
                                .language(lang)
                                .line_number(true)
                                .searchable(true)
                        });
                        editor.update(cx, |state, cx| state.set_value(text, window, cx));
                        preview.editor = Some(editor);
                    }
                }
                cx.notify();
            })
            .ok();
        });
        self.history.preview = Some(Preview {
            path,
            editor: None,
            note: None,
            loading: true,
            _task: Some(task),
        });
        cx.notify();
    }

    /// 把看着的提交里的一个文件存到本机（先问存到哪）。
    pub(super) fn save_tree_file(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let commit = self
            .history
            .tree
            .as_ref()
            .map(|tree| tree.commit.clone())
            .or_else(|| self.history.details_id());
        let (Some(commit), Some(channel)) = (commit, self.channel.clone()) else {
            return;
        };
        let name = file_tree::split_name(&path).1.to_string();
        let repo = self.entry.path.clone();
        cx.spawn_in(window, async move |_, cx| {
            let Some(dest) = fr_ui::shell::pick_save_path(name, cx).await else {
                return;
            };
            let ask = BlobAsk {
                repo,
                path,
                rev: Some(commit),
                max_bytes: Some(SAVE_MAX),
                ..Default::default()
            };
            let result = match channel.repo_blob(&ask).await {
                Ok((blob, _)) if blob.truncated => {
                    let size = fr_ui::text::human_size(blob.size);
                    Err(anyhow::anyhow!(tf!("文件过大（{size}）", size)))
                }
                // 先写到旁边再换：写到一半失败，盖掉的那个文件还在
                Ok((_, bytes)) => cx
                    .background_spawn(async move { fr_core::files::save_as(&dest, &bytes) })
                    .await
                    .map_err(anyhow::Error::from),
                Err(err) => Err(err),
            };
            let Err(err) = result else {
                return;
            };
            cx.update(|window, cx| {
                let note = Notification::error(tf!("保存失败：{err}", err = format!("{err:#}")))
                    .autohide(false);
                window.push_notification(note, cx);
            })
            .ok();
        })
        .detach();
    }

    /// 点开的文件：上面一行文件名、另存，下面是内容。没打开文件时没有。`back`：清单没在旁边，
    /// 要能返回。
    pub(super) fn render_tree_preview(
        &mut self,
        back: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let preview = self.history.preview.as_ref()?;
        let look = Look::of(cx);
        let path = preview.path.clone();
        let body = match (&preview.editor, &preview.note, preview.loading) {
            (_, _, true) => note(tr("正在读取…"), look.muted),
            (_, Some(text), _) => note(text.clone(), look.muted),
            (Some(editor), None, false) => Editor::new(editor)
                .readonly(true)
                .appearance(false)
                .h_full()
                .into_any_element(),
            (None, None, false) => div().into_any_element(),
        };
        let back = back.then(|| {
            tool(
                "tree-preview-close",
                IconName::ArrowLeft,
                false,
                tr("返回全部文件"),
                cx,
                cx.listener(|this, _, _, cx| {
                    this.history.preview = None;
                    cx.notify();
                }),
            )
        });
        let name = file_tree::file_name("tree-preview-title", &path, path.clone(), false, cx)
            .text_size(ui::text_px(13.5));
        let save = tool(
            "tree-preview-save",
            IconName::Download,
            false,
            tr("另存为…"),
            cx,
            cx.listener(move |this, _, window, cx| this.save_tree_file(path.clone(), window, cx)),
        );
        Some(
            v_flex()
                .size_full()
                .child(
                    h_flex()
                        .h(px(36.))
                        .flex_none()
                        .pl(px(16.))
                        .pr(px(10.))
                        .gap(px(6.))
                        .children(back)
                        .child(name)
                        .child(save),
                )
                .child(div().flex_1().min_h_0().child(body))
                .into_any_element(),
        )
    }
}
