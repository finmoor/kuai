//! 浏览目录：打开服务器上的仓库时列出目录。kuaid 和客户端的本机通道共用。

use crate::tf;
use std::path::Path;

use anyhow::{Context as _, Result};

use crate::protocol::{DirEntry, DirListing};

/// 当前用户的主目录。Windows 上先看 `USERPROFILE`：`HOME` 不一定有，有也可能是别的写法。
pub fn home() -> String {
    let order = match cfg!(windows) {
        true => ["USERPROFILE", "HOME"],
        false => ["HOME", "USERPROFILE"],
    };
    order
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|dir| !dir.is_empty()))
        .unwrap_or_else(|| "/".into())
}

/// 路径在主目录 `home` 下的写成 `~` 开头（给人看）。`windows`：路径是 Windows 主机上的，两种斜杠都
/// 认、不分大小写；别的系统上只认 `/`、分大小写（`/home/A` 不在 `/home/a` 下）。按整段比：`/home/ab`
/// 不在 `/home/a` 下。
pub fn tilde(path: &str, home: &str, windows: bool) -> String {
    let separators: &[char] = match windows {
        true => &['/', '\\'],
        false => &['/'],
    };
    let home = home.trim_end_matches(separators);
    if home.is_empty() || path.len() < home.len() || !path.is_char_boundary(home.len()) {
        return path.to_string();
    }
    let (head, rest) = path.split_at(home.len());
    let same = match windows {
        true => head.replace('\\', "/").to_lowercase() == home.replace('\\', "/").to_lowercase(),
        false => head == home,
    };
    match same {
        true if rest.is_empty() => "~".into(),
        true if rest.starts_with(separators) => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// 几个路径写在一起给人看时的写法：在主目录 `home` 下的写成 `~` 开头，Windows 主机上一律用反斜杠。
pub fn spell(path: &str, home: &str, windows: bool) -> String {
    let path = tilde(path, home, windows);
    match windows {
        true => path.replace('/', "\\"),
        false => path,
    }
}

/// Windows 上终端会话的名字怎么比：名字是仓库路径（后面可能还有序号），同一个目录有几种写法
/// （两种斜杠、盘符和名字的大小写），统一成正斜杠、小写再比。本机的 Kuai 和从别的电脑连上来的
/// Kuai 这样才认得出是同一个终端。kuaid 和客户端共用。
pub fn windows_key(key: &str) -> String {
    key.replace('\\', "/").to_lowercase()
}

/// 路径是 Windows 的写法（带盘符、`\\` 开头的网络路径）：反斜杠是分隔符。Linux 路径里的反斜杠是
/// 名字里的普通字符。
pub fn is_windows_path(path: &str) -> bool {
    path.as_bytes().get(1) == Some(&b':') || path.starts_with("\\\\")
}

/// 统一成正斜杠：只换 Windows 路径里的反斜杠（见 [`is_windows_path`]），Linux 路径原样。
pub fn forward_slashes(path: &str) -> String {
    match is_windows_path(path) {
        true => path.replace('\\', "/"),
        false => path.to_string(),
    }
}

/// 列出一个目录下的子目录，标出哪些是仓库。`path` 为空或 `~` 表示主目录，也支持 `~/xxx`。
pub fn list_dir(path: &str) -> Result<DirListing> {
    list_dir_with(path, false)
}

/// 同 [`dir.list`]；`hidden` 时以 `.` 开头的目录（`.git` 除外）也列，标上 [`DirEntry::hidden`]。
/// 顺带往上找这个目录在哪个仓库里（[`DirListing::root`]）。
pub fn list_dir_with(path: &str, hidden: bool) -> Result<DirListing> {
    let home = home();
    let path = match path.trim() {
        "" | "~" => home.clone(),
        p => match p.strip_prefix("~/") {
            Some(rest) => format!("{home}/{rest}"),
            None => p.to_string(),
        },
    };
    let dir = std::fs::canonicalize(&path).with_context(|| tf!("无法打开 {path}", path))?;
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(&dir).with_context(|| tf!("无法读取 {dir}", dir = show(&dir)))?
    {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        let dotted = name.starts_with('.');
        if dotted && (!hidden || name == ".git") {
            continue;
        }
        // 跟随符号链接判断是不是目录
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        entries.push(DirEntry {
            repo: path.join(".git").exists(),
            name,
            hidden: dotted,
        });
    }
    // 隐藏的排在后面
    entries.sort_by_cached_key(|e| (e.hidden, e.name.to_lowercase()));
    Ok(DirListing {
        path: show(&dir),
        parent: dir.parent().map(show),
        repo: dir.join(".git").exists(),
        root: enclosing_repo(&dir).map(|root| show(&root)),
        items: entries,
    })
}

/// 往上找第一个有 `.git`（目录，或者子模块、工作树的 `.git` 文件）的目录。
fn enclosing_repo(dir: &Path) -> Option<std::path::PathBuf> {
    dir.ancestors()
        .take(64)
        .find(|at| std::fs::symlink_metadata(at.join(".git")).is_ok())
        .map(Path::to_path_buf)
}

/// 路径转成显示用的字符串；去掉 Windows 上 canonicalize 加的 `\\?\` 前缀。共享目录（`\\?\UNC\主机\共享`）
/// 换回 `\\主机\共享`：只去前缀会剩下 `UNC\主机\共享`，成了相对路径。
pub fn show(path: &Path) -> String {
    let s = path.to_string_lossy().into_owned();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    match s.strip_prefix(r"\\?\") {
        Some(rest) => rest.to_string(),
        None => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 主目录写成波浪线_按主机的规矩() {
        assert_eq!(tilde("/home/a/repo", "/home/a", false), "~/repo");
        assert_eq!(tilde("/home/a", "/home/a/", false), "~");
        assert_eq!(tilde("/home/ab", "/home/a", false), "/home/ab");
        // Linux 上分大小写，反斜杠是名字里的字
        assert_eq!(tilde("/home/A/repo", "/home/a", false), "/home/A/repo");
        assert_eq!(tilde(r"/home/a\b", "/home/a", false), r"/home/a\b");
        // Windows：两种斜杠、大小写都认
        assert_eq!(tilde(r"C:\Users\a\repo", r"C:\Users\a", true), r"~\repo");
        assert_eq!(tilde(r"C:\Users\A\repo", "c:/users/a", true), r"~\repo");
        assert_eq!(tilde("/opt/skills", "", true), "/opt/skills");
    }

    #[test]
    fn 同一个目录的几种写法是同一个名字() {
        assert_eq!(windows_key(r"C:\Users\me\Repo"), "c:/users/me/repo");
        assert_eq!(windows_key("c:/Users/me/repo"), "c:/users/me/repo");
        // 第 2 个终端起名字后面带着的序号不受影响
        assert_eq!(windows_key("C:\\Repo\u{1f}2"), "c:/repo\u{1f}2");
    }

    #[test]
    fn 只换_windows_路径里的反斜杠_linux_的原样() {
        assert_eq!(forward_slashes(r"C:\Users\me"), "C:/Users/me");
        assert_eq!(forward_slashes(r"\\nas\share"), "//nas/share");
        assert_eq!(forward_slashes(r"/home/me/a\b"), r"/home/me/a\b");
        assert!(!is_windows_path("/home/me"));
    }

    #[test]
    fn 共享目录去掉前缀后还是共享目录() {
        assert_eq!(show(Path::new(r"\\?\UNC\srv\share\a")), r"\\srv\share\a");
        assert_eq!(show(Path::new(r"\\?\C:\Users")), r"C:\Users");
        assert_eq!(show(Path::new("/home/me")), "/home/me");
    }

    #[test]
    fn 只列子目录并标出仓库() {
        let root = std::env::temp_dir().join(format!("fr-dir-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("b-repo/.git")).unwrap();
        std::fs::create_dir_all(root.join("A-plain")).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::write(root.join("file.txt"), "x").unwrap();

        let listing = list_dir(&root.to_string_lossy()).unwrap();
        let names: Vec<_> = listing.items.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["A-plain", "b-repo"]);
        assert!(!listing.items[0].repo);
        assert!(listing.items[1].repo);
        assert!(!listing.repo);
        assert!(listing.parent.is_some());

        let inner = list_dir(&root.join("b-repo").to_string_lossy()).unwrap();
        assert!(inner.repo);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
