//! 终端默认开哪个 shell、能选哪些（`term.shells`）。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use fr_core::shell::{self, Installed, Shells};

use crate::sync::LockExt as _;

/// 设置里给 Windows 主机选的 shell（编号）；空的是自动
static CHOSEN: Mutex<String> = Mutex::new(String::new());

/// 设置里选了 `id`，读到状态文件时都来。
pub fn choose_shell(id: &str) {
    let mut chosen = CHOSEN.locked();
    if *chosen != id {
        *chosen = id.to_string();
    }
}

/// 设置里选的那个，程序和参数；没选、这台没装的是 None，照自动的来。
#[cfg(windows)]
pub(super) fn chosen_shell() -> Option<Vec<String>> {
    let id = CHOSEN.locked().clone();
    let shell = (find_all(None).into_iter()).find(|one| !id.is_empty() && one.id == id)?;
    let program = shell.program.to_string_lossy().into_owned();
    Some(std::iter::once(program).chain(shell.args).collect())
}

/// 设置里选的那个这台没装：它叫什么。
#[cfg(windows)]
pub fn lacking_shell() -> Option<String> {
    let id = CHOSEN.locked().clone();
    let name = shell::windows_name(&id)?;
    (!find_all(None).iter().any(|one| one.id == id)).then(|| name.to_string())
}

/// 照起插件用的 PATH 找：常驻进程自己的可能是登录以前的。
fn find_all(login: Option<&Path>) -> Vec<Installed> {
    let path = crate::native::search_path()
        .or_else(|| std::env::var("PATH").ok())
        .unwrap_or_default();
    shell::installed("", |name| crate::native::find_in(&path, name), login)
}

/// 没点名时开的 shell（程序）：Linux 上是登录 shell，Windows 上是设置里选的，没选见 [`super::hosted::default_shell`]。
pub fn default_shell() -> String {
    #[cfg(windows)]
    return (super::hosted::default_shell().into_iter().next()).unwrap_or_default();
    #[cfg(not(windows))]
    super::pty::login_shell()
}

/// 这台主机上能选的 shell。
pub fn installed_shells() -> Shells {
    let default = PathBuf::from(default_shell());
    let login = (cfg!(unix)).then_some(default.as_path());
    let shells = find_all(login.filter(|path| path.is_file()));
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
