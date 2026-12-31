//! 会话页主区要核心算的：转交（同电脑版 `fr_chat::chat::handoff`、`term_overview/chat.rs`）、重启终端
//! （`term_overview/lifecycle.rs`）、结束前确认框的字（[`fr_core::term_end`]）、发进终端的文件路径怎么贴。

use std::collections::BTreeMap;

use anyhow::{Result, anyhow};
use fr_core::agent;
use fr_core::i18n::tr;
use fr_core::preset::{self, Preset};
use fr_core::program::Program;
use fr_core::protocol::{TermLaunch, TermOpen, method as m};
use fr_core::session_name::split_key;
use fr_core::task;
use fr_front::pick::{self, AiSeat, AiSource};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::board::Board;
use crate::presets::{IconView, icon_view};
use crate::start::Call;

/// 能接手的一个预设（转交菜单的一行）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HandoffChoice {
    pub id: String,
    /// 菜单上写的：内置的写程序名，别的写预设名（同电脑版 `presets::program_name`）
    pub name: String,
    pub icon: IconView,
    /// 预设名：额度按它认是哪个订阅
    pub preset: String,
}

/// 能接手的预设：能开成对话的、没隐藏的，按排的先后。
pub fn handoff_choices(board: &Board) -> Vec<HandoffChoice> {
    (board.presets().into_iter())
        .filter(|preset| preset.shown && preset.chat_program(board.machine()).is_some())
        .map(|preset| HandoffChoice {
            name: preset.shown_name(true),
            icon: icon_view(&preset.icon, preset.hue),
            id: preset.id.clone(),
            preset: preset.name,
        })
        .collect()
}

/// 对话里第一排列的（能接手的预设），和会话 `session` 自己是哪一个（[`pick::talk_seats`]）。
pub fn seats(
    board: &Board,
    session: &str,
    program: &str,
    used: &BTreeMap<String, u8>,
) -> (Vec<AiSeat>, String) {
    let presets: Vec<Preset> = (board.presets().into_iter())
        .filter(|preset| preset.shown && preset.chat_program(board.machine()).is_some())
        .collect();
    let start = board.info(session).and_then(|info| info.start.as_ref());
    pick::talk_seats(
        &presets,
        start.map(|start| (start.name.as_str(), start.command.as_str())),
        Program::by_id(program).unwrap_or(Program::OTHER),
        |preset| used.get(&preset.name).copied(),
    )
}

/// 正开着的对话从哪读模型：它自己报的。命令、模式不带上，选模型用不着。
pub fn live_models(caps: &agent::Caps) -> AiSource {
    AiSource::Caps {
        caps: Box::new(agent::Caps {
            models: caps.models.clone(),
            tier: caps.tier.clone(),
            ..agent::Caps::default()
        }),
        live: true,
    }
}

/// 新建会话页给这个预设记下的模型、思考深度、速度档、权限模式。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Picks {
    pub model: String,
    pub effort: String,
    pub tier: String,
    pub mode: String,
}

/// 会话开在哪个仓库或目录（它的键里的那一段；没有的用工作目录）。
fn home_of(key: &str, cwd: &str) -> String {
    match split_key(key).0 {
        "" => cwd.to_string(),
        dir => dir.to_string(),
    }
}

/// 转交：在会话 `from` 所在的仓库（目录）用预设 `preset` 开新的对话会话，带上它的对话（kuaid 结束原会话
/// 的程序）。`listed`：`session.list` 问来的各会话的键。
pub fn handoff(
    board: &Board,
    from: &str,
    preset: &str,
    picks: Picks,
    listed: Vec<String>,
) -> Result<Call> {
    let info = (board.info(from)).ok_or_else(|| anyhow!(tr("会话已结束").to_string()))?;
    let preset = (board.presets().into_iter())
        .find(|one| one.id == preset)
        .ok_or_else(|| anyhow!(tr("未找到预设").to_string()))?;
    let agent = (preset.chat_program(board.machine()))
        .ok_or_else(|| anyhow!(tr("此程序只能在终端中运行").to_string()))?;
    let dir = home_of(&info.key, &info.cwd).replace('\\', "/");
    let mut keys = listed;
    keys.extend(board.keys());
    let open = agent::Open {
        agent,
        command: preset.chat_command(),
        key: task::term_key(&dir, task::next_number(&keys, &dir)),
        cwd: dir,
        model: picks.model,
        effort: picks.effort,
        tier: picks.tier,
        mode: picks.mode,
        runner: preset.chat_runner(),
        from: info.term.clone(),
        ..Default::default()
    };
    Ok(Call {
        method: m::CHAT_OPEN,
        params: json!(open),
    })
}

/// 重启终端：原来的结束以后在同一个位置（键）上开新的。从预设开的再输入一遍它的命令，起的名字带过去；
/// 开在原来的目录，为它新建的工作树接着用（删了的由 kuaid 照分支建回来）。
pub fn restart(board: &Board, session: &str, cols: u16, rows: u16) -> Result<Call> {
    let info = (board.info(session)).ok_or_else(|| anyhow!(tr("会话已结束").to_string()))?;
    let root = home_of(&info.key, &info.cwd);
    let cwd = match (&info.made, info.cwd.is_empty()) {
        (Some(made), _) => made.path.clone(),
        (None, true) => root,
        (None, false) => info.cwd.clone(),
    };
    let launch = info.start.as_ref().map(|start| TermLaunch {
        launch: task::Launch {
            command: start.command.clone(),
            prompt: task::PromptVia::Paste,
            prompt_flag: String::new(),
            exits: false,
        },
        prompt: String::new(),
        repo_vars: preset::repo_vars_in(&start.command),
    });
    let open = TermOpen {
        key: info.key.clone(),
        cwd,
        cols,
        rows,
        launch,
        start: info.start.clone(),
        name: info.name.clone(),
        made: info.made.clone(),
        ..TermOpen::default()
    };
    Ok(Call {
        method: m::TERM_OPEN,
        params: json!(open),
    })
}

/// 结束、重启前确认框的字。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EndTexts {
    pub title: String,
    pub text: String,
    pub ok: String,
}

/// `programs`：`term.programs` 问到的；不知道是 None。
pub fn end_texts(repo: &str, name: &str, restart: bool, programs: Option<&[String]>) -> EndTexts {
    let (title, text, ok) = fr_core::term_end::texts(
        repo,
        name,
        restart,
        programs.and_then(fr_core::term_end::names),
    );
    EndTexts {
        title: title.to_string(),
        text,
        ok: ok.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 会话开在键里的目录() {
        assert_eq!(
            home_of(&task::term_key("/srv/app", 2), "/srv/app/web"),
            "/srv/app"
        );
        assert_eq!(home_of("", "/tmp/x"), "/tmp/x");
    }
}
