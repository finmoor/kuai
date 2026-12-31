//! 技能目录里放的链接：Linux 用符号链接，Windows 用目录联接（不要管理员）。
//!
//! 是不是放好了看它指向哪，不看谁建的：别的工具（`npx skills`、CC Switch、dotfiles 脚本）照旧重建同样的链接，不冲突。
//! 删只删链接本身，不走进去。

use std::io::Result;
use std::path::{Path, PathBuf};

use super::is_link;

/// `at` 那里现在是什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At {
    None,
    /// 走到底就是那份正文：`link` 是经链接到的，不然正文本来就在这里
    Here {
        link: bool,
    },
    /// 链接，指到别处
    Away,
    /// 链接，指的地方没有了；`ours`：指的就是那份正文该在的地方
    Dead {
        ours: bool,
    },
    /// 不是链接
    Real,
}

pub fn look(at: &Path, body: &Path) -> At {
    if std::fs::symlink_metadata(at).is_err() {
        return At::None;
    }
    let link = is_link(at);
    match (std::fs::canonicalize(at), std::fs::canonicalize(body)) {
        (Ok(there), Ok(body)) if there == body => At::Here { link },
        (Err(_), _) if link => At::Dead {
            ours: aim(at).is_some_and(|to| same(&to, body)),
        },
        _ if link => At::Away,
        _ => At::Real,
    }
}

/// 链接写着的是哪；读不出来的是 None。
pub fn aim(at: &Path) -> Option<PathBuf> {
    let to = std::fs::read_link(at).ok()?;
    let text = to.to_string_lossy();
    // 目录联接里是 `\??\C:\…`、`\\?\C:\…`
    let bare = (text.strip_prefix(r"\??\")).or_else(|| text.strip_prefix(r"\\?\"));
    Some(match bare {
        Some(bare) => PathBuf::from(bare),
        None if to.is_relative() => at.parent()?.join(to),
        None => to,
    })
}

fn same(a: &Path, b: &Path) -> bool {
    let plain = |path: &Path| {
        let text = path.to_string_lossy().replace('\\', "/");
        let text = text.trim_end_matches('/');
        match cfg!(windows) {
            true => text.to_lowercase(),
            false => text.to_string(),
        }
    };
    plain(a) == plain(b)
}

/// 技能目录 `dir` 里能不能放指向 `body` 的链接。放不了的放副本：
/// - Windows 上在 git 仓库里的：Git for Windows 会走进联接，把正文删空（见 [`crate::junction`]）
/// - 正文在网络盘的：联接指不过去
pub fn fits(dir: &Path, body: &Path) -> bool {
    if !cfg!(windows) {
        return true;
    }
    let real = std::fs::canonicalize(body).unwrap_or_else(|_| body.to_path_buf());
    let remote = real.to_string_lossy().starts_with(r"\\?\UNC\");
    !remote && !dir.ancestors().any(|dir| dir.join(".git").exists())
}

pub fn make(body: &Path, at: &Path) -> Result<()> {
    if let Some(dir) = at.parent() {
        std::fs::create_dir_all(dir)?;
    }
    #[cfg(windows)]
    return crate::junction::create(body, at);
    #[cfg(not(windows))]
    return std::os::unix::fs::symlink(body, at);
}

/// 删链接本身；不是链接的不动。
pub fn cut(at: &Path) -> Result<()> {
    if !is_link(at) {
        return Ok(());
    }
    // 目录的链接在 Windows 上要当目录删，别处当文件删
    match cfg!(windows) {
        true => std::fs::remove_dir(at).or_else(|_| std::fs::remove_file(at)),
        false => std::fs::remove_file(at),
    }
}
