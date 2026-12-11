//! 路径参数：写成绝对路径、拆成 `fs.*` 要的「根 + 其余」。在这台电脑上办事的照当前目录补全；经
//! `--host` 在别的主机上办事的照那台主机的写法，`~` 和相对路径从它的主目录算（和 scp 一样）。

use super::client::{self, Remote};

/// 路径写成绝对路径，去掉 `.`、`..`（不碰磁盘：目录可能不存在）。
pub fn absolute(path: &str) -> String {
    match client::remote() {
        Some(remote) => Place::on(remote, path).full(),
        None => local(path),
    }
}

/// `fs.*` 按「仓库根 + 相对路径」说：绝对路径拆成根（`/`、`C:\`）和后面的部分（用 `/`）。
pub fn split(path: &str) -> (String, String) {
    match client::remote() {
        Some(remote) => Place::on(remote, path).split(),
        None => local_split(&local(path)),
    }
}

/// 删除、覆盖用的 [`absolute`]：`..` 照目标主机的规矩认，不照字面去掉。Windows 上系统本来就照字面
/// 去掉；Linux、macOS 上 `a/链接/..` 回到的是链接目标的上一级：这台电脑上的把 `..` 之前的部分在磁盘上
/// 解析（最后一段是链接时照旧删链接本身），经 `--host` 在这类主机上的碰不到那台主机的磁盘，含 `..`
/// 的拒绝。
pub fn absolute_exact(path: &str) -> anyhow::Result<String> {
    match client::remote() {
        Some(remote) => Ok(Place::exact(remote, path)?.full()),
        None => local_exact(path),
    }
}

/// 同 [`split`]，按 [`absolute_exact`] 的规矩。
pub fn split_exact(path: &str) -> anyhow::Result<(String, String)> {
    match client::remote() {
        Some(remote) => Ok(Place::exact(remote, path)?.split()),
        None => Ok(local_split(&local_exact(path)?)),
    }
}

/// 这台电脑上的，`..` 照系统的规矩：见 [`absolute_exact`]。
fn local_exact(path: &str) -> anyhow::Result<String> {
    if cfg!(windows) {
        return Ok(local(path));
    }
    use std::path::{Component, Path, PathBuf};
    let given = Path::new(path);
    let full = match given.is_absolute() {
        true => given.to_path_buf(),
        false => std::env::current_dir()
            .map(|dir| dir.join(given))
            .unwrap_or_else(|_| given.to_path_buf()),
    };
    let parts: Vec<Component> = full.components().collect();
    let Some(last) = parts.iter().rposition(|part| *part == Component::ParentDir) else {
        return Ok(local(path));
    };
    let head: PathBuf = parts[..=last].iter().collect();
    let mut real = std::fs::canonicalize(&head)
        .map_err(|_| super::out::usage(fr_core::tf!("路径无效：{path}", path = path)))?;
    for part in &parts[last + 1..] {
        if let Component::Normal(name) = part {
            real.push(name);
        }
    }
    Ok(real.to_string_lossy().into_owned())
}

/// 这台电脑上的：相对当前目录。
fn local(path: &str) -> String {
    let path = std::path::Path::new(path);
    let full = match path.is_absolute() {
        true => path.to_path_buf(),
        false => std::env::current_dir()
            .map(|dir| dir.join(path))
            .unwrap_or_else(|_| path.to_path_buf()),
    };
    let mut parts: Vec<std::path::Component> = Vec::new();
    for part in full.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if matches!(parts.last(), Some(std::path::Component::Normal(_))) {
                    parts.pop();
                }
            }
            other => parts.push(other),
        }
    }
    let joined: std::path::PathBuf = parts.iter().collect();
    let text = joined.to_string_lossy().into_owned();
    text.strip_prefix(r"\\?\")
        .map(str::to_string)
        .unwrap_or(text)
}

fn local_split(full: &str) -> (String, String) {
    let mut root = String::new();
    let mut rest = Vec::new();
    for part in std::path::Path::new(full).components() {
        match part {
            std::path::Component::Prefix(prefix) => {
                root.push_str(&prefix.as_os_str().to_string_lossy())
            }
            std::path::Component::RootDir => root.push(std::path::MAIN_SEPARATOR),
            std::path::Component::Normal(name) => rest.push(name.to_string_lossy().into_owned()),
            _ => {}
        }
    }
    (root, rest.join("/"))
}

/// 别的主机上的一个路径：根（`/`、`C:\`、`\\主机\共享\`）和后面的各段。照那台主机的写法拆，不照
/// 这台电脑的（在 Windows 上操作 Linux 主机，反过来也一样）。
struct Place {
    root: String,
    parts: Vec<String>,
    windows: bool,
}

impl Place {
    fn on(remote: &Remote, path: &str) -> Place {
        let windows = remote.windows;
        let separator = |c: char| c == '/' || (windows && c == '\\');
        let (home_root, home) = match rooted(&remote.home, windows) {
            Some((root, rest)) => (root, rest),
            None if windows => (r"C:\".to_string(), ""),
            None => ("/".to_string(), ""),
        };
        let (root, pieces) = match rooted(path, windows) {
            Some((root, rest)) => (root, vec![rest]),
            // Windows 上只写了开头的斜杠：主目录所在的盘
            None if path.starts_with(separator) => (home_root, vec![path]),
            None => {
                let rest = match path.strip_prefix('~') {
                    Some(rest) if rest.is_empty() || rest.starts_with(separator) => rest,
                    _ => path,
                };
                (home_root, vec![home, rest])
            }
        };
        let mut parts: Vec<String> = Vec::new();
        for part in pieces.iter().flat_map(|piece| piece.split(separator)) {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                name => parts.push(name.to_string()),
            }
        }
        Place {
            root,
            parts,
            windows,
        }
    }

    /// 同 [`Place::on`]，但 Linux 这类主机上含 `..` 的拒绝（见 [`absolute_exact`]）。
    fn exact(remote: &Remote, path: &str) -> anyhow::Result<Place> {
        let parent = !remote.windows && path.split('/').any(|part| part == "..");
        if parent {
            return Err(super::out::usage(fr_core::tf!(
                "经 --host 删除、写入时，路径不能含 ..：{path}",
                path = path
            )));
        }
        Ok(Place::on(remote, path))
    }

    fn full(&self) -> String {
        let separator = if self.windows { "\\" } else { "/" };
        format!("{}{}", self.root, self.parts.join(separator))
    }

    fn split(&self) -> (String, String) {
        (self.root.clone(), self.parts.join("/"))
    }
}

/// 绝对路径的根和后面的部分；不是绝对路径是 None。Windows 上认盘符（`C:`、`C:\`，两种斜杠）和
/// `\\主机\共享`，根一律写成反斜杠结尾。
fn rooted(path: &str, windows: bool) -> Option<(String, &str)> {
    if !windows {
        return path.strip_prefix('/').map(|rest| ("/".to_string(), rest));
    }
    let separator = |c: char| c == '/' || c == '\\';
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Some((format!(r"{}\", &path[..2]), &path[2..]));
    }
    let unc = path
        .strip_prefix(r"\\")
        .or_else(|| path.strip_prefix("//"))?;
    let mut names = unc.splitn(3, separator);
    let (server, share) = (names.next()?, names.next()?);
    if server.is_empty() || share.is_empty() {
        return None;
    }
    Some((format!(r"\\{server}\{share}\"), names.next().unwrap_or("")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 绝对路径拆成根和其余() {
        #[cfg(unix)]
        assert_eq!(
            local_split("/home/a/x.txt"),
            ("/".into(), "home/a/x.txt".into())
        );
        #[cfg(windows)]
        assert_eq!(
            local_split(r"C:\Users\a\x.txt"),
            (r"C:\".into(), "Users/a/x.txt".into())
        );
    }

    #[test]
    fn 别的主机上的路径照它的写法_从它的主目录算() {
        let linux = Remote {
            windows: false,
            home: "/home/dev".into(),
        };
        let full = |path: &str| Place::on(&linux, path).full();
        assert_eq!(full("work/app"), "/home/dev/work/app");
        assert_eq!(full("."), "/home/dev");
        assert_eq!(full("~"), "/home/dev");
        assert_eq!(full("~/x/../y/"), "/home/dev/y");
        assert_eq!(full("/etc/./hosts"), "/etc/hosts");
        assert_eq!(full("../../../.."), "/");
        // 波浪线只在开头单独一段才是主目录；反斜杠在 Linux 上是文件名里的字
        assert_eq!(full("~x"), "/home/dev/~x");
        assert_eq!(full(r"a\b"), r"/home/dev/a\b");
        assert_eq!(
            Place::on(&linux, "/srv/data/x.txt").split(),
            ("/".into(), "srv/data/x.txt".into())
        );
        assert_eq!(Place::on(&linux, "/").split(), ("/".into(), "".into()));

        // Windows 主机报的主目录是正斜杠；两种斜杠都认，写出来是反斜杠
        let windows = Remote {
            windows: true,
            home: "C:/Users/dev".into(),
        };
        let full = |path: &str| Place::on(&windows, path).full();
        assert_eq!(full(r"work\app"), r"C:\Users\dev\work\app");
        assert_eq!(full("~/work"), r"C:\Users\dev\work");
        assert_eq!(full(r"~\..\other"), r"C:\Users\other");
        assert_eq!(full("d:/x/./y/.."), r"d:\x");
        assert_eq!(full("D:"), r"D:\");
        assert_eq!(full(r"\Windows"), r"C:\Windows");
        assert_eq!(
            Place::on(&windows, r"C:\Users\dev\x.txt").split(),
            (r"C:\".into(), "Users/dev/x.txt".into())
        );
        assert_eq!(
            Place::on(&windows, r"\\nas\share\a\b").split(),
            (r"\\nas\share\".into(), "a/b".into())
        );
        assert_eq!(full("//nas/share"), r"\\nas\share\");

        // 没报主目录的：从根算
        let bare = Remote {
            windows: false,
            home: String::new(),
        };
        assert_eq!(Place::on(&bare, "x").full(), "/x");
    }

    #[test]
    fn 删除写入的路径_linux_主机上含点点的拒绝_windows_照字面() {
        let linux = Remote {
            windows: false,
            home: "/home/dev".into(),
        };
        assert!(Place::exact(&linux, "~/x/../y").is_err());
        assert!(Place::exact(&linux, "../y").is_err());
        assert_eq!(
            Place::exact(&linux, "~/x/y").unwrap().full(),
            "/home/dev/x/y"
        );
        // 名字里带两个点的不算
        assert_eq!(
            Place::exact(&linux, "a..b").unwrap().full(),
            "/home/dev/a..b"
        );
        let windows = Remote {
            windows: true,
            home: "C:/Users/dev".into(),
        };
        assert_eq!(
            Place::exact(&windows, r"~\..\other").unwrap().full(),
            r"C:\Users\other"
        );
    }

    #[cfg(unix)]
    #[test]
    fn 这台电脑上_点点经过链接回到链接目标的上一级() {
        let base = std::env::temp_dir().join(format!("kuai-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("real").join("sub")).unwrap();
        std::os::unix::fs::symlink(base.join("real").join("sub"), base.join("link")).unwrap();
        let given = format!("{}/link/../x.txt", base.display());
        let real = std::fs::canonicalize(base.join("real")).unwrap();
        assert_eq!(
            local_exact(&given).unwrap(),
            real.join("x.txt").to_string_lossy()
        );
        // 照字面会去掉 link 和 ..，指到 base 下面
        assert_eq!(local(&given), base.join("x.txt").to_string_lossy());
        // 最后一段是链接的，照旧是链接本身
        let link = format!("{}/link", base.display());
        assert_eq!(local_exact(&link).unwrap(), link);
        // 不存在的目录上的 .. 说不清
        assert!(local_exact(&format!("{}/none/../x", base.display())).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }
}
