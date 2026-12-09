//! 命令行的固定入口 `~/.kuai/bin/kuai`：和常驻进程是同一个程序（kuaid），始终是常驻进程在跑的
//! 那一版。常驻进程启动时把它登记进用户的 PATH（[`publish`]），之后新开的终端都找得到；Kuai 开的
//! 终端另外把这个目录放在 PATH 最前面（`term::add_kuai_env`）。
//!
//! Linux 上是符号链接。Windows 上建符号链接要管理员或开发者模式，用硬链接（同一个盘上）；正被
//! 运行着的换不掉，先改名挪开再链，挪开的下次再删。2.0.0 的入口叫 `kuaid`，换上时删掉。

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use fr_core::tf;

/// 入口所在的目录。
pub fn dir() -> PathBuf {
    crate::dirs::kuai_root().join("bin")
}

/// 入口本身。
pub fn path() -> PathBuf {
    dir().join(if cfg!(windows) { "kuai.exe" } else { "kuai" })
}

/// 让入口指向 `exe`：常驻进程启动、升级换过来时调。
pub fn link(exe: &Path) -> Result<()> {
    let dir = dir();
    std::fs::create_dir_all(&dir).with_context(|| tf!("无法创建 {path}", path = dir.display()))?;
    imp::link(exe, &dir, &path()).with_context(|| tf!("无法写入 {path}", path = path().display()))
}

/// 让之后新开的终端都找得到入口：Windows 把入口所在的目录加进用户的 PATH；Linux 在
/// `~/.local/bin` 放一个链接（Ubuntu、Debian、Fedora 的默认配置把这个目录加进 PATH）。已经有了不动；
/// 测试实例（`FR_KUAID_HOME`）不做。
pub fn publish() -> Result<()> {
    if crate::dirs::isolated() {
        return Ok(());
    }
    #[cfg(windows)]
    fr_core::user_path::add(&dir())?;
    #[cfg(unix)]
    imp::link_local_bin(&crate::dirs::home_dir(), &path())?;
    Ok(())
}

/// 从入口运行的（Windows 上入口是硬链接，看不出指向哪）：找出是哪一版的程序。常驻进程在用的
/// 那一版优先，不然取版本号最大的；那一版的目录已经删了是 None。
#[cfg(windows)]
pub fn resolve(exe: &Path) -> Option<PathBuf> {
    let versioned = (exe.parent().and_then(Path::file_name)).is_some_and(|name| {
        name.to_string_lossy()
            .starts_with(|c: char| c.is_ascii_digit())
    });
    if versioned {
        return None;
    }
    let id = imp::file_id(exe)?;
    if imp::file_id(&path()) != Some(id) {
        return None;
    }
    let root = crate::dirs::kuai_root();
    let current = std::fs::read_to_string(root.join("run").join("current")).unwrap_or_default();
    let mut found: Vec<(String, PathBuf)> = (std::fs::read_dir(&root).ok()?.flatten())
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let program = entry.path().join("kuaid.exe");
            let same = name.starts_with(|c: char| c.is_ascii_digit())
                && imp::file_id(&program) == Some(id);
            same.then_some((name, program))
        })
        .collect();
    found.sort_by_key(|(name, _)| (*name == current.trim(), version(name)));
    found.pop().map(|(_, program)| program)
}

/// 目录名里的版本号（`1.43.0-<哈希>` 的 `1.43.0`），比大小用。
#[cfg(windows)]
fn version(build: &str) -> Vec<u64> {
    let number = build.split('-').next().unwrap_or_default();
    number
        .split('.')
        .map(|part| part.parse().unwrap_or(0))
        .collect()
}

#[cfg(unix)]
mod imp {
    use std::path::Path;

    pub fn link(exe: &Path, dir: &Path, entry: &Path) -> std::io::Result<()> {
        // 2.0.0 的入口
        let _ = std::fs::remove_file(dir.join("kuaid"));
        if std::fs::read_link(entry).is_ok_and(|target| target == exe) {
            return Ok(());
        }
        // 先建在旁边再改名换上去：换的那一下是原子的，不会有找不到入口的时候
        let fresh = dir.join(format!(".kuai.{}", std::process::id()));
        let _ = std::fs::remove_file(&fresh);
        std::os::unix::fs::symlink(exe, &fresh)?;
        std::fs::rename(&fresh, entry).inspect_err(|_| {
            let _ = std::fs::remove_file(&fresh);
        })
    }

    /// `~/.local/bin/kuai` 链接到入口。那里已经有别的 `kuai`（不是链到入口的）就不动，报出来。
    pub fn link_local_bin(home: &Path, entry: &Path) -> std::io::Result<()> {
        let bin = home.join(".local").join("bin");
        let link = bin.join("kuai");
        match std::fs::symlink_metadata(&link) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir_all(&bin)?;
                std::os::unix::fs::symlink(entry, &link)
            }
            Err(err) => Err(err),
            Ok(_) if std::fs::read_link(&link).is_ok_and(|target| target == entry) => Ok(()),
            Ok(_) => Err(std::io::Error::other(format!(
                "{} 已存在，不是指向 {} 的链接",
                link.display(),
                entry.display()
            ))),
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::os::windows::io::AsRawHandle as _;
    use std::path::Path;

    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, GetFileInformationByHandle,
    };

    pub fn link(exe: &Path, dir: &Path, entry: &Path) -> std::io::Result<()> {
        if file_id(exe).is_some_and(|id| file_id(entry) == Some(id)) {
            sweep(dir);
            return Ok(());
        }
        let stamp = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_millis())
        );
        let fresh = dir.join(format!("kuai.{stamp}.new"));
        // 不在一个盘上（隔离的测试目录）建不了硬链接：复制一份
        if std::fs::hard_link(exe, &fresh).is_err() {
            std::fs::copy(exe, &fresh)?;
        }
        if std::fs::rename(&fresh, entry).is_err() {
            // 入口正被运行着（终端里开着 kuai）：改名挪开再换上
            let _ = rename(entry, &dir.join(format!("kuai.{stamp}.old")));
            rename(&fresh, entry).inspect_err(|_| {
                let _ = std::fs::remove_file(&fresh);
            })?;
        }
        sweep(dir);
        Ok(())
    }

    /// 改名。刚起的进程、杀毒软件会短暂占着文件（拒绝访问、共享冲突）：稍等再试，共等约 0.6 秒。
    /// rustup 同样这么做（rust-lang/rustup#1870）。
    fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
        let mut wait = 10;
        loop {
            match std::fs::rename(from, to) {
                Err(err) if wait <= 320 && matches!(err.raw_os_error(), Some(5 | 32)) => {
                    std::thread::sleep(std::time::Duration::from_millis(wait));
                    wait *= 2;
                }
                done => return done,
            }
        }
    }

    /// 删掉挪开的旧入口、上次没换上的，和 2.0.0 的入口 `kuaid.exe`（还在运行的删不掉：改名挪开，
    /// 留到下次）。
    fn sweep(dir: &Path) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let left = (name.starts_with("kuai.") || name.starts_with("kuaid."))
                && (name.ends_with(".old") || name.ends_with(".new"));
            if left {
                let _ = std::fs::remove_file(entry.path());
            } else if name == "kuaid.exe" && std::fs::remove_file(entry.path()).is_err() {
                let away = dir.join(format!("kuaid.{}.old", std::process::id()));
                let _ = rename(&entry.path(), &away);
            }
        }
    }

    /// 文件的身份（卷序列号、文件编号）：硬链接的几个名字是同一个文件。
    pub fn file_id(path: &Path) -> Option<(u32, u64)> {
        let file = std::fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .open(path)
            .ok()?;
        // SAFETY: 全零是合法初值；句柄有效，只往 info 里写
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return None;
        }
        let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        Some((info.dwVolumeSerialNumber, index))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 入口指向给的程序_换一版就跟着换() {
        let dir = std::env::temp_dir().join(format!("kuaid-entry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let entry = bin.join(if cfg!(windows) { "kuai.exe" } else { "kuai" });
        // 2.0.0 的入口
        let legacy = bin.join(if cfg!(windows) { "kuaid.exe" } else { "kuaid" });
        std::fs::write(&legacy, "0").unwrap();
        let (one, two) = (dir.join("one"), dir.join("two"));
        std::fs::write(&one, "1").unwrap();
        std::fs::write(&two, "2").unwrap();
        imp::link(&one, &bin, &entry).unwrap();
        assert_eq!(std::fs::read_to_string(&entry).unwrap(), "1");
        assert!(!legacy.exists(), "旧入口删掉");
        imp::link(&one, &bin, &entry).unwrap();
        imp::link(&two, &bin, &entry).unwrap();
        assert_eq!(std::fs::read_to_string(&entry).unwrap(), "2");
        // 只剩入口自己
        let left: Vec<_> = std::fs::read_dir(&bin).unwrap().flatten().collect();
        assert_eq!(left.len(), 1, "{left:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn 入口正在运行也换得上() {
        use std::process::{Command, Stdio};
        let dir = std::env::temp_dir().join(format!("kuaid-entry-busy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let entry = bin.join("kuai.exe");
        // 拿系统的 ping 当正在运行的程序：运行着的程序删不掉、换不掉，能改名
        let ping = PathBuf::from(std::env::var("SystemRoot").unwrap()).join(r"System32\PING.EXE");
        let (one, two) = (dir.join("one.exe"), dir.join("two"));
        std::fs::copy(&ping, &one).unwrap();
        std::fs::write(&two, "2").unwrap();
        imp::link(&one, &bin, &entry).unwrap();
        let mut running = Command::new(&entry)
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let replaced = imp::link(&two, &bin, &entry);
        let _ = running.kill();
        let _ = running.wait();
        replaced.unwrap();
        assert_eq!(std::fs::read_to_string(&entry).unwrap(), "2");
        imp::link(&two, &bin, &entry).unwrap();
        let left: Vec<_> = std::fs::read_dir(&bin).unwrap().flatten().collect();
        assert_eq!(left.len(), 1, "挪开的旧入口下次删掉：{left:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn 旧入口kuaid正在运行_挪开下次删() {
        use std::process::{Command, Stdio};
        let dir = std::env::temp_dir().join(format!("kuaid-entry-legacy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let ping = PathBuf::from(std::env::var("SystemRoot").unwrap()).join(r"System32\PING.EXE");
        let legacy = bin.join("kuaid.exe");
        std::fs::copy(&ping, &legacy).unwrap();
        let mut running = Command::new(&legacy)
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let (one, entry) = (dir.join("one"), bin.join("kuai.exe"));
        std::fs::write(&one, "1").unwrap();
        let linked = imp::link(&one, &bin, &entry);
        let moved = !legacy.exists();
        let _ = running.kill();
        let _ = running.wait();
        linked.unwrap();
        assert!(moved, "运行着的旧入口改名挪开");
        imp::link(&one, &bin, &entry).unwrap();
        let left: Vec<_> = std::fs::read_dir(&bin).unwrap().flatten().collect();
        assert_eq!(left.len(), 1, "挪开的旧入口下次删掉：{left:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn local_bin里放链接_别人的不动() {
        let home = std::env::temp_dir().join(format!("kuaid-local-bin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let entry = home.join(".kuai/bin/kuai");
        imp::link_local_bin(&home, &entry).unwrap();
        let link = home.join(".local/bin/kuai");
        assert_eq!(std::fs::read_link(&link).unwrap(), entry);
        imp::link_local_bin(&home, &entry).unwrap();
        // 别人的 kuai：不动，报出来
        std::fs::remove_file(&link).unwrap();
        std::fs::write(&link, "mine").unwrap();
        assert!(imp::link_local_bin(&home, &entry).is_err());
        assert_eq!(std::fs::read_to_string(&link).unwrap(), "mine");
        std::fs::remove_dir_all(&home).unwrap();
    }
}
