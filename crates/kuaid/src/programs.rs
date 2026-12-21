//! `programs.status`（见 [`fr_core::programs`]）：像在终端里那样运行各家的 `--version` 和登录状态
//! 命令（登录、账号见 [`crate::homes`]），到 npm 上查最新的版本。几家一起问，读到的存 [`KEPT`]。

use crate::sync::LockExt as _;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use fr_core::program::Program;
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

/// `args` 前面加上不写日志的参数（程序表的 `no_log`）：agy 每运行一次留一个日志、从不清理。查版本、
/// 登录状态、额度、模型都用它。
pub(crate) fn quiet_args(program: Program, args: &str) -> String {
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
}
