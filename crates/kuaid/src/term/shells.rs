//! 终端默认开哪个 shell、能选哪些（`term.shells`）。

use std::path::{Path, PathBuf};

use fr_core::shell::{self, Shells};

/// 没点名时开的 shell（程序）：Linux 上是登录 shell，Windows 上见 [`super::hosted::default_shell`]。
pub fn default_shell() -> String {
    #[cfg(windows)]
    return (super::hosted::default_shell().into_iter().next()).unwrap_or_default();
    #[cfg(not(windows))]
    super::pty::login_shell()
}

/// 这台主机上能选的 shell。照起插件用的 PATH 找：常驻进程自己的可能是登录以前的。
pub fn installed_shells() -> Shells {
    let path = crate::native::search_path()
        .or_else(|| std::env::var("PATH").ok())
        .unwrap_or_default();
    let default = PathBuf::from(default_shell());
    let login = (cfg!(unix)).then_some(default.as_path());
    let find = |name: &str| crate::native::find_in(&path, name);
    let shells = shell::installed("", find, login.filter(|path| path.is_file()));
    let same = |path: &Path| match cfg!(windows) {
        true => path.as_os_str().eq_ignore_ascii_case(&default),
        false => path == default,
    };
    let default = shells.iter().find(|one| same(&one.program));
    Shells {
        default: default.map(|one| one.id.clone()).unwrap_or_default(),
        shells,
    }
}
