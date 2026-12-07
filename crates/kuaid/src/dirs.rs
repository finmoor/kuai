//! kuaid 自己的目录在哪、给客户端看的路径怎么写。
//!
//! Windows 上给客户端的路径一律用正斜杠（`C:/Users/x/repo`）：客户端拼路径、取文件名都按 `/` 来，
//! git 和系统的文件接口两种斜杠都认。盘符之上再加一层虚拟的 `/`，里面列着各个盘。

use std::path::PathBuf;

use anyhow::Result;
use fr_core::protocol::DirListing;

/// `~/.kuai` 放在谁的主目录下。可以用环境变量 `FR_KUAID_HOME` 换一个（测试用、Kuai 的测试实例
/// 用，不碰平时在用的那一套）。Linux 上原来只认 `HOME`，测试实例的本机 kuaid 会连到平时在用的
/// 常驻进程上。
pub fn home_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("FR_KUAID_HOME").filter(|dir| !dir.is_empty()) {
        return PathBuf::from(dir);
    }
    PathBuf::from(fr_core::dir::home())
}

/// 测试实例（设了 `FR_KUAID_HOME`）：用户的 PATH 这类平时那一套的东西不碰。
pub fn isolated() -> bool {
    std::env::var_os("FR_KUAID_HOME").is_some_and(|dir| !dir.is_empty())
}

/// `~/.kuai`。
pub fn kuai_root() -> PathBuf {
    home_dir().join(".kuai")
}

/// 给客户端看的路径。
pub fn shown(path: &str) -> String {
    #[cfg(windows)]
    {
        path.replace('\\', "/")
    }
    #[cfg(not(windows))]
    {
        path.to_string()
    }
}

/// 握手时报给客户端的主目录：浏览目录从这里开始。
pub fn home() -> String {
    shown(&fr_core::dir::home())
}

/// 客户端给的路径换成系统认的（Windows 上从虚拟的 `/` 点下来的 `/C:/Users` 是 `C:/Users`）。
pub fn real(path: &str) -> String {
    #[cfg(windows)]
    {
        windows::real(path)
    }
    #[cfg(not(windows))]
    {
        path.to_string()
    }
}

/// `dir.list`：列出子目录。
pub fn list_dir(path: &str, hidden: bool) -> Result<DirListing> {
    #[cfg(windows)]
    {
        windows::list_dir(path, hidden)
    }
    #[cfg(not(windows))]
    {
        fr_core::dir::list_dir_with(path, hidden)
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use fr_core::protocol::DirEntry;

    pub fn list_dir(path: &str, hidden: bool) -> Result<DirListing> {
        let path = path.trim();
        if path == "/" {
            return Ok(drives());
        }
        let mut listing = fr_core::dir::list_dir_with(&real(path), hidden)?;
        listing.path = shown(&listing.path);
        listing.root = listing.root.as_deref().map(shown);
        // 盘的根目录再往上是列着各个盘的那一层
        listing.parent = Some(
            listing
                .parent
                .map_or_else(|| "/".into(), |parent| shown(&parent)),
        );
        Ok(listing)
    }

    /// 客户端拼出来的路径换成系统认的：`/C:` 和 `/C:/Users` 是从虚拟的 `/` 往下点出来的，
    /// 单独一个 `C:` 指的是这个盘的根目录（系统会当成「这个盘的当前目录」）。
    pub(super) fn real(path: &str) -> String {
        let rest = path.strip_prefix('/').unwrap_or(path);
        let drive = rest.len() >= 2
            && rest.as_bytes()[0].is_ascii_alphabetic()
            && rest.as_bytes()[1] == b':';
        match (drive, rest.len()) {
            (true, 2) => format!("{rest}/"),
            (true, _) => rest.to_string(),
            (false, _) => path.to_string(),
        }
    }

    fn drives() -> DirListing {
        // SAFETY: 没有参数，返回各个盘符的位图
        let mask = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
        let entries = (0..26u8)
            .filter(|bit| mask & (1 << bit) != 0)
            .map(|bit| DirEntry {
                name: format!("{}:", (b'A' + bit) as char),
                repo: false,
                hidden: false,
            })
            .collect();
        DirListing {
            path: "/".into(),
            parent: None,
            repo: false,
            items: entries,
            root: None,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn 从虚拟的根点下来的路径换成系统认的() {
            assert_eq!(real("/C:"), "C:/");
            assert_eq!(real("C:"), "C:/");
            assert_eq!(real("/C:/Users"), "C:/Users");
            assert_eq!(real("C:/Users/x"), "C:/Users/x");
            assert_eq!(real("~/src"), "~/src");
            assert_eq!(real("//server/share"), "//server/share");
        }

        #[test]
        fn 盘的根目录往上是列着各个盘的那一层() {
            let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
            let root = list_dir(&format!("/{drive}"), false).unwrap();
            assert_eq!(root.path, format!("{drive}/"));
            assert_eq!(root.parent.as_deref(), Some("/"));
            let top = list_dir("/", false).unwrap();
            assert!(top.parent.is_none());
            assert!(top.items.iter().any(|entry| entry.name == drive));
            // 主目录：正斜杠
            let home = list_dir("~", false).unwrap();
            assert!(!home.path.contains('\\'), "{}", home.path);
            assert!(home.parent.is_some_and(|parent| !parent.contains('\\')));
        }
    }
}
