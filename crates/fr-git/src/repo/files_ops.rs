//! 文件页里改磁盘的那些操作：新建文件和文件夹、改名、删除、上传、下载，
//! 和「用默认程序打开」（服务器上的文件先下载一份到本机，在本机改过可以再传回去）。
//!
//! 做完都刷新一遍：树重新列，Git 页的「本地修改」跟着变。

use std::path::{Path, PathBuf};
use std::time::Duration;

use fr_channel::{FsStat, FsWrite, UploadItem};
use fr_core::i18n::tr;
use fr_core::tf;
use fr_ui::text::human_size;
use futures::StreamExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::{Notification, NotificationType};
use gpui_kit::component::{Sizable as _, WindowExt as _};
use gpui_kit::*;

use super::dialogs::Ask;
use super::files::{
    Body, LocalCopy, OpenFile, Transfer, TreeRow, join, local_file_name, modified, remove_copy,
    same_version, split,
};
use super::{Page, RepoView};
pub(crate) use fr_ui::copies::new_copy_dir;

/// 一次最多上传这么多个文件（拖进来一个很大的目录时先拦住）
const UPLOAD_MAX: usize = 5000;
/// 比这大的文件，下载到本机打开之前先问一下
const OPEN_ASK: u64 = 200 << 20;

pub(super) use fr_core::textfile::name_error;

/// 计划里哪些文件主机上已经有了（相对 `dir` 的路径，按计划的顺序）。从 `dir` 往下逐层列目录，
/// 只进计划里有、主机上也有的目录；同名比较不分大小写（Windows 主机上本来就不分，宁可多报）。
/// 计划里的空目录不算：已经有了就合进去。
async fn existing_files(
    channel: &fr_channel::Channel,
    repo: &str,
    dir: &str,
    plan: &[(PathBuf, String)],
) -> Vec<String> {
    use std::collections::{HashMap, HashSet};
    // 计划里用到的目录（相对 `dir`），按深度排：先列上一层才知道下一层在不在
    let mut dirs: Vec<String> = plan
        .iter()
        .filter_map(|(_, relative)| {
            relative
                .rsplit_once('/')
                .map(|(parent, _)| parent.to_string())
        })
        .flat_map(|parent| {
            let parts: Vec<&str> = parent.split('/').collect();
            (1..=parts.len())
                .map(|n| parts[..n].join("/"))
                .collect::<Vec<_>>()
        })
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    dirs.sort_by_key(|d| (d.matches('/').count(), d.clone()));
    // 每个在主机上存在的目录里有什么：名字（小写）→ 是不是目录
    let mut listed: HashMap<String, HashMap<String, bool>> = HashMap::new();
    let list = |relative: &str| {
        let path = match (dir.is_empty(), relative.is_empty()) {
            (true, _) => relative.to_string(),
            (false, true) => dir.to_string(),
            (false, false) => format!("{dir}/{relative}"),
        };
        channel.fs_list(repo, &path)
    };
    let names = |entries: Vec<fr_channel::FsEntry>| {
        entries
            .into_iter()
            .map(|entry| (entry.name.to_lowercase(), entry.dir))
            .collect::<HashMap<_, _>>()
    };
    match list("").await {
        Ok(entries) => listed.insert(String::new(), names(entries)),
        Err(_) => return Vec::new(),
    };
    for relative in dirs {
        let (parent, name) = match relative.rsplit_once('/') {
            Some((parent, name)) => (parent.to_string(), name),
            None => (String::new(), relative.as_str()),
        };
        let exists = listed
            .get(&parent)
            .is_some_and(|names| names.get(&name.to_lowercase()) == Some(&true));
        if exists && let Ok(entries) = list(&relative).await {
            listed.insert(relative.clone(), names(entries));
        }
    }
    plan.iter()
        .filter(|(local, relative)| {
            let (parent, name) = match relative.rsplit_once('/') {
                Some((parent, name)) => (parent, name),
                None => ("", relative.as_str()),
            };
            !local.is_dir()
                && listed
                    .get(parent)
                    .is_some_and(|names| names.contains_key(&name.to_lowercase()))
        })
        .map(|(_, relative)| relative.clone())
        .collect()
}

/// 把选中、拖进来的文件和目录排成要传的一项项：本机路径，和放到目标目录下的相对路径。文件一个个
/// 列出来；空目录也列（本机路径是那个目录），传的时候建出来。同远程页的传输：里面指向目录的符号
/// 链接（Windows 的目录联接也算）不跟（可能绕回来，或者把别处的目录传上去），指向文件的传文件；
/// 直接选、拖的那几个是链接的照样跟。`.git` 目录（拖进来的是一个仓库时里面有）不传：文件页不往
/// Git 的数据目录里写。
fn plan_upload(paths: &[PathBuf]) -> Result<Vec<(PathBuf, String)>, String> {
    fn walk(
        local: &Path,
        relative: String,
        top: bool,
        plan: &mut Vec<(PathBuf, String)>,
    ) -> Result<(), String> {
        if plan.len() > UPLOAD_MAX {
            return Err(tf!("文件超过 {max} 个，请分批上传。", max = UPLOAD_MAX));
        }
        let link = !top
            && std::fs::symlink_metadata(local).is_ok_and(|meta| meta.file_type().is_symlink());
        if !local.is_dir() {
            plan.push((local.to_path_buf(), relative));
            return Ok(());
        }
        if link {
            return Ok(());
        }
        let entries = std::fs::read_dir(local)
            .map_err(|err| tf!("无法读取 {path}：{err}", path = local.display(), err))?;
        let mut children: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        children.sort();
        let before = plan.len();
        for child in children {
            let name = child.file_name().unwrap_or_default().to_string_lossy();
            if fr_core::files::is_git_name(&name) {
                continue;
            }
            walk(&child, format!("{relative}/{name}"), false, plan)?;
        }
        if plan.len() == before {
            plan.push((local.to_path_buf(), relative));
        }
        Ok(())
    }
    let mut plan = Vec::new();
    for path in paths {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if name.is_empty() || fr_core::files::is_git_name(&name) {
            continue;
        }
        walk(path, name.into_owned(), true, &mut plan)?;
    }
    if plan.is_empty() && !paths.is_empty() {
        return Err(tr("无可传输文件（不含 .git 目录）。").into());
    }
    Ok(plan)
}

/// 菜单项点了以后在仓库视图上做的事。
pub(super) type ViewAction = Box<dyn Fn(&mut RepoView, &mut Window, &mut Context<RepoView>)>;

/// 文件页菜单里的一项：点了在仓库视图上执行 `run`（视图已经关了就不做）。
pub(super) fn view_item(
    view: &WeakEntity<RepoView>,
    label: &'static str,
    run: ViewAction,
) -> PopupMenuItem {
    let view = view.clone();
    PopupMenuItem::new(label).on_click(move |_, window, cx| {
        view.update(cx, |this, cx| run(this, window, cx)).ok();
    })
}

/// 文件交给别处看的几项：网页、SVG「在浏览器中打开」，Markdown、有插件能预览的文字「打开预览」，不止一个插件
/// 能打开的「打开方式」，都有「用默认程序打开」（压缩包里的没有）。
pub(super) fn open_items(
    menu: PopupMenu,
    view: &WeakEntity<RepoView>,
    path: &str,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(this) = view.upgrade() else {
        return menu;
    };
    let (by, inside) = {
        let this = this.read(cx);
        (this.opener_of(path), this.files.archive_of(path).is_some())
    };
    let item = |label, run| view_item(view, label, run);
    let mut menu = menu;
    if fr_ui::open_with::is_web(path) {
        let path = path.to_string();
        menu = menu.item(item(
            tr("在浏览器中打开"),
            Box::new(move |this, window, cx| this.open_in_browser(path.clone(), window, cx)),
        ));
    }
    let text = super::files::classify(path) == super::files::Class::Text;
    if fr_ui::open_with::is_markdown(path) || (by.kind == "preview" && text) {
        let path = path.to_string();
        menu = menu.item(item(
            tr("打开预览"),
            Box::new(move |this, window, cx| this.preview_file(path.clone(), window, cx)),
        ));
    }
    if by.choices.len() > 1 {
        let view = view.clone();
        menu = menu.submenu(tr("打开方式"), window, cx, move |menu, _, _| {
            by.choices.iter().fold(menu, |menu, one| {
                let (view, extension, key) = (view.clone(), by.extension.clone(), one.key.clone());
                menu.item(
                    PopupMenuItem::new(one.label.clone())
                        .checked(one.key == by.key)
                        .on_click(move |_, window, cx| {
                            let (extension, key) = (extension.clone(), key.clone());
                            view.update(cx, |this, cx| {
                                this.pick_opener(extension, key, window, cx)
                            })
                            .ok();
                        }),
                )
            })
        });
    }
    if inside {
        return menu;
    }
    let path = path.to_string();
    menu.item(item(
        tr("用默认程序打开"),
        Box::new(move |this, window, cx| this.open_with_default(path.clone(), window, cx)),
    ))
}

/// 压缩包里的一行（`dir`：是目录）、正看着的一个文件（顶栏「⋯」，`open` 为假）的菜单：只读，也没有历史。
pub(super) fn inside_menu(
    menu: PopupMenu,
    view: &WeakEntity<RepoView>,
    path: &str,
    (dir, open): (bool, bool),
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let item = |label, run| view_item(view, label, run);
    let mut menu = menu;
    if !dir {
        if open {
            let path = path.to_string();
            menu = menu.item(item(
                tr("打开"),
                Box::new(move |this, window, cx| this.open_file(path.clone(), false, window, cx)),
            ));
        }
        menu = open_items(menu, view, path, window, cx).separator();
    }
    let (full, relative, download) = (path.to_string(), path.to_string(), path.to_string());
    let menu = menu
        .item(item(
            tr("复制路径"),
            Box::new(move |this, _, cx| this.copy_path(&full, false, cx)),
        ))
        .item(item(
            tr("复制相对路径"),
            Box::new(move |this, _, cx| this.copy_path(&relative, true, cx)),
        ));
    if dir {
        return menu;
    }
    menu.item(item(
        tr("下载…"),
        Box::new(move |this, window, cx| this.download_file(download.clone(), window, cx)),
    ))
}

/// 菜单最下面加上插件对这个文件的命令。
pub(super) fn file_commands(
    menu: PopupMenu,
    view: &Entity<RepoView>,
    path: &str,
    cx: &App,
) -> PopupMenu {
    let state = view.read(cx);
    let target = fr_core::plugins::Target {
        kind: "file".to_string(),
        path: state.full_path(path),
        ..Default::default()
    };
    let machine = fr_ui::machines::machine_of(&state.entry).to_string();
    fr_ui::plugin_commands::items(menu, &state.app, &machine, target, cx)
}

/// 树里一行（或者空白处，`row` 为 None）的右键菜单。
pub(super) fn tree_menu(
    view: WeakEntity<RepoView>,
    row: Option<TreeRow>,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    move |menu, window, cx| {
        let Some(this) = view.upgrade() else {
            return menu;
        };
        if row.as_ref().is_some_and(|row| row.note.is_some()) {
            return menu;
        }
        if let Some(row) = row.as_ref().filter(|row| row.inside) {
            return inside_menu(menu, &view, &row.path, (row.dir, true), window, cx);
        }
        let remote = this.read(cx).entry.server.is_some();
        // 不是仓库的目录没有历史
        let plain = this.read(cx).is_plain();
        // 新建、上传的目标：目录就是它自己，文件是它所在的目录，空白处是仓库根
        let dir = match &row {
            Some(row) if row.dir => row.path.clone(),
            Some(row) => split(&row.path).0.to_string(),
            None => String::new(),
        };
        let item = |label, run| view_item(&view, label, run);
        let mut menu = menu;
        if let Some(row) = row.as_ref().filter(|row| !row.dir) {
            let (open, changes, history, blame) = (
                row.path.clone(),
                row.path.clone(),
                row.path.clone(),
                row.path.clone(),
            );
            let changed = this.read(cx).files.mark(&row.path).is_some();
            let zip = row.zip;
            menu = menu.item(item(
                tr("打开"),
                Box::new(move |this, window, cx| match zip {
                    true => this.go_to_dir(open.clone(), window, cx),
                    false => this.open_file(open.clone(), false, window, cx),
                }),
            ));
            menu = open_items(menu, &view, &row.path, window, cx);
            menu = menu.separator();
            if changed {
                menu = menu.item(item(
                    tr("查看改动"),
                    Box::new(move |this, window, cx| {
                        this.show_file_changes(changes.clone(), window, cx)
                    }),
                ));
            }
            if !plain {
                menu = menu
                    .item(item(
                        tr("文件历史"),
                        Box::new(move |this, window, cx| {
                            this.show_page(Page::Git, window, cx);
                            this.show_file_history(history.clone(), window, cx);
                        }),
                    ))
                    .item(item(
                        tr("逐行追溯"),
                        Box::new(move |this, window, cx| {
                            this.show_page(Page::Git, window, cx);
                            this.show_blame(blame.clone(), cx);
                        }),
                    ))
                    .separator();
            }
        }
        // 目录：看改过它里面文件的提交；固定到左栏
        if let Some(row) = row.as_ref().filter(|row| row.dir && !row.path.is_empty()) {
            let history = format!("{}/", row.path.trim_end_matches('/'));
            let pin = row.path.clone();
            let pinned = this.read(cx).pinned_dirs(cx).contains(&row.path);
            if !plain {
                menu = menu.item(item(
                    tr("目录历史"),
                    Box::new(move |this, window, cx| {
                        this.show_page(Page::Git, window, cx);
                        this.show_file_history(history.clone(), window, cx);
                    }),
                ));
            }
            menu = menu
                .item(item(
                    match pinned {
                        true => tr("取消固定"),
                        false => tr("固定"),
                    },
                    Box::new(move |this, _, cx| this.toggle_pinned_dir(pin.clone(), cx)),
                ))
                .separator();
        }
        let (new_file, new_folder, upload) = (dir.clone(), dir.clone(), dir.clone());
        // 在此新建终端：目录就开在它里面，文件开在它所在的目录，空白处开在仓库根
        let place = this.read(cx).launch_place(&dir, cx);
        let launch = super::terminals::launch_menu(view.clone(), place, dir.clone());
        menu = menu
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
            .submenu(tr("在此新建终端"), window, cx, launch)
            .item(item(
                if remote {
                    tr("上传文件…")
                } else {
                    tr("复制到此处…")
                },
                Box::new(move |this, window, cx| this.pick_upload(upload.clone(), window, cx)),
            ));
        let Some(row) = row.clone() else {
            return menu;
        };
        let (full, relative, reveal, download, rename, delete) = (
            row.path.clone(),
            row.path.clone(),
            row.path.clone(),
            row.path.clone(),
            row.path.clone(),
            row.path.clone(),
        );
        menu = menu
            .separator()
            .item(item(
                tr("复制路径"),
                Box::new(move |this, _, cx| this.copy_path(&full, false, cx)),
            ))
            .item(item(
                tr("复制相对路径"),
                Box::new(move |this, _, cx| this.copy_path(&relative, true, cx)),
            ));
        if !remote {
            menu = menu.item(item(
                fr_ui::shell::reveal_label(),
                Box::new(move |this, window, cx| {
                    let path = this.full_path(&reveal);
                    fr_ui::shell::report(fr_ui::shell::reveal_in_explorer(&path), window, cx);
                }),
            ));
        } else {
            // 服务器上的：映射到本机了就有本机路径，没有就可以在这里映射
            let state = this.read(cx);
            let (app, root, full) = (
                state.app.clone(),
                state.entry.path.clone(),
                state.full_path(&row.path),
            );
            if let Some(server) = state.entry.server.clone() {
                menu = fr_ui::mapping::menu_items(menu, &app, &server, &full, row.dir, &root, cx);
            }
            if !row.dir {
                menu = menu.item(item(
                    tr("下载…"),
                    Box::new(move |this, window, cx| {
                        this.download_file(download.clone(), window, cx)
                    }),
                ));
            }
        }
        let menu = menu
            .separator()
            .item(item(
                tr("重命名…"),
                Box::new(move |this, window, cx| this.rename_dialog(rename.clone(), window, cx)),
            ))
            .item(item(
                tr("删除…"),
                Box::new(move |this, window, cx| this.delete_dialog(delete.clone(), window, cx)),
            ));
        match row.dir {
            true => menu,
            false => file_commands(menu, &this, &row.path, cx),
        }
    }
}

impl RepoView {
    /// 报错：右下角弹一条。
    fn files_error(&self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        window.push_notification(fr_ui::failure::from_text(&text), cx);
    }

    pub(super) fn copy_path(&self, path: &str, relative: bool, cx: &mut Context<Self>) {
        let text = match relative {
            true => path.to_string(),
            false => self.full_path(path),
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    /// 跳到 Git 页「本地修改」里这个文件的改动。
    pub(super) fn show_file_changes(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_changes_view(window, cx);
        self.select_change(&path, cx);
    }

    /// 主机上谁打开 `path`。
    pub(super) fn opener_of(&self, path: &str) -> fr_core::offers::OpenedBy {
        let host = self.channel.as_ref().map(|channel| channel.machine());
        fr_core::offers::opened_by(&host.unwrap_or_default(), path)
    }

    /// 换一个插件打开这种文件，记在主机上。
    fn pick_opener(
        &mut self,
        extension: String,
        offer: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((channel, _)) = self.files_channel() else {
            return;
        };
        let set = channel.set_opener(fr_core::plugins::Opener { extension, offer });
        cx.spawn_in(window, async move |this, cx| {
            if let Err(err) = set.await {
                let err = fr_core::protocol::ApiError::from_anyhow(&err).message;
                this.update_in(cx, |this, window, cx| {
                    this.files_error(tf!("保存失败：{err}", err), window, cx)
                })
                .ok();
            }
        })
        .detach();
    }

    /// 新建、上传到哪：选中的是目录就是它，是文件就是它所在的目录，没选是仓库根。压缩包里的只读，落在
    /// 压缩包旁边。
    pub(super) fn target_dir(&self) -> String {
        match &self.files.selected {
            Some(path) if self.files.archive_of(path).is_some() => {
                self.files.dir_beside(path).to_string()
            }
            Some(path) if self.files.is_dir(path) => path.clone(),
            Some(path) => split(path).0.to_string(),
            None => String::new(),
        }
    }

    fn where_hint(dir: &str) -> SharedString {
        match dir.is_empty() {
            true => tr("位置：仓库根目录。名称中可用 / 创建上级目录。").into(),
            false => tf!("位置：{dir}。名称中可用 / 创建上级目录。", dir).into(),
        }
    }

    pub(super) fn new_file_dialog(
        &mut self,
        dir: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (hint, within) = (Self::where_hint(&dir), dir.clone());
        let ask = Ask {
            title: tr("新建文件").into(),
            placeholder: tr("文件名，例如 notes.md").into(),
            hint: hint.into(),
            ok: tr("新建"),
            validate: Some(Box::new(move |this, answer| {
                name_error(&answer.text, true).or_else(|| this.exists_error(&within, &answer.text))
            })),
            ..Default::default()
        };
        self.ask(ask, window, cx, move |this, answer, window, cx| {
            let path = join(&dir, answer.text.trim());
            let Some((channel, repo)) = this.files_channel() else {
                return;
            };
            let params = FsWrite {
                repo,
                path: path.clone(),
                create: true,
                expect: None,
            };
            let request = channel.fs_write(params, Vec::new());
            cx.spawn_in(window, async move |this, cx| {
                let result = request.await;
                this.update_in(cx, |this, window, cx| match result {
                    Ok(_) => {
                        this.refresh(cx);
                        this.refresh_files(cx);
                        this.open_file(path.clone(), false, window, cx);
                        this.reveal_in_tree(&path, cx);
                    }
                    Err(err) => {
                        let text = tf!("新建失败：{err}", err = format!("{:#}", err));
                        this.files_error(text, window, cx);
                    }
                })
                .ok();
            })
            .detach();
        });
    }

    pub(super) fn new_folder_dialog(
        &mut self,
        dir: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (hint, within) = (Self::where_hint(&dir), dir.clone());
        let ask = Ask {
            title: tr("新建文件夹").into(),
            placeholder: tr("文件夹名").into(),
            hint: hint.into(),
            ok: tr("新建"),
            validate: Some(Box::new(move |this, answer| {
                name_error(&answer.text, true).or_else(|| this.exists_error(&within, &answer.text))
            })),
            ..Default::default()
        };
        self.ask(ask, window, cx, move |this, answer, window, cx| {
            let path = join(&dir, answer.text.trim());
            let Some((channel, repo)) = this.files_channel() else {
                return;
            };
            let request = channel.fs_mkdir(&repo, &path);
            cx.spawn_in(window, async move |this, cx| {
                let result = request.await;
                this.update_in(cx, |this, window, cx| match result {
                    Ok(()) => {
                        this.refresh_files(cx);
                        this.reveal_in_tree(&path, cx);
                    }
                    Err(err) => {
                        let text = tf!("新建失败：{err}", err = format!("{:#}", err));
                        this.files_error(text, window, cx);
                    }
                })
                .ok();
            })
            .detach();
        });
    }

    /// 这个目录里已经有同名的（只看列出来的那一层）。
    fn exists_error(&self, dir: &str, name: &str) -> Option<String> {
        let first = name.trim().split('/').next().unwrap_or_default();
        let nested = name.trim().contains('/');
        let taken = self
            .files
            .names_in(dir)
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(first));
        (taken && !nested).then(|| tf!("{name} 已存在", name = first))
    }

    pub(super) fn rename_dialog(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (parent, name) = split(&path);
        let (parent, name) = (parent.to_string(), name.to_string());
        let (within, old) = (parent.clone(), name.clone());
        let ask = Ask {
            title: tf!("重命名 {name}", name = name.clone()).into(),
            placeholder: tr("新名称").into(),
            value: name,
            ok: tr("重命名"),
            validate: Some(Box::new(move |this, answer| {
                // 只改大小写不算重名
                let same = answer.text.eq_ignore_ascii_case(&old);
                name_error(&answer.text, false).or_else(|| {
                    (!same)
                        .then(|| this.exists_error(&within, &answer.text))
                        .flatten()
                })
            })),
            ..Default::default()
        };
        self.ask(ask, window, cx, move |this, answer, window, cx| {
            let to = join(&parent, answer.text.trim());
            if to == path {
                return;
            }
            let Some((channel, repo)) = this.files_channel() else {
                return;
            };
            let request = channel.fs_rename(&repo, &path, &to);
            let from = path.clone();
            cx.spawn_in(window, async move |this, cx| {
                let result = request.await;
                this.update_in(cx, |this, window, cx| match result {
                    Ok(()) => this.files_moved(&from, Some(&to), window, cx),
                    Err(err) => {
                        let text = tf!("重命名失败：{err}", err = format!("{:#}", err));
                        this.files_error(text, window, cx);
                    }
                })
                .ok();
            })
            .detach();
        });
    }

    pub(super) fn delete_dialog(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = split(&path).1.to_string();
        let dir = self.files.is_dir(&path);
        let description = match (self.entry.server.is_some(), dir) {
            (true, true) => tr("将从主机永久删除目录及全部内容，无法撤销。"),
            (true, false) => tr("将从主机上永久删除此文件，无法撤销。"),
            (false, true) => tr("目录及其全部内容将移至回收站。"),
            (false, false) => tr("此文件将移到回收站。"),
        };
        self.confirm(
            tf!("删除 {name}？", name),
            description,
            tr("删除"),
            window,
            cx,
            move |this, window, cx| {
                let Some((channel, repo)) = this.files_channel() else {
                    return;
                };
                let request = channel.fs_remove(&repo, &path);
                let path = path.clone();
                cx.spawn_in(window, async move |this, cx| {
                    let result = request.await;
                    this.update_in(cx, |this, window, cx| match result {
                        Ok(()) => this.files_moved(&path, None, window, cx),
                        Err(err) => {
                            let text = tf!("删除失败：{err}", err = format!("{:#}", err));
                            this.files_error(text, window, cx);
                        }
                    })
                    .ok();
                })
                .detach();
            },
        );
    }

    // ---------- 上传、下载 ----------

    /// 让用户选本机的文件，传到 `dir` 里。
    pub(super) fn pick_upload(&mut self, dir: String, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                this.upload_paths(dir, paths, window, cx)
            })
            .ok();
        })
        .detach();
    }

    /// 把本机的文件、目录传到 `dir` 里（选的，或者拖进来的）。先在主机上逐个核对会不会覆盖已有的
    /// 文件（目录展开到里面的每个文件）：有的话列出来，可以只传新文件，或者确认覆盖。原来只比顶层的
    /// 名字，同名目录里会被覆盖的是哪些文件不说。
    pub(super) fn upload_paths(
        &mut self,
        dir: String,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        let Some((channel, repo)) = self.files_channel() else {
            return;
        };
        let target = dir.clone();
        let local = paths.clone();
        cx.spawn_in(window, async move |this, cx| {
            let planned = cx
                .background_executor()
                .spawn(async move { plan_upload(&local) })
                .await;
            // 列不出计划（文件太多、读不了）交给 start_upload 照常报错
            let clash = match &planned {
                Ok(plan) => existing_files(&channel, &repo, &target, plan).await,
                Err(_) => Vec::new(),
            };
            this.update_in(cx, |this, window, cx| {
                if clash.is_empty() {
                    return this.start_upload(dir, paths, Vec::new(), false, window, cx);
                }
                this.confirm_overwrite(dir, paths, clash, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// 上传会覆盖主机上已有的文件：列出是哪些，「仅上传新文件」（回车）、「覆盖」或取消。
    fn confirm_overwrite(
        &mut self,
        dir: String,
        paths: Vec<PathBuf>,
        clash: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let place = if dir.is_empty() {
            tr("仓库根目录").to_string()
        } else {
            dir.clone()
        };
        const SHOWN: usize = 8;
        let mut list = clash
            .iter()
            .take(SHOWN)
            .map(|path| format!("  {path}"))
            .collect::<Vec<_>>()
            .join("\n");
        if clash.len() > SHOWN {
            list.push('\n');
            list.push_str("  ");
            list.push_str(&tf!("等 {count} 个文件", count = clash.len()));
        }
        let description = tf!(
            "覆盖 {place} 中以下 {count} 个同名文件后无法恢复：\n\n{list}",
            place,
            count = clash.len(),
            list
        );
        let view = cx.entity().downgrade();
        let job = std::rc::Rc::new((dir, paths, clash));
        fr_ui::ui::confirm_clash(
            description,
            tr("仅上传新文件"),
            window,
            cx,
            move |overwrite, window, cx| {
                let (dir, paths, clash) = (job.0.clone(), job.1.clone(), job.2.clone());
                view.update(cx, |this, cx| {
                    this.start_upload(dir, paths, clash, overwrite, window, cx)
                })
                .ok();
            },
        );
    }

    /// 照计划上传。`clash` 是核对时主机上已有的文件（相对路径）：`overwrite` 为真时覆盖它们，
    /// 否则跳过。其余的文件不覆盖：核对以后才在主机上出现的同名文件，上传时报错，不悄悄盖掉。
    fn start_upload(
        &mut self,
        dir: String,
        paths: Vec<PathBuf>,
        clash: Vec<String>,
        overwrite: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((channel, repo)) = self.files_channel() else {
            return;
        };
        let remote = self.entry.server.is_some();
        let id = self.files.next_id();
        let task = cx.spawn_in(window, async move |this, cx| {
            let planned = cx
                .background_executor()
                .spawn(async move { plan_upload(&paths) })
                .await;
            let failed = |text: String, cx: &mut AsyncWindowContext| {
                this.update_in(cx, |this, window, cx| {
                    this.files.transfers.retain(|transfer| transfer.id != id);
                    this.files_error(text, window, cx);
                    this.refresh_files(cx);
                })
                .ok();
            };
            let plan = match planned {
                Ok(plan) => plan
                    .into_iter()
                    .filter(|(_, relative)| overwrite || !clash.contains(relative))
                    .collect::<Vec<_>>(),
                Err(text) => return failed(text, cx),
            };
            let count = plan.len();
            for (index, (local, relative)) in plan.into_iter().enumerate() {
                let name = split(&relative).1.to_string();
                let label: SharedString = match (remote, count) {
                    (true, 1) => tf!("正在上传 {name}", name),
                    (true, _) => tf!("正在上传 {name}（{n}/{count}）", name, n = index + 1, count),
                    (false, 1) => tf!("正在复制 {name}", name),
                    (false, _) => tf!("正在复制 {name}（{n}/{count}）", name, n = index + 1, count),
                }
                .into();
                let dest = join(&dir, &relative);
                // 空目录：建出来；主机上已经有这个目录就合进去
                if local.is_dir() {
                    if let Err(err) = channel.fs_mkdir(&repo, &dest).await
                        && !(channel.fs_stat(&repo, &dest).await).is_ok_and(|s| s.exists && s.dir)
                    {
                        let err = format!("{err:#}");
                        let text = match remote {
                            true => tf!("上传 {name} 失败：{err}", name, err),
                            false => tf!("复制 {name} 失败：{err}", name, err),
                        };
                        return failed(text, cx);
                    }
                    continue;
                }
                let replace = clash.contains(&relative);
                let mut stream = channel.fs_upload(&repo, &dest, local, replace);
                let mut done = false;
                while let Some(item) = stream.next().await {
                    let (sent, total) = match item {
                        Ok(UploadItem::Progress { sent, total }) => (sent, total),
                        Ok(UploadItem::Done(_)) => {
                            done = true;
                            break;
                        }
                        Err(err) => {
                            let text = match remote {
                                true => {
                                    tf!("上传 {name} 失败：{err}", name, err = format!("{:#}", err))
                                }
                                false => {
                                    tf!("复制 {name} 失败：{err}", name, err = format!("{:#}", err))
                                }
                            };
                            return failed(text, cx);
                        }
                    };
                    let label = label.clone();
                    let alive = this.update(cx, |this, cx| {
                        if let Some(transfer) = this.files.transfers.iter_mut().find(|t| t.id == id)
                        {
                            (transfer.label, transfer.sent, transfer.total) = (label, sent, total);
                            cx.notify();
                        }
                    });
                    if alive.is_err() {
                        return;
                    }
                }
                if !done {
                    return failed(tr("传输中断").into(), cx);
                }
            }
            this.update_in(cx, |this, _, cx| {
                this.files.transfers.retain(|transfer| transfer.id != id);
                this.refresh(cx);
                this.refresh_files(cx);
                // 传到的目录展开给用户看
                if !dir.is_empty() {
                    this.reveal_in_tree(&dir, cx);
                    this.expand_dir(dir.clone(), cx);
                }
            })
            .ok();
        });
        self.files.transfers.push(Transfer {
            id,
            label: if remote {
                tr("正在准备上传…").into()
            } else {
                tr("正在准备复制…").into()
            },
            sent: 0,
            total: 0,
            _task: task,
        });
        cx.notify();
    }

    /// 取消一批上传或者一次下载。
    pub(super) fn cancel_transfer(&mut self, id: u64, cx: &mut Context<Self>) {
        self.files.transfers.retain(|transfer| transfer.id != id);
        // 传了一半的那几个文件已经在了
        self.refresh_files(cx);
        cx.notify();
    }

    /// 把服务器上的文件存到本机：先问存到哪。
    pub(super) fn download_file(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = split(&path).1.to_string();
        cx.spawn_in(window, async move |this, cx| {
            let Some(dest) = fr_ui::shell::pick_save_path(name, cx).await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                this.start_download(path, dest, window, cx)
            })
            .ok();
        })
        .detach();
    }

    fn start_download(
        &mut self,
        path: String,
        dest: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((channel, repo)) = self.files_channel() else {
            return;
        };
        let name = split(&path).1.to_string();
        let id = self.files.next_id();
        let mut stream = channel.fs_download(&repo, &path, dest.clone());
        let label: SharedString = tf!("正在下载 {name}", name = name.clone()).into();
        let task = cx.spawn_in(window, async move |this, cx| {
            let mut outcome = Err(tr("传输中断").to_string());
            while let Some(item) = stream.next().await {
                match item {
                    Ok(UploadItem::Progress { sent, total }) => {
                        let alive = this.update(cx, |this, cx| {
                            if let Some(transfer) =
                                this.files.transfers.iter_mut().find(|t| t.id == id)
                            {
                                (transfer.sent, transfer.total) = (sent, total);
                                cx.notify();
                            }
                        });
                        if alive.is_err() {
                            return;
                        }
                    }
                    Ok(UploadItem::Done(_)) => {
                        outcome = Ok(());
                        break;
                    }
                    Err(err) => {
                        outcome = Err(format!("{err:#}"));
                        break;
                    }
                }
            }
            this.update_in(cx, |this, window, cx| {
                this.files.transfers.retain(|transfer| transfer.id != id);
                cx.notify();
                match outcome {
                    Ok(()) => {
                        // 文件到了本机，界面上看不到：说一声，带「在资源管理器中显示」
                        let shown = dest.to_string_lossy().into_owned();
                        let text = tf!("已下载 {name}", name);
                        let notification = fr_ui::ui::action_note(
                            NotificationType::Success,
                            text,
                            move |_, _, _| {
                                let shown = shown.clone();
                                Button::new("download-reveal")
                                    .secondary()
                                    .small()
                                    .label(fr_ui::shell::reveal_label())
                                    .on_click(move |_, window, cx| {
                                        let result = fr_ui::shell::reveal_in_explorer(&shown);
                                        fr_ui::shell::report(result, window, cx);
                                    })
                            },
                        );
                        window.push_notification(notification, cx);
                    }
                    Err(err) => {
                        let text = tf!("下载 {name} 失败：{err}", name, err);
                        this.files_error(text, window, cx);
                    }
                }
            })
            .ok();
        });
        self.files.transfers.push(Transfer {
            id,
            label,
            sent: 0,
            total: 0,
            _task: task,
        });
        cx.notify();
    }

    // ---------- 交给浏览器、默认程序 ----------

    /// 在浏览器中打开仓库里的 `path`（网页、SVG），经本机网页服务（见 [`fr_ui::web_serve`]）。编辑器
    /// 里有没保存的修改时提示一下：浏览器里是磁盘上的那一版。
    pub(super) fn open_in_browser(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .files
            .tabs
            .iter()
            .any(|tab| tab.path == path && tab.dirty())
        {
            let text = tr("浏览器显示已保存版本。");
            window.push_notification(Notification::info(text), cx);
        }
        fr_ui::open_with::open_in_browser(&self.entry, self.channel.clone(), &path, window, cx);
    }

    /// 用默认程序打开仓库里的 `path`。本机的直接打开；远程主机上的：文件页里显示成卡片的照卡片的
    /// 按钮（[`Self::open_externally`]），映射着的开映射盘上的，其余的下载一份到本机再开。
    pub(super) fn open_with_default(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let full = self.full_path(&path);
        let Some(server) = self.entry.server.clone() else {
            return fr_ui::shell::open_file(&full, window, cx);
        };
        let card = self
            .files
            .tabs
            .iter()
            .find(|tab| tab.path == path && matches!(tab.body, Body::Opaque(_)))
            .map(|tab| tab.id);
        if let Some(id) = card {
            return self.open_externally(id, window, cx);
        }
        if let Some(local) = self.app.read(cx).local_path(&server, &full) {
            return fr_ui::shell::open_file(&local, window, cx);
        }
        if let Some((channel, repo)) = self.files_channel() {
            fr_ui::open_with::open_copy(channel, &repo, &path, window, cx);
        }
    }

    // ---------- 用默认程序打开 ----------

    /// 用系统给这种文件设的默认程序打开。本机仓库直接打开；服务器上的：本机副本改过、还没传回去的
    /// 开那一份；映射着的开映射盘上的，存了就是主机上的（同树上右键的「用默认程序打开」，原来卡片
    /// 这里不看映射，存的只是副本）；其余的先下载一份到本机的临时目录再打开（太大的先问一下）。
    pub(super) fn open_externally(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.files.tabs.iter().find(|tab| tab.id == id) else {
            return;
        };
        let Some(server) = self.entry.server.clone() else {
            let path = self.full_path(&tab.path);
            fr_ui::shell::open_file(&path, window, cx);
            return;
        };
        let copy = match &tab.body {
            Body::Opaque(doc) => doc.local.as_ref().filter(|copy| copy.path.is_file()),
            _ => None,
        };
        if let Some(copy) = copy.filter(|copy| copy.edited()) {
            let path = copy.path.to_string_lossy().into_owned();
            fr_ui::shell::open_file(&path, window, cx);
            return;
        }
        if let Some(local) = self
            .app
            .read(cx)
            .local_path(&server, &self.full_path(&tab.path))
        {
            fr_ui::shell::open_file(&local, window, cx);
            return;
        }
        // 已经下载过、主机上的没变：直接打开那一份；主机上的变了，重新下载
        if let Some(copy) = copy.filter(|copy| same_version(&copy.remote, &tab.stat)) {
            let path = copy.path.to_string_lossy().into_owned();
            fr_ui::shell::open_file(&path, window, cx);
            return;
        }
        if tab.stat.size <= OPEN_ASK {
            self.fetch_and_open(id, window, cx);
            return;
        }
        self.confirm_plain(
            tr("下载后打开？"),
            tf!(
                "文件大小：{size}。须下载到本机后打开。",
                size = human_size(tab.stat.size)
            ),
            tr("下载并打开"),
            window,
            cx,
            move |this, window, cx| this.fetch_and_open(id, window, cx),
        );
    }

    fn fetch_and_open(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some((channel, repo)) = self.files_channel() else {
            return;
        };
        let Some(tab) = self.files.tab_mut(id) else {
            return;
        };
        let (path, name, remote) = (tab.path.clone(), tab.name().to_string(), tab.stat);
        let Some(doc) = tab.opaque_mut() else {
            return;
        };
        let dest = new_copy_dir().join(local_file_name(&name));
        let mut stream = channel.fs_download(&repo, &path, dest.clone());
        let label: SharedString = tr("正在下载…").into();
        doc.busy = Some((label.clone(), 0, 0));
        doc.task = Some(cx.spawn_in(window, async move |this, cx| {
            let mut outcome = Err(tr("传输中断").to_string());
            while let Some(item) = stream.next().await {
                match item {
                    Ok(UploadItem::Progress { sent, total }) => {
                        let label = label.clone();
                        let alive = this.update(cx, |this, cx| {
                            if let Some(doc) = this.files.tab_mut(id).and_then(OpenFile::opaque_mut)
                            {
                                doc.busy = Some((label, sent, total));
                                cx.notify();
                            }
                        });
                        if alive.is_err() {
                            return;
                        }
                    }
                    Ok(UploadItem::Done(_)) => {
                        outcome = Ok(());
                        break;
                    }
                    Err(err) => {
                        outcome = Err(format!("{err:#}"));
                        break;
                    }
                }
            }
            this.update_in(cx, |this, window, cx| {
                cx.notify();
                let Some(doc) = this.files.tab_mut(id).and_then(OpenFile::opaque_mut) else {
                    return;
                };
                doc.busy = None;
                if let Err(err) = outcome {
                    let _ = std::fs::remove_dir_all(dest.parent().unwrap_or(&dest));
                    let text = tf!("下载 {name} 失败：{err}", name, err);
                    this.files_error(text, window, cx);
                    return;
                }
                let fresh = LocalCopy {
                    mtime: modified(&dest),
                    path: dest.clone(),
                    changed: false,
                    remote,
                };
                // 换下来的那份（主机上变了以后重新下载的）在本机没改过，删掉
                if let Some(old) = doc.local.replace(fresh)
                    && !old.edited()
                {
                    remove_copy(&old);
                }
                let shown = dest.to_string_lossy().into_owned();
                fr_ui::shell::open_file(&shown, window, cx);
                this.watch_local_copy(id, cx);
            })
            .ok();
        }));
        cx.notify();
    }

    /// 隔一会儿看一眼下载到本机的那份：改过了就在卡片上提示可以传回去。
    fn watch_local_copy(&mut self, id: u64, cx: &mut Context<Self>) {
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let alive = this.update(cx, |this, cx| {
                    let Some(doc) = this.files.tab_mut(id).and_then(OpenFile::opaque_mut) else {
                        return false;
                    };
                    let Some(copy) = &mut doc.local else {
                        return false;
                    };
                    let now = modified(&copy.path);
                    if now.is_some() && now != copy.mtime && !copy.changed {
                        copy.changed = true;
                        cx.notify();
                    }
                    true
                });
                if !matches!(alive, Ok(true)) {
                    return;
                }
            }
        });
        if let Some(doc) = self.files.tab_mut(id).and_then(OpenFile::opaque_mut) {
            doc.poll = Some(poll);
        }
    }

    /// 把在本机改过的那份传回服务器，换掉原来的文件。先看一眼主机上的：下载以后在主机上被改过
    /// （或者删了），先问一声，免得盖掉别人或者服务器上的程序（比如 Claude Code）改的。
    pub(super) fn upload_back(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some((channel, repo)) = self.files_channel() else {
            return;
        };
        let Some(tab) = self.files.tab_mut(id) else {
            return;
        };
        let (path, name) = (tab.path.clone(), tab.name().to_string());
        let Some(doc) = tab.opaque_mut() else {
            return;
        };
        let Some(remote) = doc.local.as_ref().map(|copy| copy.remote) else {
            return;
        };
        if doc.busy.is_some() {
            return;
        }
        let request = channel.fs_stat(&repo, &path);
        doc.busy = Some((tr("正在上传…").into(), 0, 0));
        doc.task = Some(cx.spawn_in(window, async move |this, cx| {
            let now = request.await;
            this.update_in(cx, |this, window, cx| {
                if let Some(doc) = this.files.tab_mut(id).and_then(OpenFile::opaque_mut) {
                    doc.busy = None;
                }
                cx.notify();
                // 传的时候带上这里看到（或用户确认过）的样子：传完时主机上的又变了就不换
                match now {
                    Ok(now) if !same_version(&now, &remote) => this.confirm(
                        tr("覆盖主机上的文件？"),
                        tf!(
                            "主机上的 {name} 在下载后已修改或删除。上传将以本机副本覆盖或重建文件。",
                            name
                        ),
                        tr("上传并覆盖"),
                        window,
                        cx,
                        move |this, window, cx| this.upload_now(id, now, window, cx),
                    ),
                    Ok(now) => this.upload_now(id, now, window, cx),
                    // 查不了（比如断线了）：不传，副本留着，之后再传
                    Err(err) => {
                        let text = tf!("上传 {name} 失败：{err}", name, err = format!("{err:#}"));
                        this.files_error(text, window, cx);
                    }
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// 把本机副本传回去。`seen`：刚才看到（或用户确认过）的主机上的样子：在的话传完时它得还是这样
    /// 才换，删了的话只新建、不盖掉这期间别人建的同名文件。
    fn upload_now(&mut self, id: u64, seen: FsStat, window: &mut Window, cx: &mut Context<Self>) {
        let Some((channel, repo)) = self.files_channel() else {
            return;
        };
        let Some(tab) = self.files.tab_mut(id) else {
            return;
        };
        let (path, name) = (tab.path.clone(), tab.name().to_string());
        let Some(doc) = tab.opaque_mut() else {
            return;
        };
        let Some(copy) = &doc.local else {
            return;
        };
        let (local, sent_mtime) = (copy.path.clone(), modified(&copy.path));
        let mut stream = match seen.exists {
            true => channel.fs_upload_over(&repo, &path, local, seen.into()),
            false => channel.fs_upload(&repo, &path, local, false),
        };
        let stat = channel.clone();
        let label: SharedString = tr("正在上传…").into();
        doc.busy = Some((label.clone(), 0, 0));
        doc.task = Some(cx.spawn_in(window, async move |this, cx| {
            let mut outcome = Err(tr("传输中断").to_string());
            while let Some(item) = stream.next().await {
                match item {
                    Ok(UploadItem::Progress { sent, total }) => {
                        let label = label.clone();
                        let alive = this.update(cx, |this, cx| {
                            if let Some(doc) = this.files.tab_mut(id).and_then(OpenFile::opaque_mut)
                            {
                                doc.busy = Some((label, sent, total));
                                cx.notify();
                            }
                        });
                        if alive.is_err() {
                            return;
                        }
                    }
                    Ok(UploadItem::Done(_)) => {
                        outcome = Ok(());
                        break;
                    }
                    Err(err) => {
                        outcome = Err(format!("{err:#}"));
                        break;
                    }
                }
            }
            let fresh = match outcome.is_ok() {
                true => stat.fs_stat(&repo, &path).await.ok(),
                false => None,
            };
            this.update_in(cx, |this, window, cx| {
                cx.notify();
                let Some(tab) = this.files.tab_mut(id) else {
                    return;
                };
                if let Some(fresh) = fresh {
                    tab.stat = fresh;
                }
                let Some(doc) = tab.opaque_mut() else {
                    return;
                };
                doc.busy = None;
                match outcome {
                    Ok(()) => {
                        if let Some(copy) = &mut doc.local {
                            // 传的这段时间里又改了的话，下一轮还会提示
                            copy.mtime = sent_mtime;
                            copy.changed = false;
                            // 主机上现在是传上去的这份：之后再变才是别处改的
                            if let Some(fresh) = fresh {
                                copy.remote = fresh;
                            }
                        }
                        this.refresh(cx);
                    }
                    Err(err) => {
                        let text = tf!("上传 {name} 失败：{err}", name, err);
                        this.files_error(text, window, cx);
                    }
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// 卡片上的「取消」：正在下载、上传的那一次不做了。
    pub(super) fn cancel_fetch(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(doc) = self.files.tab_mut(id).and_then(OpenFile::opaque_mut) {
            doc.task = None;
            doc.busy = None;
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{name_error, plan_upload};

    #[test]
    fn 名字的规矩() {
        for good in ["a.txt", "说明 1.md", ".gitignore", "a-b_c"] {
            assert_eq!(name_error(good, false), None, "{good}");
        }
        assert_eq!(name_error("docs/图/a.md", true), None);
        assert!(name_error("docs/a.md", false).is_some());
        for bad in [
            "", "  ", "a:b", "a*b", "..", "a/../b", "a//b", "尾巴.", "a\\b", "/a",
        ] {
            assert!(name_error(bad, true).is_some(), "{bad}");
        }
        // Git 的数据目录：哪一层、什么写法都不行
        for bad in [".git", ".GIT/config", "a/.git/hooks/pre-commit", "GIT~1"] {
            assert!(name_error(bad, true).is_some(), "{bad}");
        }
        assert_eq!(name_error(".gitignore", false), None);
    }

    #[test]
    fn 上传的清单_目录展开成一个个文件() {
        let root = std::env::temp_dir().join(format!("kuai-plan-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("包/子")).unwrap();
        std::fs::write(root.join("a.txt"), b"a").unwrap();
        std::fs::write(root.join("包/b.txt"), b"b").unwrap();
        std::fs::write(root.join("包/子/c.txt"), b"c").unwrap();
        // 拖进来的是一个仓库：里面的 .git 不传
        std::fs::create_dir_all(root.join("包/.git")).unwrap();
        std::fs::write(root.join("包/.git/HEAD"), b"ref: refs/heads/main\n").unwrap();
        let plan = plan_upload(&[root.join("a.txt"), root.join("包")]).unwrap();
        let relative: Vec<&str> = plan.iter().map(|(_, to)| to.as_str()).collect();
        assert_eq!(relative, ["a.txt", "包/b.txt", "包/子/c.txt"]);
        assert_eq!(plan[2].0, root.join("包/子/c.txt"));
        assert!(plan_upload(&[root.join("包/.git")]).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn 上传的清单_空目录也建_里面指向目录的链接不跟() {
        let root = std::env::temp_dir().join(format!("kuai-plan-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("包/空")).unwrap();
        std::fs::create_dir_all(root.join("外面")).unwrap();
        std::fs::write(root.join("包/a.txt"), b"a").unwrap();
        std::fs::write(root.join("外面/秘密.txt"), b"x").unwrap();
        let linked = {
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(root.join("外面"), root.join("包/链接")).is_ok()
            }
            #[cfg(windows)]
            {
                // 目录联接不要权限（符号链接要开发者模式）
                std::process::Command::new("cmd")
                    .args(["/c", "mklink", "/J"])
                    .arg(root.join("包").join("链接"))
                    .arg(root.join("外面"))
                    .output()
                    .is_ok_and(|out| out.status.success())
            }
        };
        let plan = plan_upload(&[root.join("包")]).unwrap();
        let relative: Vec<&str> = plan.iter().map(|(_, to)| to.as_str()).collect();
        assert_eq!(relative, ["包/a.txt", "包/空"]);
        assert_eq!(plan[1].0, root.join("包/空"));
        // 直接拖的是链接：照样跟
        if linked {
            let plan = plan_upload(&[root.join("包").join("链接")]).unwrap();
            let relative: Vec<&str> = plan.iter().map(|(_, to)| to.as_str()).collect();
            assert_eq!(relative, ["链接/秘密.txt"]);
        }
        // 先删联接再删目录：remove_dir_all 不跟联接
        let _ = std::fs::remove_dir(root.join("包").join("链接"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
