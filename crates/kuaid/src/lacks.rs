//! 这台上用不了的几条、缺什么（[`fr_core::lack`]）：写进名单里自己那份（`replica` 的 `touch_me`），这台的菜单里不列，别的主机
//! 照它写明。看一遍只查几个文件在不在，不运行程序。

use std::path::Path;

use fr_core::lack::{Lack, Lacks, Why};
use fr_core::ledger::{self, PRESET};
use fr_core::preset::{self, Preset};
use fr_core::program::Program;

use crate::conn::Shared;

/// 现在缺的；PATH 还没读准（登录 shell 没答）的是 None，照上次说的。
pub fn look(shared: &Shared) -> Option<Lacks> {
    let path = crate::launch_env::sure_path()?;
    let mut lacks = Lacks::new();
    let store = shared.workspaces.get();
    // 默认开 WSL 的：程序在那里面，照这台的 PATH 查不准
    if !(cfg!(windows) && in_wsl(&crate::term::default_shell())) {
        for preset in preset::kept(&store) {
            if let Some(lack) = of_preset(&preset, &path) {
                lacks.insert(ledger::key(PRESET, &preset.id), lack);
            }
        }
    }
    for (name, lack) in shared.native.plugins().lacks(&path) {
        lacks.insert(ledger::key(ledger::PLUGIN, &name), lack);
    }
    for (id, lack) in crate::mcp::hub()
        .into_iter()
        .flat_map(|hub| hub.lacks(&path))
    {
        lacks.insert(ledger::key(ledger::MCP, &id), lack);
    }
    #[cfg(windows)]
    if let Some(name) = crate::term::lacking_shell() {
        let key = ledger::key(ledger::LOOK, fr_core::look::Part::Terminal.id());
        lacks.insert(key, Lack::new(Why::Program, name));
    }
    Some(lacks)
}

fn in_wsl(shell: &str) -> bool {
    fr_core::uses::program(shell).eq_ignore_ascii_case("wsl")
}

/// 只看内置的、命令就是程序自己的名字的：包装脚本、别名查不准。在运行环境里运行的程序不在这台上，不看。
fn of_preset(preset: &Preset, path: &str) -> Option<Lack> {
    if preset.runner.is_some() {
        return None;
    }
    let program = preset.program()?;
    let command = preset.run();
    let word = fr_core::task::program_word(&command)?.trim_matches(['"', '\'']);
    let plain = |bin: &&str| fr_core::uses::program(word).eq_ignore_ascii_case(bin);
    if !(preset.builtin() || program.bins.iter().any(|bin| plain(bin))) {
        return None;
    }
    if !installed(program, &command, path) {
        return Some(Lack::new(Why::Program, program.name));
    }
    let home = preset.home.trim();
    (!home.is_empty() && !signed(program, home)).then(|| Lack::new(Why::Login, home))
}

fn installed(program: Program, command: &str, path: &str) -> bool {
    // 它自己的安装脚本、`claude migrate-installer` 放的地方，不一定在 PATH 里（前者改 PATH 要重新登录，后者靠别名）
    let own = [".local/bin", ".claude/local"].into_iter();
    let bin = program.bin();
    let near = |dir: &str| {
        let dir = Path::new(&fr_core::dir::home()).join(dir);
        crate::native::find_in(&dir.to_string_lossy(), bin).is_some()
    };
    crate::native::has_command(command, Some(path)) || own.into_iter().any(near)
}

/// 配置目录 `home` 用过：里面有文件。不只看登录文件：用接口密钥的没有，只写了 `settings.json` 的也照样能开；看目录在不在也
/// 不行，装技能时 Kuai 自己会建出这个目录。
fn signed(program: Program, home: &str) -> bool {
    let dir = crate::launch_env::expand_home(home).unwrap_or_else(|| home.to_string());
    program.config_files.is_empty()
        || std::fs::read_dir(dir).is_ok_and(|mut all| {
            all.any(|one| one.is_ok_and(|one| one.file_type().is_ok_and(|kind| !kind.is_dir())))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preset(id: &str, command: &str, home: &str) -> Preset {
        let mut preset = preset::resolved("", &Default::default()).remove(0);
        (preset.id, preset.command) = (id.into(), command.into());
        preset.home = home.into();
        preset
    }

    #[test]
    fn 没装的_没登录过的写出来_自己写的命令不查() {
        let dir = std::env::temp_dir().join(format!("kuaid-lacks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let path = bin.to_string_lossy().into_owned();
        let why = |preset: &Preset| of_preset(preset, &path).map(|lack| (lack.why, lack.what));
        // 真的装在 `~/.local/bin` 里的机器上跑也要一样：用不会有的程序
        let codex = preset("codex", "codex", "");
        let has = |name: &str| std::fs::write(bin.join(name), "").unwrap();
        assert_eq!(why(&preset("custom-1", "my-codex --x", "")), None);
        let exe = format!("codex{}", std::env::consts::EXE_SUFFIX);
        if !installed(Program::by_id("codex").unwrap(), "codex", &path) {
            assert_eq!(why(&codex), Some((Why::Program, "Codex".into())));
        }
        has(&exe);
        assert_eq!(why(&codex), None);
        // 配置目录在，没登录过
        let home = dir.join("team");
        std::fs::create_dir_all(home.join("skills")).unwrap();
        let team = preset("custom-2", "codex", &home.to_string_lossy());
        assert_eq!(why(&team).map(|(why, _)| why), Some(Why::Login));
        std::fs::write(home.join("auth.json"), "{}").unwrap();
        assert_eq!(why(&team), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
