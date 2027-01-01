//! 「用默认程序打开」主机上的文件时下载的本机副本：放在哪、子目录怎么建、旧的怎么清。仓库的文件页、
//! 终端和对话里点开的文件都用。

use std::path::{Path, PathBuf};
use std::time::Duration;

use fr_channel::FsStat;

/// 「用默认程序打开」下载的副本都放在这个目录下面，每次下载一个子目录（见 `new_copy_dir`）。Windows
/// 上是 `%TEMP%\kuai-open`（本来就只有这个用户进得去）；Linux 上的 `/tmp` 是大家共用的，别的用户能先
/// 建好同名的目录、读到副本，放在 `~/.cache/kuai/open`（`$XDG_CACHE_HOME`），建的时候只给自己。
pub fn copies_dir() -> PathBuf {
    #[cfg(windows)]
    return std::env::temp_dir().join("kuai-open");
    #[cfg(not(windows))]
    {
        let env = |name| {
            std::env::var_os(name)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        };
        env("XDG_CACHE_HOME")
            .or_else(|| env("HOME").map(|home| home.join(".cache")))
            .unwrap_or_else(std::env::temp_dir)
            .join("kuai")
            .join("open")
    }
}

/// 本机终端里粘贴的图片存在哪（`fr_term` 的 `attach::local_paths`）：和 [`copies_dir`] 一样放在只有
/// 这个用户进得去的地方。Windows 上 `%TEMP%\kuai\paste`；Linux 上 `~/.cache/kuai/paste`，不放大家
/// 共用的 `/tmp`。建好（Linux 上 0700，别人建的改不了权限就报错）再交出去。
pub fn paste_dir() -> std::io::Result<PathBuf> {
    #[cfg(windows)]
    let dir = std::env::temp_dir().join("kuai").join("paste");
    #[cfg(not(windows))]
    let dir = copies_dir().with_file_name("paste");
    private_dir(&dir, true)?;
    Ok(dir)
}

/// 本机文件的修改时间。
pub fn modified(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

/// 下载副本的子目录编号：整个进程一个计数。不用标签的编号，那是每个仓库页各自从头数的，两个
/// 仓库页会撞上，关一个标签就删了另一个仓库的副本。
static NEXT_COPY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// 新下载的一份副本放进哪个目录：[`copies_dir`] 下每次一个。文件名和主机上的一样（换掉本机不能用
/// 的字符，见 [`local_file_name`]），默认程序的标题栏里看得出是哪个文件。
///
/// 每份的子目录当场独占地建好（Linux 上只给自己，0700）：已经有了（别的程序先建好的、上次同一个
/// 进程号留下的）就换一个编号，下载不会写进别人建的目录里。建不了时把路径照样交出去，下载那边报错。
pub fn new_copy_dir() -> PathBuf {
    sweep_old_copies();
    let root = copies_dir();
    let _ = private_dir(&root, true);
    loop {
        let number = NEXT_COPY.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = root.join(format!("{}-{number}", std::process::id()));
        match private_dir(&dir, false) {
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            _ => return dir,
        }
    }
}

/// 建一个只给自己的目录（Linux 上 0700）。`all` 为真时缺的上几层一起建、已经有了也算成（并改成
/// 0700）；为假时只建这一层，已经有了算出错。
fn private_dir(dir: &Path, all: bool) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
        std::fs::DirBuilder::new()
            .recursive(all)
            .mode(0o700)
            .create(dir)?;
        if all {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    match all {
        true => std::fs::create_dir_all(dir),
        false => std::fs::create_dir(dir),
    }
}

/// 清掉以前留下的副本：Kuai 没关标签页就退出时，副本留在临时目录里。别的进程的、七天没动过的删掉
/// （本进程的还开着）。每个进程只清一次。
fn sweep_old_copies() {
    static SWEPT: std::sync::Once = std::sync::Once::new();
    SWEPT.call_once(|| {
        let mine = format!("{}-", std::process::id());
        let Ok(entries) = std::fs::read_dir(copies_dir()) else {
            return;
        };
        let week = Duration::from_secs(7 * 24 * 3600);
        for entry in entries.flatten() {
            let old = modified(&entry.path())
                .and_then(|time| time.elapsed().ok())
                .is_some_and(|age| age > week);
            if old && !entry.file_name().to_string_lossy().starts_with(&mine) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    });
}

/// 主机上的文件名变成本机能用的文件名。主机多半是 Linux，文件名里可以有 `\`、`:`、`*` 这些，
/// 原样拼到本机路径上会落到下载目录外面（`..\`、`C:\…`），或者建不出来；保留的设备名（CON、
/// NUL、COM1……）前面加 `_`，结尾的点和空格去掉（Windows 会自己去掉，那就不是同一个文件了）。
pub fn local_file_name(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    while out.ends_with(['.', ' ']) {
        out.pop();
    }
    if out.is_empty() {
        return "file".into();
    }
    let stem = out
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let numbered = |prefix: &str| {
        stem.strip_prefix(prefix)
            .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit() && n != "0")
    };
    if ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) || numbered("COM") || numbered("LPT") {
        out.insert(0, '_');
    }
    out
}

/// 两次看到的是不是同一版：有没有、大小、修改时间都一样；两次都算过内容的，内容也一样。
pub fn same_version(a: &FsStat, b: &FsStat) -> bool {
    let read = a.sum != 0 && b.sum != 0;
    (a.exists, a.size, a.mtime) == (b.exists, b.size, b.mtime) && (!read || a.sum == b.sum)
}

#[cfg(test)]
mod tests {
    use super::private_dir;

    #[test]
    fn 只给自己的目录_缺的上层一起建_已经有了也算成() {
        let root = std::env::temp_dir().join(format!("kuai-private-dir-{}", std::process::id()));
        let dir = root.join("a").join("b");
        private_dir(&dir, true).unwrap();
        private_dir(&dir, true).unwrap();
        assert!(dir.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&dir).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        assert!(
            private_dir(&dir, false).is_err(),
            "只建这一层时已经有了算出错"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
