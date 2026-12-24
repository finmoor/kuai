//! 常驻进程的日志（`~/.kuai/run/kuaid.log`）：标准错误接着它。写到一定大小就换一份，免得一直写把盘写满。

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// 写到这么大就换一份
const FULL: u64 = 8 << 20;

static FILE: OnceLock<PathBuf> = OnceLock::new();
/// 现在这份大约多大
static SIZE: AtomicU64 = AtomicU64::new(0);

/// 写一行：`[秒] 文字`。
pub fn log(text: &str) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    eprintln!("[{secs}] {text}");
    let more = text.len() as u64 + 16;
    let before = SIZE.fetch_add(more, Ordering::Relaxed);
    // 正好写过线的那一行去换，别的线程不跟着换
    if before <= FULL
        && before + more > FULL
        && let Some(file) = FILE.get()
    {
        turn(file);
        SIZE.store(0, Ordering::Relaxed);
    }
}

/// 常驻进程起来时说一声日志是哪个文件：从这时起看着它。
pub fn keep(file: PathBuf) {
    // 升级前的版本开的那份不一定是写在末尾的，清空以后会从中间接着写
    #[cfg(unix)]
    // SAFETY: 只改标准错误的标志
    unsafe {
        let flags = libc::fcntl(libc::STDERR_FILENO, libc::F_GETFL);
        if flags >= 0 {
            libc::fcntl(libc::STDERR_FILENO, libc::F_SETFL, flags | libc::O_APPEND);
        }
    }
    let size = std::fs::metadata(&file).map_or(0, |meta| meta.len());
    SIZE.store(size.min(FULL), Ordering::Relaxed);
    let _ = FILE.set(file);
}

/// 换一份：旧的留在旁边（`kuaid.log.1`，只留一份），原来那个清空接着写。标准错误连着它，不能换成别的文件。
pub fn turn(file: &Path) {
    let _ = std::fs::copy(file, file.with_extension("log.1"));
    if let Ok(file) = std::fs::OpenOptions::new().write(true).open(file) {
        let _ = file.set_len(0);
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;
    use crate::files::tests::TempDir;

    #[test]
    fn 换一份_旧的留在旁边_开着的接着写在新的里() {
        let dir = TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let path = dir.0.join("kuaid.log");
        let open = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path);
        let mut open = open.unwrap();
        writeln!(open, "旧的").unwrap();
        turn(&path);
        writeln!(open, "新的").unwrap();
        let read = |path: &Path| std::fs::read_to_string(path).unwrap();
        assert_eq!(read(&path), "新的\n");
        assert_eq!(read(&dir.0.join("kuaid.log.1")), "旧的\n");
    }
}
