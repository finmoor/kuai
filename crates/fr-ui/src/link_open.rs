//! 网址、路径链接在终端（`terminal/links.rs`）和对话页（`chat/links.rs`）共用的部分：单击时打开什么
//! （[`Open`]）、右键菜单列哪几项（[`items`]）、路径在不在怎么问（[`is_dir`]）。认字的规则在
//! `fr_core::term_link`；点了以后怎么打开各管各的（终端发 `TerminalEvent`，对话页发 `ChatEvent`）。

use fr_channel::Channel;
use fr_core::i18n::tr;
use fr_core::term_link::Place;
use gpui_kit::BackgroundExecutor;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};

use crate::open_with;

/// 单击链接时打开什么。
#[derive(Clone, PartialEq, Debug)]
pub enum Open {
    Url(String),
    /// 仓库里的文件、目录（相对仓库根）
    Repo {
        path: String,
        at: Option<(u32, u32)>,
        dir: bool,
    },
    /// 仓库外的文件、目录（绝对路径）
    Outside {
        path: String,
        dir: bool,
    },
}

/// 链接菜单里点了哪一项。
#[derive(Clone, PartialEq, Debug)]
pub enum LinkAction {
    /// 在文件页中打开、显示仓库里的路径
    Files {
        path: String,
        at: Option<(u32, u32)>,
        dir: bool,
    },
    /// 仓库里的网页在浏览器中打开
    Browser(String),
    /// 仓库里的文件用默认程序打开
    Default(String),
    Url(String),
    /// 仓库外的文件用默认程序打开（主机上的取一份副本）、目录在资源管理器里打开
    OutsideFile(String),
    OutsideDir(String),
    /// 在资源管理器中显示（本机的完整路径）
    Reveal(String),
    CopyText(String),
}

/// 问到的路径（在哪、是不是目录）、要跳到的行列：单击时打开什么。
pub fn opening((place, dir): (Place, bool), at: Option<(u32, u32)>) -> Open {
    match place {
        Place::Repo(path) => Open::Repo { path, at, dir },
        Place::Outside(path) => Open::Outside { path, dir },
    }
}

/// 太长的写法把中间换成「…」，留下开头和结尾（文件名在结尾）。
pub fn middle_cut(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let head = max / 3;
    let tail = max - head - 1;
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(count - tail).collect();
    format!("{start}…{end}")
}

/// 网络路径（`\\主机\共享`）：Windows 上看它在不在会去连那台主机，可能把登录凭据发过去。
pub fn network_path(path: &str) -> bool {
    path.starts_with(r"\\") || path.starts_with("//")
}

/// 主机上的绝对路径拆成仓库通道要的（根、相对根的路径）：`/tmp/a.log` → (`/`, `tmp/a.log`)，
/// Windows 主机的 `C:\logs\a.log` → (`C:/`, `logs/a.log`)。不是绝对路径的没有。
pub fn remote_split(path: &str) -> Option<(String, String)> {
    let path = path.replace('\\', "/");
    if let Some(rest) = path.strip_prefix('/') {
        return Some(("/".to_string(), rest.to_string()));
    }
    let bytes = path.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/' {
        return Some((path[..3].to_string(), path[3..].to_string()));
    }
    None
}

/// `place` 在不在：在的话是不是目录。仓库里的问仓库通道（`root` 是仓库根）；仓库外的，仓库在这台
/// 电脑上（`local`）就看本机的文件系统，在主机上从那边文件系统的根问起。没有通道、问不到的算不在。
pub async fn is_dir(
    channel: Option<&Channel>,
    root: &str,
    local: bool,
    place: &Place,
    executor: &BackgroundExecutor,
) -> Option<bool> {
    let stat = |root: &str, path: &str| {
        let asked = channel.map(|channel| channel.fs_stat(root, path));
        async move {
            let stat = asked?.await.ok()?;
            stat.exists.then_some(stat.dir)
        }
    };
    match place {
        Place::Repo(path) => stat(root, path).await,
        Place::Outside(path) if local => {
            let path = path.clone();
            executor
                .spawn(async move { std::fs::metadata(&path).ok().map(|m| m.is_dir()) })
                .await
        }
        Place::Outside(path) => {
            let (root, rel) = remote_split(path)?;
            stat(&root, &rel).await
        }
    }
}

/// 链接菜单里 `open` 能做的事（目录：在文件页中显示、在资源管理器中显示、复制路径；文件：在文件页中
/// 打开、在浏览器中打开（网页、SVG）、用默认程序打开、复制路径；网址：在浏览器中打开、复制链接）。
/// `base` 是仓库根和仓库在不在这台电脑上，不知道开在哪个仓库是 None。每一项由 `item` 做出来：文字、
/// 点了做什么、是不是第一项（和单击一样的那一项）。
pub fn items(
    menu: PopupMenu,
    open: Open,
    base: Option<(&str, bool)>,
    item: &dyn Fn(&'static str, LinkAction, bool) -> PopupMenuItem,
) -> PopupMenu {
    let first = |label, action| item(label, action, true);
    let act = |label, action| item(label, action, false);
    let local = base.is_some_and(|(_, local)| local);
    let remote = base.is_some_and(|(_, local)| !local);
    let full = |path: &str| match base {
        Some((root, local)) => open_with::full_path(root, !local, path),
        None => path.to_string(),
    };
    match open {
        Open::Url(url) => menu
            .item(first(tr("在浏览器中打开"), LinkAction::Url(url.clone())))
            .item(act(tr("复制链接"), LinkAction::CopyText(url))),
        Open::Repo {
            path,
            at,
            dir: true,
        } => {
            let shown = LinkAction::Files {
                path: path.clone(),
                at,
                dir: true,
            };
            let mut menu = menu.item(first(tr("在文件页中显示"), shown));
            if local {
                let reveal = LinkAction::Reveal(full(&path));
                menu = menu.item(act(crate::shell::reveal_label(), reveal));
            }
            menu.separator()
                .item(act(tr("复制路径"), LinkAction::CopyText(full(&path))))
                .item(act(tr("复制相对路径"), LinkAction::CopyText(path)))
        }
        Open::Repo {
            path,
            at,
            dir: false,
        } => {
            let opened = LinkAction::Files {
                path: path.clone(),
                at,
                dir: false,
            };
            let mut menu = menu.item(first(tr("在文件页中打开"), opened));
            if open_with::is_web(&path) {
                let browser = LinkAction::Browser(path.clone());
                menu = menu.item(act(tr("在浏览器中打开"), browser));
            }
            menu.item(act(tr("用默认程序打开"), LinkAction::Default(path.clone())))
                .separator()
                .item(act(tr("复制路径"), LinkAction::CopyText(full(&path))))
                .item(act(tr("复制相对路径"), LinkAction::CopyText(path)))
        }
        // 主机上仓库外的：目录只能复制路径，文件用默认程序打开一份副本
        Open::Outside { path, dir: true } if remote => {
            menu.item(act(tr("复制路径"), LinkAction::CopyText(path)))
        }
        Open::Outside { path, dir: false } if remote => menu
            .item(first(
                tr("用默认程序打开副本"),
                LinkAction::OutsideFile(path.clone()),
            ))
            .separator()
            .item(act(tr("复制路径"), LinkAction::CopyText(path))),
        Open::Outside { path, dir: true } => menu
            .item(first(
                crate::shell::open_folder_label(),
                LinkAction::OutsideDir(path.clone()),
            ))
            .separator()
            .item(act(tr("复制路径"), LinkAction::CopyText(path))),
        Open::Outside { path, dir: false } => menu
            .item(first(
                tr("用默认程序打开"),
                LinkAction::OutsideFile(path.clone()),
            ))
            .item(act(
                crate::shell::reveal_label(),
                LinkAction::Reveal(path.clone()),
            ))
            .separator()
            .item(act(tr("复制路径"), LinkAction::CopyText(path))),
    }
}

#[cfg(test)]
mod tests {
    use super::remote_split;

    #[test]
    fn 主机上的绝对路径拆成根和相对路径() {
        assert_eq!(
            remote_split("/tmp/build.log"),
            Some(("/".to_string(), "tmp/build.log".to_string()))
        );
        assert_eq!(
            remote_split(r"C:\logs\a.log"),
            Some(("C:/".to_string(), "logs/a.log".to_string()))
        );
        assert_eq!(remote_split("src/main.rs"), None);
    }
}
