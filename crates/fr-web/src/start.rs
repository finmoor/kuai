//! 新建会话、继续归档：照 `fr-mobile/src/start.rs`、`manage.rs` 改写的。这里不碰连接：要问主机的由界面
//! 去问，这里只管说「问什么」（方法名和参数）和把问到的结果算成界面要的。
//!
//! - 对话：运行 Claude Code、Codex、OpenCode、Antigravity CLI 的预设才能开（kuaid 直接驱动）；模型、
//!   思考深度、模式列程序报的（`chat.caps`）。
//! - 终端：照预设开，命令照定时任务的拼法（[`task::compose`]）带上模型、思考深度；写了第一句话的由
//!   kuaid 在程序起来后输入。不选预设是只开 shell。
//! - 不选仓库：请主机建一个临时目录（`session.dir`）。会话的名字（键）取这个目录里没用过的最小序号，
//!   终端和对话一起排。

use anyhow::{Result, anyhow};
use fr_core::agent;
use fr_core::i18n::tr;
use fr_core::preset::{self, Preset};
use fr_core::program::Program;
use fr_core::protocol::{SessionStart, TermLaunch, TermOpen, method as m};
use fr_core::runners::{self, Picked};
use fr_core::session_name::split_key;
use fr_core::task::{self, Confirm, term_efforts};
use fr_core::tasks::{ModelAsk, ModelList, SessionDirAsk};
use fr_front::runner::{self, RunnerLook, RunnerMark, Runners, Runs, Spot};
use fr_front::task_edit::Filling;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::board::{Board, RepoView, Tool, tool_named};
use crate::chat::{CommandView, ModeView, ModelView, TierRow, mode_view, model_view, tier_rows};
use crate::presets::{IconView, icon_view};

/// 新建页的选项。上次选的由界面记在浏览器里。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NewForm {
    /// 主机上的预设，按排的先后（隐藏了的不列）
    pub presets: Vec<PresetView>,
    pub repos: Vec<RepoView>,
    /// 主机上的工作区（筛仓库用）
    pub workspaces: Vec<String>,
    /// 主机的「默认运行」：这个浏览器没选过时先选它（列出来的预设里没有它是空的）
    pub default: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PresetView {
    pub id: String,
    pub name: String,
    pub tool: Tool,
    /// 能开成对话
    pub chat: bool,
    /// 开成终端时能选模型、思考深度
    pub term_model: bool,
    /// 预设的图标；`chat_icon`：开成对话时画的（程序表里有图标的画程序的）
    pub icon: IconView,
    pub chat_icon: IconView,
    /// 开成对话时写的名字（[`Preset::shown_name`]）
    pub chat_name: String,
    /// 预设自己选的运行环境；在主机上运行的没有
    pub runner: Option<RunnerMark>,
    /// 命令只能在主机上运行的原因；放得进运行环境的是空的
    pub bound: String,
    /// 在运行环境里不能开成对话的原因；能的是空的
    pub no_chat: String,
}

/// 能选的模型。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ModelChoices {
    pub models: Vec<ModelView>,
    /// 模型选「默认」时能选的思考深度
    pub efforts: Vec<String>,
    /// 程序不能指定思考深度时写的说明
    pub effort_note: String,
    /// 能选的权限模式（开对话、程序能切的有两种以上时）；`mode`：没选时用的，照预设的命令、说不出是哪种的
    /// 是空的
    pub modes: Vec<ModeView>,
    pub mode: String,
    /// 各模型的速度一节（模型编号 → 行）；程序的模型都没有速度档时是空的
    pub tier_rows: std::collections::BTreeMap<String, Vec<TierRow>>,
    /// 程序设置里的速度档：没选速度时用它
    pub tier: String,
    /// `/` 命令和 `$` 技能（开对话时）
    pub commands: Vec<CommandView>,
}

/// 「开始」。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct NewRequest {
    pub chat: bool,
    /// 预设；空着是只开 shell（只能开终端）
    #[serde(default)]
    pub preset: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub effort: String,
    /// 权限模式（对话）；空着是 [`ModelChoices::mode`]
    #[serde(default)]
    pub mode: String,
    /// 速度档（对话）；空着用程序设置里的
    #[serde(default)]
    pub tier: String,
    /// 第一句话（可以空）
    #[serde(default)]
    pub text: String,
    /// 第一句话附的图（对话）
    #[serde(default)]
    pub images: Vec<agent::NewImage>,
    /// 新开一个工作树、开在里面（`dir` 是仓库，同电脑版新建页的「新工作树」）
    #[serde(default)]
    pub worktree: Option<fr_core::worktree::NewWorktree>,
    /// 运行环境填到哪了；没动过的没有，照预设的
    #[serde(default)]
    pub runner: Option<Filling>,
}

/// 要界面去调的一个方法。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Call {
    pub method: &'static str,
    pub params: Value,
}

/// 模型从哪来：直接就有，或者要问主机（问到的交给 [`models_from`]）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ModelSource {
    Ready { choices: ModelChoices },
    Ask { call: Call },
}

/// 新建页列哪些预设：显示着的，右键菜单里在后台跑的不算。
fn listed(presets: Vec<Preset>) -> Vec<Preset> {
    presets
        .into_iter()
        .filter(|preset| preset.shown && !preset.background)
        .collect()
}

/// 开成终端时能不能指定模型、思考深度（[`Program::term_model`]，同电脑版）。
pub(crate) fn term_takes_model(program: Option<Program>) -> bool {
    program.is_some_and(Program::term_model)
}

/// `dir` 里下一个空着的序号（Windows 路径不分大小写、两种斜杠一样）。
pub(crate) fn next_number(keys: &[String], dir: &str) -> u32 {
    let windows = dir.as_bytes().get(1) == Some(&b':');
    let norm = |path: &str| {
        let path = path.replace('\\', "/");
        let path = path.trim_end_matches('/').to_string();
        match windows {
            true => path.to_lowercase(),
            false => path,
        }
    };
    let used: Vec<u32> = keys
        .iter()
        .map(|key| split_key(key))
        .filter(|(path, _)| norm(path) == norm(dir))
        .map(|(_, number)| number)
        .collect();
    (1..).find(|n| !used.contains(n)).unwrap_or(1)
}

fn preset_of(board: &Board, id: &str) -> Result<Option<Preset>> {
    if id.is_empty() {
        return Ok(None);
    }
    preset::resolved(board.store())
        .into_iter()
        .find(|preset| preset.id == id)
        .map(Some)
        .ok_or_else(|| anyhow!(tr("未找到预设").to_string()))
}

pub fn new_form(board: &Board) -> NewForm {
    let store = board.store();
    let runners = Runners::of(board.machine());
    let presets: Vec<PresetView> = listed(preset::resolved(store))
        .iter()
        .map(|preset| preset_view(&runners, board.windows(), preset))
        .collect();
    let default = match presets
        .iter()
        .any(|preset| preset.id == store.preset_default)
    {
        true => store.preset_default.clone(),
        false => String::new(),
    };
    NewForm {
        presets,
        default,
        workspaces: store.workspaces.iter().map(|ws| ws.name.clone()).collect(),
        repos: board.repo_views(),
    }
}

/// 新建会话页的「运行环境」：`preset` 是选着的预设（空的只开 shell），`now` 是填到哪了，`dir` 是仓库、目录
/// （空的是临时目录），`tree`：开在新工作树里。
pub fn new_runner(
    board: &Board,
    preset: &str,
    now: Option<&Filling>,
    dir: &str,
    tree: bool,
) -> Result<RunnerLook> {
    let (home, windows) = (board.home(), board.windows());
    let preset = preset_of(board, preset)?;
    let spot = match dir {
        _ if tree => Spot::Tree,
        "" => Spot::Temp,
        _ => Spot::Dir(dir),
    };
    let (runs, own, reach) = match &preset {
        None => (Runs::Shell, None, String::new()),
        Some(preset) => (
            Runs::Preset(preset),
            preset.runner.as_ref(),
            runner::reach(spot, preset.program(), &preset.home, home, windows),
        ),
    };
    Ok(Runners::of(board.machine()).look(now, own, &runs, &reach, windows))
}

/// 开在哪个运行环境里：这次选的，没动过的照预设；只开 shell 的在主机上。没填对的是 Err。
fn runner_of(
    board: &Board,
    preset: Option<&Preset>,
    now: Option<&Filling>,
) -> Result<Option<Picked>> {
    let Some(preset) = preset else {
        return Ok(None);
    };
    let own = Runners::of(board.machine()).pick(now, preset.runner.as_ref());
    let own = own.map_err(|err| anyhow!(err))?;
    Ok(runners::chosen(own.as_ref(), preset.runner.as_ref()))
}

/// 预设能选的模型：开对话列程序报的，开终端列主机上读到的（Claude Code 是内置的别名）。
pub fn models(board: &Board, preset: &str, chat: bool, refresh: bool) -> Result<ModelSource> {
    let preset = preset_of(board, preset)?.ok_or_else(|| anyhow!(tr("未选择程序").to_string()))?;
    if chat {
        let agent = (preset.chat_program())
            .ok_or_else(|| anyhow!(tr("此程序只能在终端中运行").to_string()))?;
        let ask = agent::CapsAsk {
            agent,
            command: preset.chat_command(),
            refresh,
        };
        return Ok(ModelSource::Ask {
            call: Call {
                method: m::CHAT_CAPS,
                params: json!(ask),
            },
        });
    }
    let Some(program) = Program::with_args(&preset.run()).filter(|program| program.term_model())
    else {
        return Ok(ModelSource::Ready {
            choices: ModelChoices::default(),
        });
    };
    if !program.lists_models() {
        let models = fr_core::task_text::claude_aliases()
            .iter()
            .map(|(id, name, group)| ModelView {
                id: id.to_string(),
                name: name.to_string(),
                detail: group.to_string(),
                efforts: term_efforts(program, id),
                default: false,
            })
            .collect();
        return Ok(ModelSource::Ready {
            choices: ModelChoices {
                models,
                efforts: term_efforts(program, ""),
                effort_note: no_effort_note(program),
                ..ModelChoices::default()
            },
        });
    }
    let ask = ModelAsk {
        command: preset.run(),
        refresh,
    };
    Ok(ModelSource::Ask {
        call: Call {
            method: m::MODELS_LIST,
            params: json!(ask),
        },
    })
}

/// [`models`] 叫去问的，问到了：算成能选的。
pub fn models_from(board: &Board, preset: &str, chat: bool, result: Value) -> Result<ModelChoices> {
    let preset = preset_of(board, preset)?.ok_or_else(|| anyhow!(tr("未选择程序").to_string()))?;
    if chat {
        let agent = (preset.chat_program())
            .ok_or_else(|| anyhow!(tr("此程序只能在终端中运行").to_string()))?;
        let caps: agent::Caps = serde_json::from_value(result)?;
        let models: Vec<ModelView> = caps.models.iter().map(model_view).collect();
        let tier_rows = (caps.models.iter())
            .map(|model| (model.id.clone(), tier_rows(&caps.models, Some(model))))
            .filter(|(_, rows)| !rows.is_empty())
            .collect();
        let commands = (caps.commands.iter())
            .map(|command| CommandView {
                name: command.name.clone(),
                detail: command.detail.clone(),
                hint: command.hint.clone(),
                skill: command.skill,
            })
            .collect();
        let efforts = (models.iter())
            .find(|model| model.default)
            .or(models.first())
            .map(|model| model.efforts.clone())
            .unwrap_or_default();
        let modes: Vec<_> = (fr_core::agent_view::MODES.iter())
            .filter(|mode| caps.modes.iter().any(|m| m.id == mode.id))
            .map(|mode| mode_view(agent, mode.id))
            .collect();
        let (modes, mode) = match modes.len() > 1 {
            true => (modes, agent::open_mode(&caps.modes).to_string()),
            false => (Vec::new(), String::new()),
        };
        return Ok(ModelChoices {
            models,
            efforts,
            modes,
            mode,
            tier_rows,
            tier: caps.tier,
            commands,
            effort_note: String::new(),
        });
    }
    let program =
        Program::with_args(&preset.run()).ok_or_else(|| anyhow!(tr("未选择程序").to_string()))?;
    let list: ModelList = serde_json::from_value(result)?;
    let models = (list.models.iter())
        .map(|model| ModelView {
            id: model.id.clone(),
            name: match model.name.is_empty() {
                true => model.id.clone(),
                false => model.name.clone(),
            },
            detail: String::new(),
            efforts: term_efforts(program, &model.id),
            default: false,
        })
        .collect();
    Ok(ModelChoices {
        models,
        efforts: term_efforts(program, ""),
        effort_note: no_effort_note(program),
        ..ModelChoices::default()
    })
}

/// 程序没有思考深度的参数时写的说明。
fn no_effort_note(program: Program) -> String {
    match program.term_effort() {
        true => String::new(),
        false => fr_core::tf!("{program} 不支持指定思考深度。", program = program.name),
    }
}

/// 不选仓库：请主机建一个临时目录。
pub fn dir_ask(board: &Board, preset: &str) -> Result<Call> {
    let command = preset_of(board, preset)?
        .map(|preset| preset.run())
        .unwrap_or_default();
    Ok(Call {
        method: m::SESSION_DIR,
        params: json!(SessionDirAsk { command }),
    })
}

/// 开始：在 `dir` 里开。`listed`：主机现在的会话的名字（`session.list` 问来的），和列表里的一起排序号。
/// `cols`、`rows`：终端开多大。
pub fn start(
    board: &Board,
    request: &NewRequest,
    dir: &str,
    listed: Vec<String>,
    cols: u16,
    rows: u16,
) -> Result<Call> {
    let preset = preset_of(board, &request.preset)?;
    let agent = preset.as_ref().and_then(Preset::chat_program);
    let command = preset
        .as_ref()
        .map(|preset| preset.run())
        .unwrap_or_default();
    let runner = runner_of(board, preset.as_ref(), request.runner.as_ref())?;
    let text = request.text.trim().to_string();
    let dir = dir.replace('\\', "/");
    let mut keys = listed;
    keys.extend(board.keys());
    let key = task::term_key(&dir, next_number(&keys, &dir));
    if let (true, Some(agent)) = (request.chat, agent) {
        let open = agent::Open {
            agent,
            command: preset
                .as_ref()
                .map(Preset::chat_command)
                .unwrap_or_default(),
            key,
            cwd: dir,
            model: request.model.clone(),
            effort: request.effort.clone(),
            mode: request.mode.clone(),
            tier: request.tier.clone(),
            text,
            images: request.images.clone(),
            worktree: request.worktree.clone(),
            // 总是写明：主机按命令找预设，两个预设的命令一样时会认错
            runner: Some(runner.unwrap_or_else(Picked::none)),
            ..agent::Open::default()
        };
        return Ok(Call {
            method: m::CHAT_OPEN,
            params: json!(open),
        });
    }
    let program = Program::with_args(&command);
    let (model, effort) = match term_takes_model(program) {
        true => {
            let in_model = program.and_then(|p| p.effort_in_model(&request.model));
            (
                request.model.as_str(),
                match in_model {
                    Some(_) => "",
                    None => request.effort.as_str(),
                },
            )
        }
        false => ("", ""),
    };
    let launch = preset.as_ref().map(|preset| TermLaunch {
        launch: task::compose(&preset.run(), program, model, effort, Confirm::default()),
        prompt: text.clone(),
        // 命令里的仓库变量由 kuaid 照仓库换掉（电脑上开终端也是）
        repo_vars: fr_core::preset::repo_vars_in(&preset.run()),
    });
    let start = preset
        .as_ref()
        .zip(launch.as_ref())
        .map(|(preset, launch)| SessionStart {
            command: launch.launch.command.clone(),
            runner,
            ..SessionStart::of(preset)
        });
    let open = TermOpen {
        key,
        cwd: dir,
        cols,
        rows,
        launch,
        start,
        worktree: request.worktree.clone(),
        ..TermOpen::default()
    };
    Ok(Call {
        method: m::TERM_OPEN,
        params: json!(open),
    })
}

/// 「新建终端」菜单里列的（同电脑版 `fr-ui` 的 `presets::menu`）：显示的预设，能在新终端接着上次
/// 对话的预设，主机「默认运行」的那个。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TermChoices {
    pub presets: Vec<PresetView>,
    pub resumable: Vec<PresetView>,
    /// 「默认运行」的预设；只开 shell 是空的
    pub default: String,
}

fn preset_view(runners: &Runners, windows: bool, preset: &Preset) -> PresetView {
    let agent = preset.chat_program();
    PresetView {
        id: preset.id.clone(),
        name: preset.name.clone(),
        tool: tool_named(&preset::program_of(&preset.run())).unwrap_or(Tool::Command),
        chat: agent.is_some(),
        term_model: term_takes_model(Program::with_args(&preset.run())),
        icon: icon_view(&preset.icon, preset.hue),
        chat_icon: match agent {
            Some(agent) if agent.logo.is_some() || preset.icon.is_empty() => {
                icon_view(agent.logo.unwrap_or("bot"), None)
            }
            _ => icon_view(&preset.icon, preset.hue),
        },
        chat_name: preset.shown_name(true),
        runner: runners.mark(preset.runner.as_ref()),
        bound: runner::only_host(&Runs::Preset(preset), windows),
        no_chat: runner::no_chat(agent),
    }
}

pub fn term_choices(board: &Board) -> TermChoices {
    let store = board.store();
    let runners = Runners::of(board.machine());
    let view = |preset: &Preset| preset_view(&runners, board.windows(), preset);
    let shown: Vec<Preset> = preset::resolved(store)
        .into_iter()
        .filter(|preset| preset.shown)
        .collect();
    let default = (shown.iter())
        .find(|preset| preset.id == store.preset_default)
        .map(|preset| preset.id.clone())
        .unwrap_or_default();
    TermChoices {
        presets: shown.iter().map(view).collect(),
        resumable: (shown.iter())
            .filter(|preset| SessionStart::resume_of(preset).is_some())
            .map(view)
            .collect(),
        default,
    }
}

/// 在 `dir` 开一个终端要调的 `term.open`。`what`：空的只开 shell，`preset:<id>` 照预设开，
/// `resume:<id>` 照预设接着上次的对话，`command:<命令>` 是「运行命令」当场敲的。
pub fn open_term(
    board: &Board,
    dir: &str,
    what: &str,
    listed: Vec<String>,
    cols: u16,
    rows: u16,
) -> Result<Call> {
    let find = |id: &str| -> Result<Preset> {
        preset_of(board, id)?.ok_or_else(|| anyhow!(tr("未找到预设").to_string()))
    };
    let start = match what.split_once(':') {
        None if what.is_empty() => None,
        Some(("preset", id)) => Some(SessionStart::of(&find(id)?)),
        Some(("resume", id)) => Some(
            SessionStart::resume_of(&find(id)?)
                .ok_or_else(|| anyhow!(tr("未找到预设").to_string()))?,
        ),
        Some(("command", command)) if !command.trim().is_empty() => {
            Some(SessionStart::command(command.trim()))
        }
        _ => return Err(anyhow!("未知的开法：{what}")),
    };
    Ok(term_call(board, dir, start, listed, cols, rows))
}

/// 在 `dir` 开一个终端替用户输入 `start`（None 是只开 shell）要调的 `term.open`。
pub(crate) fn term_call(
    board: &Board,
    dir: &str,
    start: Option<SessionStart>,
    listed: Vec<String>,
    cols: u16,
    rows: u16,
) -> Call {
    let vars = (start.as_ref()).is_some_and(|start| preset::repo_vars_in(&start.command));
    term_call_with(board, dir, start, listed, cols, rows, vars)
}

/// 同 [`term_call`]，`repo_vars` 是要不要 kuaid 照仓库换掉命令里的变量（已经换过的不再换）。
fn term_call_with(
    board: &Board,
    dir: &str,
    start: Option<SessionStart>,
    listed: Vec<String>,
    cols: u16,
    rows: u16,
    repo_vars: bool,
) -> Call {
    let launch = start.as_ref().map(|start| TermLaunch {
        launch: task::compose(
            &start.command,
            Program::with_args(&start.command),
            "",
            "",
            Confirm::default(),
        ),
        prompt: String::new(),
        repo_vars,
    });
    let start = start
        .zip(launch.as_ref())
        .map(|(start, launch)| SessionStart {
            command: launch.launch.command.clone(),
            ..start
        });
    let dir = dir.replace('\\', "/");
    let mut keys = listed;
    keys.extend(board.keys());
    let open = TermOpen {
        key: task::term_key(&dir, next_number(&keys, &dir)),
        cwd: dir,
        cols,
        rows,
        launch,
        start,
        ..TermOpen::default()
    };
    Call {
        method: m::TERM_OPEN,
        params: json!(open),
    }
}

// ---------- 自定义命令 ----------

/// 出现在右键菜单里的一条自定义命令。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CustomView {
    #[serde(flatten)]
    pub preset: PresetView,
    /// 不开终端，在后台运行
    pub background: bool,
}

/// 出现在 `place`（`commit`、`branch`、`file`）这种对象右键菜单里的自定义命令（同电脑版 `presets::for_place`）。
pub fn custom_commands(board: &Board, place: &str) -> Vec<CustomView> {
    let Ok(place) = serde_json::from_value::<preset::Place>(json!(place)) else {
        return Vec::new();
    };
    let runners = Runners::of(board.machine());
    preset::resolved(board.store())
        .iter()
        .filter(|preset| preset.places.contains(&place))
        .map(|preset| CustomView {
            preset: preset_view(&runners, board.windows(), preset),
            background: preset.background,
        })
        .collect()
}

/// 命令里的变量换成什么（[`preset::Vars`]）：点的那个对象，没点着的界面填当前的分支、HEAD。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct CustomVars {
    pub sha: String,
    pub branch: String,
    pub file: String,
    pub repo: String,
    pub remote: String,
}

/// 运行一条自定义命令要做的：在新终端里输入（`term.open`），或者交给 kuaid 在后台跑的命令
/// （`repo.custom.run` 的 `command`）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CustomRun {
    Term(Call),
    Background(String),
}

/// 运行预设 `id`（同电脑版 `RepoView::run_custom`）：变量换好，在仓库目录 `dir` 的新终端里输入；勾了
/// 「在后台运行」的由 kuaid 用 sh 跑。`os`、`shell` 是握手里的，终端里按那种 shell 引用值。
#[allow(clippy::too_many_arguments)]
pub fn custom_run(
    board: &Board,
    id: &str,
    vars: CustomVars,
    dir: &str,
    listed: Vec<String>,
    cols: u16,
    rows: u16,
    os: &str,
    shell: &str,
) -> Result<CustomRun> {
    let preset = preset_of(board, id)?.ok_or_else(|| anyhow!(tr("未找到预设").to_string()))?;
    let vars = preset::Vars {
        sha: vars.sha,
        branch: vars.branch,
        file: vars.file,
        repo: vars.repo,
        remote: vars.remote,
    };
    // 后台运行由 kuaid 用 sh 跑，终端里按终端的 shell 引用
    let shell = match preset.background {
        true => task::Shell::Posix,
        false => task::Shell::of_host(os, shell),
    };
    let command = preset::expand(&preset.run(), &vars, shell).map_err(|text| anyhow!(text))?;
    if preset.background {
        return Ok(CustomRun::Background(command));
    }
    let start = SessionStart {
        command,
        ..SessionStart::of(&preset)
    };
    // 变量已经换过：不再让 kuaid 换，免得值里的 `$file` 之类再被换一遍
    Ok(CustomRun::Term(term_call_with(
        board,
        dir,
        Some(start),
        listed,
        cols,
        rows,
        false,
    )))
}

/// 继续：在原目录新开一个会话接着原来的对话。归档由 kuaid 在接上后删掉。
pub fn continue_archive(
    board: &Board,
    archive: &str,
    listed: Vec<String>,
    cols: u16,
    rows: u16,
) -> Result<Call> {
    let no = || anyhow!(tr("此归档无法继续").to_string());
    let info = (board.archive(archive)).ok_or_else(|| anyhow!(tr("归档已不存在").to_string()))?;
    let dir = match split_key(&info.key).0 {
        "" => info.cwd.clone(),
        dir => dir.to_string(),
    };
    let mut keys = listed;
    keys.extend(board.keys());
    let key = task::term_key(&dir, next_number(&keys, &dir));
    let id = (info.resume.as_deref())
        .filter(|id| fr_core::claude_code::valid_session(id))
        .ok_or_else(no)?;
    let presets = preset::resolved(board.store());
    let start = info.resume_start(&presets).ok_or_else(no)?;
    let command =
        fr_core::preset::resume_command(&info.program, &start.command, id).ok_or_else(no)?;
    // 为它新建的工作树：开在那里，删了的由 kuaid 照分支建回来（同电脑版）
    let cwd = match &info.made {
        Some(made) => made.path.clone(),
        None => info.cwd.clone(),
    };
    let open = TermOpen {
        key,
        cwd,
        made: info.made.clone(),
        cols,
        rows,
        launch: Some(TermLaunch {
            launch: task::Launch {
                command: command.clone(),
                prompt: task::PromptVia::Paste,
                prompt_flag: String::new(),
                exits: false,
            },
            prompt: String::new(),
            repo_vars: false,
        }),
        start: Some(SessionStart { command, ..start }),
        archive: Some(info.id.clone()),
        ..Default::default()
    };
    Ok(Call {
        method: m::TERM_OPEN,
        params: json!(open),
    })
}

/// 会话的「⋯」里有什么。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SessionActions {
    /// 「不自动休眠」：列的话勾没勾着（见 [`fr_core::session_state::SleepItems`]）
    pub no_sleep: Option<bool>,
    /// 「休眠」
    pub sleep: bool,
    /// 「继续」（休眠了的终端）
    pub wake: bool,
    /// 会话所在的仓库或目录；临时会话是空的
    pub dir: String,
    /// 起的名字（归档时带上）；没起是空的
    pub name: String,
    /// 「导出对话…」（[`fr_core::export::exportable`]）
    pub exports: bool,
}

/// `can`：主机有这个能力。
pub fn session_actions(
    board: &Board,
    session: &str,
    can: impl Fn(&str) -> bool,
) -> Option<SessionActions> {
    board.info(session).map(|info| {
        let sleep = fr_core::session_state::sleep_items(info, can);
        SessionActions {
            no_sleep: sleep.no_sleep,
            sleep: sleep.sleep,
            wake: sleep.wake,
            dir: match split_key(&info.key).0 {
                path if fr_core::protocol::is_session_dir(path) => String::new(),
                path => path.to_string(),
            },
            name: info.name.clone(),
            exports: fr_core::export::exportable(info.talk.is_some(), info.slept.as_ref()),
        }
    })
}

/// 定时任务的一次运行的对话在哪看：工作目录和程序（[`crate::Chat::fill`] 用）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunChat {
    pub cwd: String,
    pub agent: Option<Program>,
}

pub fn run_chat(board: &Board, run: &str) -> Option<RunChat> {
    let run = board.task_run(run)?;
    let task = board.task_def(&run.task);
    Some(RunChat {
        cwd: (run.worktree.clone()).unwrap_or_else(|| match run.repo.is_empty() {
            false => run.repo.clone(),
            true => task.map(|task| task.repo.clone()).unwrap_or_default(),
        }),
        agent: fr_core::tasks::continue_target(run)
            .ok()
            .map(|(agent, _)| agent),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use fr_core::store::{Op, Store};

    /// 主机 `machine` 上有一种运行环境「Docker 容器」（`box/docker`，镜像必填）。
    pub(crate) fn with_box(board: &mut Board, machine: &str) {
        let offer = json!({
            "plugin": "box", "id": "docker", "name": "Docker 容器", "kind": "runner",
            "fields": [{ "id": "image", "label": "镜像", "kind": "text", "required": true }]
        });
        let hosted = json!({ "offers": [offer] });
        fr_core::program::hosted(machine, &serde_json::from_value(hosted).unwrap());
        board.set_machine(machine.into());
        board.set_home("/home/me".into());
    }

    /// 选了 `box/docker`，镜像格里写着 `image`。
    pub(crate) fn in_box(image: &str) -> Filling {
        Filling {
            key: "box/docker".into(),
            typed: Some([("image".to_string(), image.to_string())].into()),
            ..Filling::default()
        }
    }

    #[test]
    fn 运行环境_照这次选的_没动过照预设() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let mut board = Board::default();
        with_box(&mut board, "新建会话的主机");
        let mut store = Store::default();
        let mut mine = preset::resolved(&store)
            .into_iter()
            .find(|preset| preset.id == "claude")
            .unwrap();
        (mine.id, mine.name) = ("custom-box".into(), "Claude 容器".into());
        mine.runner = Some(Picked {
            runner: "box/docker".into(),
            values: [("image".to_string(), json!("node:22"))].into(),
            label: String::new(),
        });
        let mut presets = preset::resolved(&store);
        presets.push(mine);
        let put = Op::SetPresets {
            presets: Some(presets),
            default: String::new(),
        };
        store.apply(&[put], false).unwrap();
        board.set_store(store);

        let form = new_form(&board);
        let view = form.presets.iter().find(|one| one.id == "custom-box");
        assert_eq!(view.unwrap().runner.as_ref().unwrap().label, "node:22");
        let look = |preset: &str, now: Option<&Filling>, dir: &str, tree: bool| {
            new_runner(&board, preset, now, dir, tree).unwrap()
        };
        let one = look("custom-box", None, "/home/me/shop", false);
        assert_eq!(one.text, "Docker 容器 · node:22");
        assert_eq!(one.note, "可访问 ~/shop、~/.claude");
        assert_eq!(
            look("custom-box", None, "", true).note,
            "可访问 新工作树、~/.claude"
        );
        assert_eq!(look("claude", None, "", false).text, "主机");
        assert!(
            !look("", Some(&in_box("x")), "", false).blocked.is_empty(),
            "只开 shell"
        );

        let go = |preset: &str, chat: bool, runner: Option<Filling>| {
            let request = NewRequest {
                chat,
                preset: preset.into(),
                runner,
                ..NewRequest::default()
            };
            start(&board, &request, "/srv/app", vec![], 80, 24)
        };
        // 对话：总是写明，命令一样的两个预设不会认错
        let ran = |call: Result<Call>| call.unwrap().params["runner"].clone();
        assert_eq!(
            ran(go("custom-box", true, None))["values"]["image"],
            "node:22"
        );
        assert_eq!(ran(go("claude", true, None))["runner"], "");
        assert_eq!(
            ran(go("claude", true, Some(in_box("a"))))["values"]["image"],
            "a"
        );
        assert_eq!(
            ran(go("custom-box", true, Some(Filling::default())))["runner"],
            ""
        );
        // 终端：登记在会话上
        let ran = |call: Result<Call>| call.unwrap().params["start"]["runner"].clone();
        assert_eq!(
            ran(go("custom-box", false, None))["values"]["image"],
            "node:22"
        );
        assert_eq!(ran(go("claude", false, None)), Value::Null);
        assert_eq!(
            ran(go("custom-box", false, Some(Filling::default()))),
            Value::Null
        );
        // 没填对的不开；只开 shell 的不管
        let err = go("claude", true, Some(in_box(" "))).unwrap_err();
        assert_eq!(err.to_string(), "请填写「镜像」");
        assert!(go("", false, Some(in_box(""))).is_ok());
    }

    #[test]
    fn 序号_取没用过的最小的() {
        let keys = vec![
            task::term_key("/srv/app", 1),
            task::term_key("/srv/app", 3),
            task::term_key("/srv/other", 2),
        ];
        assert_eq!(next_number(&keys, "/srv/app"), 2);
        assert_eq!(next_number(&keys, "/srv/app/"), 2);
        assert_eq!(next_number(&keys, "/srv/new"), 1);
        let keys = vec![task::term_key("C:/Work/App", 1)];
        assert_eq!(next_number(&keys, "c:\\work\\app"), 2, "Windows 不分大小写");
    }

    #[test]
    fn 自定义命令_换好变量_不再让主机换() {
        let mut store = Store::default();
        let custom = |id: &str, name: &str, command: &str, places, background| Preset {
            id: id.into(),
            name: name.into(),
            command: command.into(),
            resume: String::new(),
            icon: "play".into(),
            hue: None,
            shown: true,
            places,
            background,
            program: String::new(),
            home: String::new(),
            runner: None,
        };
        let review = custom(
            "custom-review",
            "评审",
            "claude \"评审 $sha 在 $branch\"",
            vec![preset::Place::Commit],
            false,
        );
        let pull = custom(
            "custom-log",
            "日志",
            "git log -1 $sha",
            vec![preset::Place::Commit, preset::Place::Branch],
            true,
        );
        store.presets = Some(vec![review, pull]);
        let mut board = Board::default();
        board.set_store(store);
        let names = |place| -> Vec<String> {
            (custom_commands(&board, place).into_iter())
                .map(|one| one.preset.name)
                .collect()
        };
        assert_eq!(names("commit"), ["评审", "日志"]);
        assert_eq!(names("branch"), ["日志"]);
        assert!(names("file").is_empty());
        let vars = || CustomVars {
            sha: "abc123".into(),
            // 别人推送的分支名：不能在 shell 里被执行
            branch: "x$(rm)".into(),
            ..CustomVars::default()
        };
        let run = custom_run(
            &board,
            "custom-review",
            vars(),
            "/srv/app",
            vec![],
            80,
            24,
            "linux",
            "",
        )
        .unwrap();
        let CustomRun::Term(call) = run else {
            panic!("{run:?}")
        };
        assert_eq!(call.method, m::TERM_OPEN);
        let start = &call.params["start"];
        assert_eq!(start["name"], "评审");
        let command = start["command"].as_str().unwrap();
        assert!(command.contains("abc123"), "{command}");
        assert!(!command.contains("$sha"), "{command}");
        assert!(call.params["launch"].is_object());
        assert_ne!(call.params["launch"]["repo_vars"], true, "换过的不再换");
        let run = custom_run(
            &board,
            "custom-log",
            vars(),
            "/srv/app",
            vec![],
            80,
            24,
            "windows",
            "",
        )
        .unwrap();
        assert_eq!(
            run,
            CustomRun::Background("git log -1 abc123".into()),
            "后台按 sh 引用"
        );
    }

    #[test]
    fn 终端能选的思考深度() {
        assert_eq!(term_efforts(Program::CODEX, "gpt-6.2-sol")[0], "");
        assert!(term_efforts(Program::AGY, "gemini-4-hydrogen-high").is_empty());
        assert!(term_takes_model(Some(Program::CLAUDE)));
        assert!(!term_takes_model(Some(Program::OPENCODE)));
    }
}
