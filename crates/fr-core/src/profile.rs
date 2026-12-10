//! 开发版和正式版各用各的一套，互不碰。
//!
//! 正式版是 CI 发版时编的（编译时 `KUAI_RELEASE=1`），本机编的都是开发版，拷到哪里都还是开发版。
//! 开发版按源码所在的工作树起名（在 `kuai-feature` 里编的叫 `kuai-feature`），不同工作树的测试
//! 也互不干扰：
//!
//! - 设置文件 `<配置目录>/kuai-dev/<名字>/settings.json`（Windows 的配置目录是 `%APPDATA%`），本机
//!   kuaid 的主目录是它旁边的 `kuaid-home`（同测试实例，见 fr-app 的 `isolate_test_instance`）；
//! - 主机上的 kuaid 装在 `~/.kuai-dev/<名字>/.kuai`（见 kuaid 的 `dial::boot`），不碰主机上在用的常驻进程；
//!   装在某个 `.kuai` 下面的 kuaid 以它上一级为主目录；
//! - Windows 凭据的前缀、开机时启动的键、通知中心的那一栏另起；不检查更新（见 fr-app 的 `update`）。
//!
//! 运行时 `FR_PROFILE=release` 让开发版用正式版那一套；`FR_PROFILE=<名字>` 换一个开发版的名字。
//! 已经设了的 `FR_SETTINGS`、`FR_KUAID_HOME` 等照旧算数。

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::OnceLock;

/// 这次运行用的是哪一套。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Profile {
    Release,
    /// 开发版，带名字（只有字母、数字和 `.`、`-`、`_`，能直接写进 shell 和 cmd 的命令里）
    Dev(String),
}

/// 谁在用：Kuai 的窗口程序，还是 kuaid（含命令行 `kuai`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    App,
    Kuaid,
}

/// 编译时定的：CI 发版时设 `KUAI_RELEASE=1`。
pub fn release_build() -> bool {
    option_env!("KUAI_RELEASE") == Some("1")
}

/// 这次运行用的那一套。
pub fn current() -> &'static Profile {
    static CURRENT: OnceLock<Profile> = OnceLock::new();
    CURRENT.get_or_init(|| {
        let var = std::env::var("FR_PROFILE").ok();
        resolve(var.as_deref(), release_build(), env!("KUAI_WORKTREE"))
    })
}

/// 开发版的名字；正式版是 None。
pub fn dev_name() -> Option<&'static str> {
    match current() {
        Profile::Release => None,
        Profile::Dev(name) => Some(name),
    }
}

pub fn is_dev() -> bool {
    dev_name().is_some()
}

fn resolve(var: Option<&str>, release: bool, worktree: &str) -> Profile {
    match var.map(str::trim).filter(|var| !var.is_empty()) {
        Some("release") => Profile::Release,
        Some(name) => Profile::Dev(sanitize(name)),
        None if release => Profile::Release,
        None => Profile::Dev(sanitize(worktree)),
    }
}

/// 只留字母、数字和 `.`、`-`、`_`，别的换成 `-`，最多 40 个字符；空的叫 `dev`。
fn sanitize(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '-' | '_' => c,
            _ => '-',
        })
        .take(40)
        .collect();
    let clean = clean.trim_matches(|c| c == '.' || c == '-').to_string();
    if clean.is_empty() {
        "dev".to_string()
    } else {
        clean
    }
}

/// 配置目录：Windows 是 `%APPDATA%`，别的系统是 `$XDG_CONFIG_HOME`，没有就是 `~/.config`。
fn config_dir() -> PathBuf {
    let env = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    if cfg!(windows) {
        return env("APPDATA").unwrap_or_else(|| PathBuf::from("."));
    }
    env("XDG_CONFIG_HOME").unwrap_or_else(|| PathBuf::from(crate::dir::home()).join(".config"))
}

/// 开发版在这台电脑上的目录：设置文件、本机 kuaid 的主目录都在里面。
pub fn dev_dir(name: &str) -> PathBuf {
    config_dir().join("kuai-dev").join(name)
}

/// 开发版的各项默认值（环境变量名和值）。已经设了的不在这里改。
fn defaults(role: Role, name: &str) -> Vec<(&'static str, OsString)> {
    let dir = dev_dir(name);
    let Role::App = role else {
        // kuaid 只认主目录：密码、开机时启动的那一项、命令的入口都跟着它分开（见 kuaid 的
        // `dirs::isolated`）
        let exe = std::env::current_exe().ok();
        let home =
            (exe.as_deref().and_then(installed_home)).unwrap_or_else(|| dir.join("kuaid-home"));
        return vec![("FR_KUAID_HOME", home.into_os_string())];
    };
    let mut out = vec![
        ("FR_SETTINGS", dir.join("settings.json").into_os_string()),
        (
            "FR_SECRETS_PREFIX",
            format!("kuai-dev-{name}:server:").into(),
        ),
    ];
    if cfg!(windows) {
        // 不是 Run 键，系统登录时不会去启动；开机时启动这一项照样能测。本机的 kuaid 由窗口程序启动，
        // 跟着用它的
        out.push((
            "FR_AUTOSTART_KEY",
            format!(r"Software\Kuai-dev\{name}\Run").into(),
        ));
        let kuaid_key = format!(r"Software\Kuai-dev\{name}\KuaidRun");
        out.push(("FR_KUAID_AUTOSTART_KEY", kuaid_key.into()));
        // 通知中心里另起一栏：不改正式版那一栏登记的名字和图标
        out.push(("FR_TOAST_ID", format!("Finmoor.Kuai.Dev.{name}").into()));
    } else {
        let file = dir.join("autostart").join("kuai.desktop");
        out.push(("FR_AUTOSTART_KEY", file.into_os_string()));
    }
    out
}

/// 装在 `<主目录>/.kuai/<版本>/`（或固定入口 `.kuai/bin/`）下的 kuaid：主目录就是那里。主机上装的
/// 开发版（`~/.kuai-dev/<名字>/.kuai/…`）、本机 Kuai 装的，不带 `FR_KUAID_HOME` 手动运行时也接得上
/// 同一个常驻进程。
fn installed_home(exe: &std::path::Path) -> Option<PathBuf> {
    let kuai = exe.parent()?.parent()?;
    match kuai.file_name()? == ".kuai" {
        true => kuai.parent().map(std::path::Path::to_path_buf),
        false => None,
    }
}

/// 开发版：把没设的几个环境变量设成开发版那一套（见模块说明）。正式版什么都不做。
/// 要在启动的头几件事里调，那时还没有别的线程读环境变量。
pub fn apply_env_defaults(role: Role) {
    let Some(name) = dev_name() else {
        return;
    };
    for (key, value) in defaults(role, name) {
        if std::env::var_os(key).is_none_or(|old| old.is_empty()) {
            // SAFETY: 调用方保证这时还没有别的线程
            unsafe { std::env::set_var(key, value) };
        }
    }
}

/// 主机上 kuaid 的主目录（`~/.kuai` 放在它下面），按 sh 的写法：正式版是 `$HOME`。
pub fn remote_home_sh(profile: &Profile) -> String {
    match profile {
        Profile::Release => "$HOME".to_string(),
        Profile::Dev(name) => format!("$HOME/.kuai-dev/{name}"),
    }
}

/// 同 [`remote_home_sh`]，按 Windows 上 `cmd /v:on` 的写法：正式版是 `!USERPROFILE!`。
pub fn remote_home_cmd(profile: &Profile) -> String {
    match profile {
        Profile::Release => "!USERPROFILE!".to_string(),
        Profile::Dev(name) => format!(r"!USERPROFILE!\.kuai-dev\{name}"),
    }
}

/// `kuaid --profile` 打的：`release` 或 `dev:<名字>`。
pub fn describe() -> String {
    match current() {
        Profile::Release => "release".to_string(),
        Profile::Dev(name) => format!("dev:{name}"),
    }
}

/// 窗口标题后面加的那段：正式版是空的。
pub fn suffix() -> String {
    match dev_name() {
        Some(name) => format!(" (dev: {name})"),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 正式版要编译时打标记_运行时可以换() {
        assert_eq!(resolve(None, true, "kuai"), Profile::Release);
        assert_eq!(
            resolve(None, false, "kuai-feature"),
            Profile::Dev("kuai-feature".into())
        );
        assert_eq!(resolve(Some("release"), false, "x"), Profile::Release);
        assert_eq!(
            resolve(Some(" demo "), true, "x"),
            Profile::Dev("demo".into())
        );
        assert_eq!(resolve(Some(""), false, "x"), Profile::Dev("x".into()));
    }

    #[test]
    fn 名字只留能写进命令的字符() {
        assert_eq!(sanitize("kuai work&(1)"), "kuai-work--1");
        assert_eq!(sanitize("工作树"), "dev");
        assert_eq!(sanitize(""), "dev");
        assert_eq!(sanitize(&"a".repeat(60)).len(), 40);
    }

    #[test]
    fn 开发版的默认值_两种角色各管各的主目录() {
        let app = defaults(Role::App, "wt");
        let kuaid = defaults(Role::Kuaid, "wt");
        let get = |list: &[(&str, OsString)], key: &str| {
            list.iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| PathBuf::from(v))
        };
        let text = |list: &[(&str, OsString)], key: &str| {
            list.iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.to_string_lossy().into_owned())
        };
        let settings = get(&app, "FR_SETTINGS").unwrap();
        assert!(
            settings.ends_with("kuai-dev/wt/settings.json"),
            "{settings:?}"
        );
        assert!(get(&app, "FR_KUAID_HOME").is_none());
        // 窗口程序替测试实例设的 kuaid 主目录（设置文件旁边的 kuaid-home）和 kuaid 自己的默认值一样
        // （测试程序不在 `.kuai` 下面）
        let home = get(&kuaid, "FR_KUAID_HOME").unwrap();
        assert_eq!(home, settings.parent().unwrap().join("kuaid-home"));
        assert_eq!(kuaid.len(), 1);
        assert_eq!(
            text(&app, "FR_SECRETS_PREFIX").as_deref(),
            Some("kuai-dev-wt:server:")
        );
        let autostart = text(&app, "FR_AUTOSTART_KEY").unwrap();
        assert!(!autostart.contains(r"CurrentVersion\Run"), "{autostart}");
    }

    #[test]
    fn 装在_kuai_下面的_kuaid_主目录就是那里() {
        let home = |path: &str| installed_home(std::path::Path::new(path));
        assert_eq!(
            home("/h/.kuai-dev/wt/.kuai/2.2.0-abc/kuaid"),
            Some(PathBuf::from("/h/.kuai-dev/wt"))
        );
        assert_eq!(
            home("/h/.kuai-dev/wt/.kuai/bin/kuai"),
            Some(PathBuf::from("/h/.kuai-dev/wt"))
        );
        assert_eq!(home("/src/wt/target/debug/kuaid"), None);
        assert_eq!(home("kuaid"), None);
    }

    #[test]
    fn 主机上的主目录() {
        assert_eq!(remote_home_sh(&Profile::Release), "$HOME");
        assert_eq!(remote_home_cmd(&Profile::Release), "!USERPROFILE!");
        let dev = Profile::Dev("wt".into());
        assert_eq!(remote_home_sh(&dev), "$HOME/.kuai-dev/wt");
        assert_eq!(remote_home_cmd(&dev), r"!USERPROFILE!\.kuai-dev\wt");
    }
}
