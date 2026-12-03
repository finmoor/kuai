//! Windows 上用哪个 PowerShell 7。
//!
//! 商店版装在 `WindowsApps` 里（PATH 上是 `%LOCALAPPDATA%\Microsoft\WindowsApps` 里的应用执行别名），
//! 任务管理器把它的进程归成一项，结束这一项所有终端都没了。同时装了别的（MSI、zip、winget）时用别的，
//! 只有商店版照旧用它。

use std::path::{Path, PathBuf};

/// 是不是商店版：路径里有 `WindowsApps` 这一段（两种斜杠都认，大小写不论）。
pub fn is_store(path: &Path) -> bool {
    path.to_string_lossy()
        .split(['\\', '/'])
        .any(|part| part.eq_ignore_ascii_case("WindowsApps"))
}

/// 从找到的几个里挑：先挑不是商店版的，都是商店版才用商店版；同一类里按给的先后。
pub fn prefer_desktop(found: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    let mut store = None;
    for path in found {
        if !is_store(&path) {
            return Some(path);
        }
        store.get_or_insert(path);
    }
    store
}

/// 这台电脑上的 `pwsh.exe`：PATH 里的各个，加上 MSI 默认装的位置，按 [`prefer_desktop`] 挑。
pub fn find() -> Option<PathBuf> {
    let mut found = Vec::new();
    if let Some(paths) = std::env::var_os("PATH") {
        found.extend(std::env::split_paths(&paths).map(|dir| dir.join("pwsh.exe")));
    }
    if let Some(programs) = std::env::var_os("ProgramFiles") {
        found.push(PathBuf::from(programs).join(r"PowerShell\7\pwsh.exe"));
    }
    prefer_desktop(found.into_iter().filter(|path| path.is_file()))
}

#[cfg(test)]
mod tests {
    use super::{is_store, prefer_desktop};
    use std::path::{Path, PathBuf};

    const STORE: &str = r"C:\Users\u\AppData\Local\Microsoft\WindowsApps\pwsh.exe";
    const PACKAGE: &str =
        r"C:\Program Files\WindowsApps\Microsoft.PowerShell_7.5.4.0_x64__8wekyb3d8bbwe\pwsh.exe";
    const MSI: &str = r"C:\Program Files\PowerShell\7\pwsh.exe";

    #[test]
    fn 认得商店版() {
        assert!(is_store(Path::new(STORE)));
        assert!(is_store(Path::new(PACKAGE)));
        assert!(is_store(Path::new(
            r"c:\users\u\appdata\local\microsoft\windowsapps\pwsh.exe"
        )));
        assert!(!is_store(Path::new(MSI)));
        assert!(!is_store(Path::new(
            r"D:\tools\MyWindowsAppsBackup\pwsh.exe"
        )));
    }

    #[test]
    fn 同时装了非商店版时用非商店版_只有商店版照旧() {
        let paths = |list: &[&str]| list.iter().map(PathBuf::from).collect::<Vec<_>>();
        assert_eq!(
            prefer_desktop(paths(&[STORE, MSI])),
            Some(PathBuf::from(MSI))
        );
        assert_eq!(
            prefer_desktop(paths(&[STORE, PACKAGE])),
            Some(PathBuf::from(STORE))
        );
        assert_eq!(
            prefer_desktop(paths(&[MSI, r"D:\pwsh\pwsh.exe"])),
            Some(PathBuf::from(MSI))
        );
        assert_eq!(prefer_desktop(Vec::new()), None);
    }
}
