//! `programs.status`（见 [`fr_core::programs`]）：像在终端里那样运行各家的 `--version` 和登录状态
//! 命令（登录、账号见 [`crate::homes`]），到 npm 上查最新的版本。几家一起问，读到的存 [`KEPT`]。

use crate::launch_env::Output;
use crate::sync::LockExt as _;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::program::{Bare, Program};
use fr_core::programs::{Home, Login, Programs, State, listed, version_in};

/// 读到的存多久
const KEPT: Duration = Duration::from_secs(60);
/// 一条命令最多等多久
const WAIT: Duration = Duration::from_secs(20);
/// `npm view` 最多等多久（要上网）
const NPM_WAIT: Duration = Duration::from_secs(30);
/// 丢掉输出的文件
const NULL: &str = match cfg!(windows) {
    true => "NUL",
    false => "/dev/null",
};

/// 换空的配置目录问失败、照原样问过以后，多久再从头试
const AGAIN: Duration = Duration::from_secs(3600);

/// 换空的配置目录问失败的（程序的那个词）：什么时候照原样问的、问成了没有。
static PLAIN: Mutex<Option<HashMap<String, (Instant, bool)>>> = Mutex::new(None);

/// 问程序一句就完（额度、模型、登录状态）：运行预设的命令 `command` 里的那个程序，后面跟 `args`
/// （[`crate::launch_env::run`]）。不写日志（[`quiet_args`]），程序表填了 [`Bare`] 的不加载 MCP。
///
/// agy 没有不加载 MCP 的开关，照平时的配置每问一次就把配的、插件带的 MCP 服务全起一遍，问完一起结束：
/// 慢一倍，MCP 顺手拉起的后台服务也跟着没了，别的会话正用着就断线（几分钟问一次额度，反复如此）。
pub(crate) fn ask(program: Program, command: &str, args: &str, wait: Duration) -> Result<Output> {
    ask_in(program, command, args, wait, &own_dir(program))
}

/// 问话时给程序用的空的配置目录。
pub(crate) fn own_dir(program: Program) -> std::path::PathBuf {
    crate::dirs::kuai_root().join("run").join(program.id)
}

/// 换到空的配置目录 `own` 问。没成的照原样再问一次：旧版不认这个参数（退出码 2），或者登录存在别处。
/// 照原样问成了的，[`AGAIN`] 内都照原样；也没成的（没登录、没网）这段时间内不再照原样问。
fn ask_in(
    program: Program,
    command: &str,
    args: &str,
    wait: Duration,
    own: &Path,
) -> Result<Output> {
    let args = quiet_args(program, args);
    let plain = || crate::launch_env::run(command, &args, wait);
    let Some(bare) = program.setup.bare.as_ref() else {
        return plain();
    };
    let word = fr_core::task::program_word(command).unwrap_or_default();
    let known = (PLAIN.locked().as_ref())
        .and_then(|asked| asked.get(word))
        .filter(|(at, _)| at.elapsed() < AGAIN)
        .map(|(_, worked)| *worked);
    if known == Some(true) {
        return plain();
    }
    let home = crate::launch_env::Env::for_command(command).home();
    let Ok(flags) = bare_args(bare, &home, own) else {
        return plain();
    };
    let out = crate::launch_env::run(command, &format!("{flags} {args}"), wait)?;
    // 换登录令牌时写成了真文件的，换回链接：不留副本
    let _ = link_login(&home.join(bare.home), own, bare);
    if out.code == Some(0) || known == Some(false) {
        return Ok(out);
    }
    let old = out.code == Some(2);
    let out = plain()?;
    let worked = old || out.code == Some(0);
    (PLAIN.locked().get_or_insert_default()).insert(word.to_string(), (Instant::now(), worked));
    Ok(out)
}

/// 换到空的配置目录 `own` 要加的参数。设置用平时的那份；登录在系统的凭据库里，存成文件的链过来。
fn bare_args(bare: &Bare, home: &Path, own: &Path) -> std::io::Result<String> {
    let real = home.join(bare.home);
    link_login(&real, own, bare)?;
    let mut args = format!("{} {}", bare.dir, path_word(own));
    let settings = real.join(bare.settings_file);
    if settings.is_file() {
        args = format!("{args} {} {}", bare.settings, path_word(&settings));
    }
    Ok(args)
}

/// 把平时的配置目录 `real` 里存登录的文件链到 `own` 里（没有的去掉）。先链成别的名字再换过去：同时在问的
/// 那个一直读得到。Windows 上建符号链接要管理员或开发者模式，不链（登录一般在凭据管理器里）。
fn link_login(real: &Path, own: &Path, bare: &Bare) -> std::io::Result<()> {
    (bare.login_files.iter()).try_for_each(|file| link(&real.join(file), own.join(file)))
}

fn link(real: &Path, link: PathBuf) -> std::io::Result<()> {
    std::fs::create_dir_all(link.parent().unwrap_or(&link))?;
    #[cfg(unix)]
    if real.is_file() {
        let fresh = link.with_extension(format!("{:?}", std::thread::current().id()));
        let _ = std::fs::remove_file(&fresh);
        std::os::unix::fs::symlink(real, &fresh)?;
        return std::fs::rename(&fresh, &link);
    }
    let _ = real;
    match std::fs::remove_file(&link) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// 路径写成命令行里的一个词（`launch_env::run` 在 Windows 上交给 cmd，别处交给 sh）。
fn path_word(path: &Path) -> String {
    let path = path.to_string_lossy();
    match cfg!(windows) {
        true => format!("\"{path}\""),
        false => fr_core::git::sh_quote(&path),
    }
}

/// `args` 前面加上不写日志的参数（程序表的 `no_log`）：agy 每运行一次留一个日志、从不清理。查版本、
/// 登录状态、额度、模型都用它。
fn quiet_args(program: Program, args: &str) -> String {
    match program.setup.no_log {
        Some(flag) => format!("{flag} {NULL} {args}"),
        None => args.to_string(),
    }
}

static KEPT_STATUS: Mutex<Option<(Instant, Programs)>> = Mutex::new(None);

/// 预设用的别的配置目录：哪家、哪个目录、哪些预设（名称）。默认目录的不在里面。
type Extra = Vec<(Program, std::path::PathBuf, Vec<String>)>;

/// 这些预设里，没关「显示」的、填了配置目录的：按程序和目录并起来（同一个目录是同一个登录）。和默认
/// 目录是同一个、展开不了的不算。
fn extra_homes(presets: &[fr_core::preset::Preset]) -> Extra {
    let mut extra: Extra = Vec::new();
    for preset in presets {
        if !(preset.shown || !preset.places.is_empty()) {
            continue;
        }
        let Some(program) = preset.program() else {
            continue;
        };
        let Some(dir) = (preset.home_env()).and_then(|(_, home)| crate::homes::resolve(home))
        else {
            continue;
        };
        if crate::homes::default_dir(program).is_some_and(|default| default == dir) {
            continue;
        }
        match (extra.iter_mut()).find(|(other, at, _)| *other == program && *at == dir) {
            Some((_, _, names)) => names.push(preset.name.clone()),
            None => extra.push((program, dir, vec![preset.name.clone()])),
        }
    }
    extra
}

/// 列出的几家（[`listed`]，加上插件带来的程序：只查版本）的情况，带上 `presets` 用的别的配置目录各自的
/// 登录状态；`refresh` 时不用存着的。
pub fn status(refresh: bool, presets: &[fr_core::preset::Preset]) -> Programs {
    let extra = extra_homes(presets);
    let programs: Vec<Program> = listed().chain(crate::native::hosted_programs()).collect();
    let wanted = |kept: &Programs| {
        // 存着的那份问的是不是这几家（插件带来的程序跟着插件变）
        if !(kept.items.iter().map(|state| state.program)).eq(programs.iter().copied()) {
            return false;
        }
        // 存着的那份问的是不是这些目录（预设改了就不是了）
        let had: Vec<(Program, &str)> = (kept.items.iter())
            .flat_map(|state| {
                state
                    .homes
                    .iter()
                    .map(|home| (state.program, home.dir.as_str()))
            })
            .collect();
        let now: Vec<(Program, String)> = (extra.iter())
            .map(|(program, dir, _)| (*program, crate::homes::shown(dir)))
            .collect();
        had.len() == now.len()
            && now
                .iter()
                .all(|(program, dir)| had.contains(&(*program, dir.as_str())))
    };
    if !refresh
        && let Some((at, kept)) = KEPT_STATUS.locked().as_ref()
        && at.elapsed() < KEPT
        && wanted(kept)
    {
        let mut kept = kept.clone();
        name_homes(&mut kept, &extra);
        return kept;
    }
    let probes: Vec<_> = (programs.iter().copied())
        .map(|program| {
            let dirs: Vec<std::path::PathBuf> = (extra.iter())
                .filter(|(other, _, _)| *other == program)
                .map(|(_, dir, _)| dir.clone())
                .collect();
            std::thread::spawn(move || probe(program, dirs, refresh))
        })
        .collect();
    let node = std::thread::spawn(|| {
        (run("node", "--version", WAIT))
            .map(|out| version_in(&out.text))
            .unwrap_or_default()
    });
    let items = (probes.into_iter())
        .filter_map(|probe| probe.join().ok())
        .collect();
    let mut programs = Programs {
        node: node.join().unwrap_or_default(),
        items,
    };
    *KEPT_STATUS.locked() = Some((Instant::now(), programs.clone()));
    name_homes(&mut programs, &extra);
    programs
}

/// 各个配置目录写上用它的预设（预设改了名不用重新问）。
fn name_homes(programs: &mut Programs, extra: &Extra) {
    for state in &mut programs.items {
        for home in &mut state.homes {
            home.presets = (extra.iter())
                .find(|(program, dir, _)| {
                    *program == state.program && crate::homes::shown(dir) == home.dir
                })
                .map(|(_, _, names)| names.clone())
                .unwrap_or_default();
        }
    }
}

fn probe(program: Program, dirs: Vec<std::path::PathBuf>, refresh: bool) -> State {
    let version = (run(program.bin(), &quiet_args(program, "--version"), WAIT))
        .filter(|out| out.code == Some(0))
        .map(|out| version_in(&out.text))
        .unwrap_or_default();
    if version.is_empty() {
        return State {
            program,
            ..State::default()
        };
    }
    let latest = std::thread::spawn(move || {
        let package = program.setup.npm?;
        let out = run("npm", &format!("view {package} version"), NPM_WAIT)?;
        (out.code == Some(0)).then(|| version_in(&out.text))
    });
    // 别的配置目录和默认的一起问；目录还不在的不问（程序会把它建出来），算没登录
    let homes: Vec<_> = (dirs.into_iter())
        .map(|dir| {
            std::thread::spawn(move || {
                let exists = dir.is_dir();
                let found = match exists {
                    true => crate::homes::account(program, Some(&dir), refresh),
                    false => crate::homes::Account {
                        login: Login::No,
                        ..Default::default()
                    },
                };
                Home {
                    dir: crate::homes::shown(&dir),
                    default: false,
                    exists,
                    login: found.login,
                    account: found.account,
                    plan: found.plan,
                    presets: Vec::new(),
                }
            })
        })
        .collect();
    // 这一份自己存 [`KEPT`]，问登录不再用另一处存着的
    let found = crate::homes::account(program, None, true);
    State {
        program,
        version,
        latest: latest.join().ok().flatten().unwrap_or_default(),
        login: found.login,
        account: found.account,
        plan: found.plan,
        homes: (homes.into_iter())
            .filter_map(|thread| thread.join().ok())
            .collect(),
    }
}

/// 运行完的：退出码和输出（标准输出接着标准错误的最后一点）。
struct Ran {
    code: Option<i32>,
    text: String,
}

fn run(program: &str, args: &str, wait: Duration) -> Option<Ran> {
    let out = crate::launch_env::run(program, args, wait).ok()?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.stderr.trim().is_empty() {
        text.push('\n');
        text.push_str(&out.stderr);
    }
    Some(Ran {
        code: out.code,
        text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 预设用的别的配置目录_同一个目录并成一项_关着的和默认的不算() {
        let preset = |name: &str, command: &str, home: &str, shown: bool| {
            let mut preset = fr_core::preset::builtin_of("claude").unwrap();
            (preset.id, preset.name) = (format!("custom-{name}"), name.to_string());
            (preset.command, preset.home, preset.shown) = (command.into(), home.into(), shown);
            preset
        };
        let home = std::path::PathBuf::from(fr_core::dir::home());
        let mut wrapped = preset("包装", "claude-work", "~/.claude-kuai-test/", true);
        wrapped.program = "claude".into();
        let extra = extra_homes(&[
            preset("主号", "claude", "", true),
            preset("副号", "claude", "~/.claude-kuai-test", true),
            wrapped,
            preset("关着的", "claude", "~/.claude-x", false),
            preset("团队", "codex", "~/.codex-team", true),
            preset("别的命令", "npm run dev", "~/.claude-y", true),
            preset("展开不了", "claude", "$OTHER/x", true),
        ]);
        let got: Vec<(&str, &std::path::Path, Vec<&str>)> = (extra.iter())
            .map(|(program, dir, names)| {
                let names = names.iter().map(String::as_str).collect();
                (program.id, dir.as_path(), names)
            })
            .collect();
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[0].0, "claude");
        assert_eq!(got[0].2, ["副号", "包装"]);
        assert!(got[0].1.starts_with(&home));
        assert_eq!((got[1].0, got[1].2.as_slice()), ("codex", &["团队"][..]));
    }

    fn agy() -> Program {
        Program::with_args("agy").unwrap()
    }

    /// 替身 agy：带着 `--gemini_dir` 时退出码是 `bare`，没带时是 `plain`；每次的参数记一行。
    struct Stub {
        dir: std::path::PathBuf,
    }

    impl Stub {
        fn new(name: &str, bare: i32, plain: i32) -> Stub {
            let dir = std::env::temp_dir().join(format!("kuai-ask-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let log = dir.join("log").display().to_string();
            let stub = Stub { dir };
            let script = match cfg!(windows) {
                true => format!(
                    "@echo off\r\n>>\"{log}\" echo %*\r\necho %* | findstr /c:\"--gemini_dir\" >nul && \
                     exit /b {bare}\r\necho {{}}\r\nexit /b {plain}\r\n"
                ),
                false => format!(
                    "#!/bin/sh\necho \"$*\" >> '{log}'\ncase \"$*\" in *--gemini_dir*) exit {bare};; \
                     esac\necho '{{}}'\nexit {plain}\n"
                ),
            };
            std::fs::write(stub.exe(), script).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let mode = std::fs::Permissions::from_mode(0o755);
                std::fs::set_permissions(stub.exe(), mode).unwrap();
            }
            stub
        }

        fn exe(&self) -> std::path::PathBuf {
            self.dir.join(match cfg!(windows) {
                true => "agy.cmd",
                false => "agy",
            })
        }

        /// 问一次额度：退出码，这次运行了几回、各带没带空的配置目录。
        fn ask(&self) -> (Option<i32>, Vec<bool>) {
            let log = self.dir.join("log");
            let _ = std::fs::remove_file(&log);
            let command = self.exe().display().to_string();
            let own = self.dir.join("own");
            let wait = Duration::from_secs(30);
            let out = ask_in(agy(), &command, "usage --json", wait, &own).unwrap();
            let ran = std::fs::read_to_string(&log).unwrap();
            assert!(ran.lines().all(|line| line.contains("--log-file")), "{ran}");
            let bare = |line: &str| line.contains("--gemini_dir");
            (out.code, ran.lines().map(bare).collect())
        }
    }

    impl Drop for Stub {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn 问_agy_给空的配置目录_问不成照原样再问() {
        // 问得成：只问一次，带着空的配置目录
        let good = Stub::new("good", 0, 0);
        assert_eq!(good.ask(), (Some(0), vec![true]));
        assert_eq!(good.ask(), (Some(0), vec![true]));
        // 旧版不认这个参数、登录存在别处：照原样问成了，之后不再试
        for (name, code) in [("old", 2), ("login", 1)] {
            let stub = Stub::new(name, code, 0);
            assert_eq!(stub.ask(), (Some(0), vec![true, false]), "{name}");
            assert_eq!(stub.ask(), (Some(0), vec![false]), "{name}");
        }
        // 没登录：两种都不成，之后不再照原样问（那样每次都把 MCP 带起来）
        let out = Stub::new("out", 1, 1);
        assert_eq!(out.ask(), (Some(1), vec![true, false]));
        assert_eq!(out.ask(), (Some(1), vec![true]));
        // 别的程序照旧
        let command = good.exe().display().to_string();
        let claude = Program::with_args("claude").unwrap();
        let own = good.dir.join("own");
        let _ = std::fs::remove_file(good.dir.join("log"));
        ask_in(claude, &command, "x", Duration::from_secs(30), &own).unwrap();
        let ran = std::fs::read_to_string(good.dir.join("log")).unwrap();
        assert_eq!(ran.trim(), "x");
    }

    #[test]
    fn 空的配置目录_设置用平时的_登录链过来() {
        let dir = std::env::temp_dir().join(format!("kuai bare {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let agy = agy();
        let bare = agy.setup.bare.as_ref().unwrap();
        let (home, own) = (dir.join("home"), dir.join("own"));
        let real = home.join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&real).unwrap();

        // 没有设置文件的不写；路径里有空格也是一个词
        let args = bare_args(bare, &home, &own).unwrap();
        assert_eq!(args, format!("--gemini_dir {}", path_word(&own)));
        assert!(args.ends_with(['"', '\'']), "{args}");
        std::fs::write(real.join("settings.json"), "{}").unwrap();
        let args = bare_args(bare, &home, &own).unwrap();
        assert!(args.contains(" --settings "), "{args}");
        assert!(args.contains("settings.json"), "{args}");

        #[cfg(unix)]
        for file in bare.login_files {
            let real = home.join(bare.home);
            let (login, link) = (real.join(file), own.join(file));
            assert!(!link.exists());
            std::fs::write(&login, "一").unwrap();
            bare_args(bare, &home, &own).unwrap();
            assert_eq!(std::fs::read_link(&link).unwrap(), login);
            // 被换成了真文件的，换回链接；平时那份不动
            std::fs::remove_file(&link).unwrap();
            std::fs::write(&link, "二").unwrap();
            link_login(&real, &own, bare).unwrap();
            assert_eq!(std::fs::read_to_string(&link).unwrap(), "一");
            // 退出登录的，链接跟着去掉
            std::fs::remove_file(&login).unwrap();
            link_login(&real, &own, bare).unwrap();
            assert!(std::fs::symlink_metadata(&link).is_err());
            assert_eq!(
                std::fs::read_dir(link.parent().unwrap()).unwrap().count(),
                0
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
