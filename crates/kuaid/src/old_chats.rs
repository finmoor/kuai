//! 旧的对话会话（由 kuaid 直接驱动程序的那一种，存在状态目录的 `agents/<编号>/`）接到终端上。对话
//! 记录是程序自己存的，照会话号接着用：
//!
//! - 没归档的：按休眠的终端放进会话列表（新的终端编号；名字、预设、工作树带过来），「继续」时在终端里
//!   恢复。
//! - 归档了的：那条归档本来就记着程序和会话号，照终端的归档看、恢复；这里补上当初的预设（用另一个配置
//!   目录的照它恢复）。
//! - 两样都没有画面，显示程序自己存的对话。
//! - 没说过话（没有会话号）、这家程序没有 agent 实现的接不上，不管。
//!
//! 做完把目录改名成 `agents.old` 留着（里面是 kuaid 当时自己记的对话），不再读。

use std::path::Path;

use fr_core::program::Program;
use fr_core::protocol::SessionStart;
use serde::Deserialize;

use crate::conn::Shared;

/// 旧会话的 `meta.json` 里要用的。
#[derive(Deserialize)]
struct Meta {
    id: String,
    agent: Program,
    #[serde(default)]
    command: String,
    #[serde(default)]
    key: String,
    #[serde(default)]
    cwd: String,
    #[serde(default)]
    created: u64,
    #[serde(default)]
    mode: String,
    #[serde(default)]
    session: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    archived: bool,
    #[serde(default)]
    made: Option<fr_core::worktree::Made>,
}

/// 我们的权限模式 → Claude Code 的叫法（恢复的命令带上）。没选过的当时是「完全访问」。
fn claude_mode(mode: &str) -> &'static str {
    match mode {
        "supervised" => "default",
        "edits" => "acceptEdits",
        "plan" => "plan",
        "auto" => "auto",
        _ => "bypassPermissions",
    }
}

/// 常驻进程启动时：`dir`（状态目录的 `agents`）里有旧的对话会话就接过来。
pub fn adopt(shared: &Shared, dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let names = shared.terms.names();
    let (mut asleep, mut archived, mut left) = (0, 0, 0);
    for entry in entries.flatten() {
        let Some(meta) = std::fs::read(entry.path().join("meta.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Meta>(&bytes).ok())
        else {
            continue;
        };
        let start = names.start(&meta.id, meta.created).or_else(|| {
            (!meta.command.trim().is_empty()).then(|| SessionStart {
                chat: true,
                ..SessionStart::command(&meta.command)
            })
        });
        if meta.archived {
            shared.archive.adopt_chat(&meta.id, start);
            archived += 1;
            continue;
        }
        let resumable = fr_core::claude_code::valid_session(&meta.session)
            && shared.native.launches(meta.agent.id);
        if !resumable {
            left += 1;
            continue;
        }
        let term = shared.terms.take_id();
        let name = match names.name(&meta.id, meta.created) {
            name if name.is_empty() => meta.title.clone(),
            name => name,
        };
        names.opened(&term, meta.created, &name, start, meta.made.clone(), &[]);
        let mode = (meta.agent == Program::CLAUDE).then(|| claude_mode(&meta.mode));
        let recovered = crate::archive::Recovered {
            term: term.clone(),
            key: meta.key,
            cwd: meta.cwd,
            created: meta.created,
            cols: 0,
            rows: 0,
            program: meta.agent.bin().to_string(),
            resume: meta.session,
            dir: None,
            // 没有画面：显示程序自己存的对话
            dump: crate::archive::EMPTY_FULL_SCREEN.to_vec(),
            changed: None,
        };
        match crate::doze::adopt(shared, recovered, mode) {
            true => asleep += 1,
            false => {
                names.opened(&term, meta.created, "", None, None, &[]);
                left += 1;
            }
        }
    }
    // 已经有一份留着的（以前接过一次、之后又装回过旧版）：另起一个名字
    let old = (0..100)
        .map(|n| match n {
            0 => dir.with_extension("old"),
            n => dir.with_extension(format!("old{n}")),
        })
        .find(|path| !path.exists());
    let renamed = match old {
        Some(old) => std::fs::rename(dir, old),
        None => Err(std::io::Error::other("留着的太多")),
    };
    crate::daemon::log(&format!(
        "旧的对话会话接到终端上：{asleep} 个休眠着，{archived} 个在归档里，{left} 个接不上"
    ));
    if let Err(err) = renamed {
        crate::daemon::log(&format!("无法把 {} 改名留着：{err}", dir.display()));
    }
}
