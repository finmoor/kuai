//! Windows 的目录联接（`mklink /J`，工作树里常用来共用主目录的 `node_modules`、`target`）。
//!
//! Git for Windows 删目录时会走进联接，把它指向的目录清空（`worktree remove`、`checkout -- <路径>`、
//! `reset --hard`；符号链接和 `git clean` 没有这个毛病）。删工作树之前先把里面的联接挪开（[`Aside`]），
//! 别的几处碰上了不做（见 `repo::write::snap::occupied`）。别的系统上没有联接，这里什么都不做。

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use fr_core::tf;

/// `path` 本身是目录联接（或装着一个卷的目录，git 一样会走进去）。
#[cfg(windows)]
pub fn is_junction(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FileAttributeTagInfo, GetFileInformationByHandleEx,
    };
    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;

    let linked = std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink());
    if !linked {
        return false;
    }
    let Ok(file) = std::fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    else {
        // 打不开的说不准：当是
        return true;
    };
    let mut info = FILE_ATTRIBUTE_TAG_INFO {
        FileAttributes: 0,
        ReparseTag: 0,
    };
    // SAFETY: 句柄在 `file` 手里，`info` 的大小照实给
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle().cast(),
            FileAttributeTagInfo,
            (&raw mut info).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    };
    ok == 0 || info.ReparseTag == IO_REPARSE_TAG_MOUNT_POINT
}

#[cfg(not(windows))]
pub fn is_junction(_: &Path) -> bool {
    false
}

/// 在 `at` 建一个指向目录 `target`（完整路径）的联接。不要符号链接的那个权限。
#[cfg(windows)]
pub fn create(target: &Path, at: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt as _;
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;

    let wide = |text: &std::ffi::OsStr| text.encode_wide().collect::<Vec<u16>>();
    // 里面的正斜杠不认：写进去就是个坏的联接
    let mut shown = wide(target.as_os_str());
    for unit in &mut shown {
        if *unit == u16::from(b'/') {
            *unit = u16::from(b'\\');
        }
    }
    // 内核里的写法：`\??\C:\…`；`\\?\` 开头的（卷）只换开头
    let bare = shown.strip_prefix(wide(r"\\?\".as_ref()).as_slice());
    let real = [wide(r"\??\".as_ref()).as_slice(), bare.unwrap_or(&shown)].concat();
    // REPARSE_DATA_BUFFER：标记、后面的长度、保留，再是两个名字各自的位置和长度、两个名字（都以 0 结尾）
    let (real_len, shown_len) = (real.len() * 2, shown.len() * 2);
    let size = |n: usize| u16::try_from(n).map_err(|_| std::io::ErrorKind::InvalidInput);
    let mut data: Vec<u16> = vec![
        IO_REPARSE_TAG_MOUNT_POINT as u16,
        (IO_REPARSE_TAG_MOUNT_POINT >> 16) as u16,
        size(8 + real_len + 2 + shown_len + 2)?,
        0,
        0,
        size(real_len)?,
        size(real_len + 2)?,
        size(shown_len)?,
    ];
    data.extend(real);
    data.push(0);
    data.extend(shown);
    data.push(0);

    std::fs::create_dir(at)?;
    let made = std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(at)
        .and_then(|dir| {
            let mut returned = 0;
            // SAFETY: 句柄在 `dir` 手里，`data` 的大小照实给，不收回什么
            let ok = unsafe {
                DeviceIoControl(
                    dir.as_raw_handle().cast(),
                    FSCTL_SET_REPARSE_POINT,
                    data.as_ptr().cast(),
                    (data.len() * 2) as u32,
                    std::ptr::null_mut(),
                    0,
                    &raw mut returned,
                    std::ptr::null_mut(),
                )
            };
            match ok {
                0 => Err(std::io::Error::last_os_error()),
                _ => Ok(()),
            }
        });
    if made.is_err() {
        let _ = std::fs::remove_dir(at);
    }
    made
}

/// `dir` 里面的联接（不进联接、链接里面）。读不了的目录报错：里面可能有。
fn find(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    if !cfg!(windows) {
        return Ok(found);
    }
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        let failed = || tf!("无法读取 {path}", path = next.display());
        for item in std::fs::read_dir(&next).with_context(failed)? {
            let item = item.with_context(failed)?;
            let kind = item.file_type().with_context(failed)?;
            if kind.is_symlink() {
                if is_junction(&item.path()) {
                    found.push(item.path());
                }
            } else if kind.is_dir() {
                stack.push(item.path());
            }
        }
    }
    Ok(found)
}

/// 挪开了的联接。用完 [`Aside::settle`]。
#[derive(Default)]
pub struct Aside {
    /// 放在哪：工作树旁边新建的目录（同一个卷才挪得动）
    shelf: Option<PathBuf>,
    /// （原来的位置，现在的位置）
    moved: Vec<(PathBuf, PathBuf)>,
}

impl Aside {
    /// 把 `dir` 里面的联接都挪开。有一个挪不动就都放回去，报错。
    pub fn take(dir: &Path) -> Result<Aside> {
        let links = find(dir)?;
        let mut aside = Aside::default();
        if links.is_empty() {
            return Ok(aside);
        }
        let name = dir.file_name().unwrap_or_default().to_string_lossy();
        let shelf = dir.with_file_name(format!(".{name}.links-{}", std::process::id()));
        std::fs::create_dir(&shelf)
            .with_context(|| tf!("无法创建 {path}", path = shelf.display()))?;
        aside.shelf = Some(shelf.clone());
        for (n, link) in links.into_iter().enumerate() {
            let place = shelf.join(n.to_string());
            if let Err(err) = std::fs::rename(&link, &place) {
                aside.settle(false);
                return Err(err)
                    .with_context(|| tf!("无法移开目录联接 {path}", path = link.display()));
            }
            aside.moved.push((link, place));
        }
        Ok(aside)
    }

    /// `removed`：目录删掉了，联接本身也不要了；没删成的放回原处（原来所在的目录没了的不放）。
    pub fn settle(self, removed: bool) {
        for (link, place) in self.moved {
            if removed || std::fs::rename(&place, &link).is_err() {
                // 只删联接本身，不动它指向的目录
                let _ = std::fs::remove_dir(&place);
            }
        }
        if let Some(shelf) = self.shelf {
            let _ = std::fs::remove_dir(shelf);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::files::tests::TempDir;

    /// 建一个指向 `target` 的联接；别的系统上建符号链接。
    pub(crate) fn link(at: &Path, target: &Path) {
        #[cfg(windows)]
        create(target, at).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, at).unwrap();
    }

    /// 和 `mklink /J` 建出来的一样：系统读得出指到哪，走得进去。
    #[cfg(windows)]
    #[test]
    fn 建的联接和系统的一样() {
        let temp = TempDir::new();
        let out = temp.0.join("外面 (1)");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("a.txt"), "x").unwrap();
        let (ours, theirs) = (temp.0.join("ours"), temp.0.join("theirs"));
        create(&out, &ours).unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([&theirs, &out])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        for link in [&ours, &theirs] {
            assert!(is_junction(link));
            assert_eq!(std::fs::read_link(link).unwrap(), out);
            assert_eq!(std::fs::read_to_string(link.join("a.txt")).unwrap(), "x");
        }
        // 已经有东西的不动
        assert!(create(&out, &ours).is_err() && is_junction(&ours));
    }

    #[test]
    fn 联接挪开再放回_删掉时只删联接本身() {
        let temp = TempDir::new();
        let (tree, out) = (temp.0.join("tree"), temp.0.join("out"));
        std::fs::create_dir_all(tree.join("a").join("b")).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("keep.txt"), "x").unwrap();
        let (top, deep) = (
            tree.join("node_modules"),
            tree.join("a").join("b").join("l"),
        );
        link(&top, &out);
        link(&deep, &out);
        assert_eq!(is_junction(&top), cfg!(windows));
        assert!(!is_junction(&tree) && !is_junction(&tree.join("none")));

        let aside = Aside::take(&tree).unwrap();
        assert_eq!(top.exists(), !cfg!(windows));
        assert_eq!(deep.exists(), !cfg!(windows));
        aside.settle(false);
        assert!(top.join("keep.txt").is_file() && deep.join("keep.txt").is_file());

        let aside = Aside::take(&tree).unwrap();
        aside.settle(true);
        assert_eq!(top.exists(), !cfg!(windows));
        assert_eq!(std::fs::read_to_string(out.join("keep.txt")).unwrap(), "x");
        assert_eq!(std::fs::read_dir(&temp.0).unwrap().count(), 2, "不留东西");
    }
}
