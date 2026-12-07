//! 固定入口 `~/.kuai/bin/kuaid`：始终是常驻进程在跑的那一版。Kuai 开的终端把这个目录加进 PATH
//! （`term::add_kuai_env`），系统的 PATH、shell 的配置不改。
//!
//! Linux 上是符号链接。Windows 上建符号链接要管理员或开发者模式，用硬链接（同一个盘上）；正被
//! 运行着的换不掉，先改名挪开再链，挪开的下次再删。

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use fr_core::tf;

/// 入口所在的目录。
pub fn dir() -> PathBuf {
    crate::dirs::kuai_root().join("bin")
}

/// 入口本身。
pub fn path() -> PathBuf {
    dir().join(if cfg!(windows) { "kuaid.exe" } else { "kuaid" })
}

/// 让入口指向 `exe`：常驻进程启动、升级换过来时调。
pub fn link(exe: &Path) -> Result<()> {
    let dir = dir();
    std::fs::create_dir_all(&dir).with_context(|| tf!("无法创建 {path}", path = dir.display()))?;
    imp::link(exe, &dir, &path()).with_context(|| tf!("无法写入 {path}", path = path().display()))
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
        if std::fs::read_link(entry).is_ok_and(|target| target == exe) {
            return Ok(());
        }
        // 先建在旁边再改名换上去：换的那一下是原子的，不会有找不到入口的时候
        let fresh = dir.join(format!(".kuaid.{}", std::process::id()));
        let _ = std::fs::remove_file(&fresh);
        std::os::unix::fs::symlink(exe, &fresh)?;
        std::fs::rename(&fresh, entry).inspect_err(|_| {
            let _ = std::fs::remove_file(&fresh);
        })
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
        let fresh = dir.join(format!("kuaid.{stamp}.new"));
        // 不在一个盘上（隔离的测试目录）建不了硬链接：复制一份
        if std::fs::hard_link(exe, &fresh).is_err() {
            std::fs::copy(exe, &fresh)?;
        }
        if std::fs::rename(&fresh, entry).is_err() {
            // 入口正被运行着（终端里开着 kuaid）：改名挪开再换上
            let _ = std::fs::rename(entry, dir.join(format!("kuaid.{stamp}.old")));
            std::fs::rename(&fresh, entry).inspect_err(|_| {
                let _ = std::fs::remove_file(&fresh);
            })?;
        }
        sweep(dir);
        Ok(())
    }

    /// 删掉挪开的旧入口、上次没换上的（还在运行的删不掉，留到下次）。
    fn sweep(dir: &Path) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("kuaid.") && (name.ends_with(".old") || name.ends_with(".new")) {
                let _ = std::fs::remove_file(entry.path());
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
        let entry = bin.join("kuaid");
        let (one, two) = (dir.join("one"), dir.join("two"));
        std::fs::write(&one, "1").unwrap();
        std::fs::write(&two, "2").unwrap();
        imp::link(&one, &bin, &entry).unwrap();
        assert_eq!(std::fs::read_to_string(&entry).unwrap(), "1");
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
        let entry = bin.join("kuaid.exe");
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
}
