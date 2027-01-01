//! 新建会话（照电脑版的新建页 `fr-app/src/session_new.rs`）：开成对话还是终端、程序（主机上的预设）、
//! 模型、思考深度、仓库或目录、第一句话。按主机记住上次选的，各预设记各自的模型和思考深度。
//!
//! - 对话：运行 Claude Code、Codex、OpenCode、Antigravity CLI 的预设才能开（kuaid 直接驱动）；模型、
//!   思考深度、模式列程序报的（`chat.caps`）。
//! - 终端：照预设开，命令照定时任务的拼法（[`task::compose`]）带上模型、思考深度；写了第一句话的由
//!   kuaid 在程序起来后输入。不选预设是只开 shell。
//! - 不选仓库：请主机建一个临时目录。会话的名字（键）取这个目录里没用过的最小序号，终端和对话一起排。
//!
//! 要问主机的都会等一会儿，在 Kotlin 的 IO 线程上调。

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fr_channel::{Channel, Connection, TermItem, UploadItem, UploadSource};
use fr_core::agent::{self, NewImage};
use fr_core::i18n::tr;
use fr_core::preset::{self, Preset};
use fr_core::program::Program;
use fr_core::protocol::{SessionStart, TermLaunch, TermOpen};
use fr_core::quota;
use fr_core::runners::Picked;
use fr_core::session_name::split_key;
use fr_core::store::Op;
use fr_core::task::{self, Confirm, next_number};
use fr_core::tasks::{ModelAsk, SessionDirAsk};
use fr_core::term_link::within;
use fr_core::tf;
use fr_front::pick::{self, AiNow, AiSeat, AiSource, PickOffer};
use fr_front::runner::{self, RunnerLook, RunnerMark, Runners, Runs};
use fr_front::task_edit::Filling;
use futures::{Stream, StreamExt as _};
use serde::{Deserialize, Serialize};

use crate::app::{Core, CoreError};
use crate::board::{Board, RepoView, Tool, tool_named};
use crate::chat::{CommandView, ImageInput, ModeView, command_view};
use crate::send::{self, SendFile, SendListener, SendStop};
use crate::ssh::runtime;

/// 记住上次选的（各主机）
const FORMS_FILE: &str = "forms.json";
/// 开好以后等会话出现在列表里，最多这么久
const LISTED: Duration = Duration::from_secs(5);
/// 记几个用过的仓库、目录
const RECENT: usize = 40;

/// 新建页的选项和上次选的。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct NewForm {
    /// 主机上的预设，按排的先后（隐藏了的不列）
    pub presets: Vec<PresetView>,
    pub repos: Vec<RepoView>,
    /// 选仓库的部件要的
    pub offer: PickOffer,
    /// 上次选的预设；空着是只开 shell
    pub preset: String,
    /// 上次选的仓库或目录；空着是不选仓库
    pub dir: String,
    /// 最近开过会话的仓库、目录，近的在前：转台照它排
    pub recent: Vec<String>,
    /// 上次在各种运行环境里填的（「插件/编号」→ 各格）：换过去先填上
    pub boxes: HashMap<String, HashMap<String, String>>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PresetView {
    pub id: String,
    pub name: String,
    pub tool: Tool,
    /// 能开成对话
    pub chat: bool,
    /// 开成终端时能选模型、思考深度
    pub term_model: bool,
    /// 上次开对话、终端时选的（空的是默认）
    pub chat_pick: Pick,
    pub term_pick: Pick,
    /// 预设选的运行环境；在主机上运行的没有
    pub runner: Option<RunnerMark>,
    /// 只能在主机上运行的原因；空的放得进运行环境
    pub bound: String,
    /// 在运行环境里开不成对话的原因；空的能
    pub no_chat: String,
    /// 程序的名字（「正在启动 …」）；不认识的是空的
    pub program: String,
}

/// 新建页「运行环境」选到哪了。没动过的（照预设）没有这一份。
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct RunnerNow {
    /// 「插件/编号」；空的是主机
    pub key: String,
    /// 各格里写着的；没动过的没有
    pub typed: Option<HashMap<String, String>>,
}

impl From<RunnerNow> for Filling {
    fn from(now: RunnerNow) -> Filling {
        Filling {
            key: now.key,
            typed: now.typed.map(|typed| typed.into_iter().collect()),
            ..Filling::default()
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Pick {
    pub model: String,
    pub effort: String,
    /// 权限模式（只有对话有）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[uniffi(default = "")]
    pub mode: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[uniffi(default = "")]
    pub tier: String,
}

/// 对话里的第一排。
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct TalkSeats {
    pub seats: Vec<AiSeat>,
    /// 会话自己是哪一个
    pub own: String,
}

/// 一个预设能选的。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ModelChoices {
    /// 有哪些模型、思考深度、速度，交给 [`crate::pick::ai_look`]
    pub source: String,
    /// 能选的权限模式（开对话、程序能切的有两种以上时）；`mode`：没选时用的，照预设的命令、说不出是哪种的
    /// 是空的
    pub modes: Vec<ModeView>,
    pub mode: String,
    /// 程序自己的命令、技能（对话）：第一句里打 `/`、`$` 列的
    pub commands: Vec<CommandView>,
    /// 主机存了一阵的，正在重问：先照这个列，再带 `wait` 问一次
    pub stale: bool,
}

impl ModelChoices {
    pub(crate) fn of(source: &AiSource) -> ModelChoices {
        ModelChoices {
            source: crate::pick::text(source),
            modes: Vec::new(),
            mode: String::new(),
            commands: Vec::new(),
            stale: false,
        }
    }
}

/// 权限模式照读到的列表画什么、发什么。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ModeLook {
    /// 发出去的，开成以后也记它
    pub send: String,
    /// 「模式」一行写的（程序能切的有两种以上时）；编号是空的写「按预设」
    pub shown: Option<ModeView>,
}

/// 程序的订阅额度（电脑版左栏底部那一份）。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct QuotaView {
    pub windows: Vec<QuotaWindow>,
    /// 最早的一档什么时候重置（1970 年以来的秒数）；不知道是 0
    pub resets: u64,
    /// 最近一次没读到的原因；上面是之前读到的
    pub error: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct QuotaWindow {
    /// 「5 小时」「本周」
    pub label: String,
    /// 用了百分之多少
    pub used: u8,
}

/// 这台主机上各个订阅的额度（首页的「额度」）。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct QuotaBoard {
    /// 一个订阅一行，按预设的先后；没装、没登录的不列
    pub rows: Vec<QuotaRow>,
    /// 多久以前读的（秒）：各行里最久的；刚读的是 0。这次没读到的行不算（它自己写着原因），都没读到时才算
    pub age: u64,
    /// 主机上一共有几个订阅：只问一个会话的时，比 `rows` 多
    pub total: u32,
}

/// 一个订阅。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct QuotaRow {
    /// 用它的预设的名称（几个预设是同一个订阅的写第一个）
    pub name: String,
    pub tool: Tool,
    /// 订阅（Max、Pro）；没报是空的
    pub plan: String,
    /// 双圈：外圈是 5 小时那一档，内圈是本周，各用了百分之多少（[`quota::span_used`]）；没有那一档的空着
    pub outer: Option<u8>,
    pub inner: Option<u8>,
    /// 各档
    pub windows: Vec<QuotaSpan>,
    /// 「额外用量」一行写什么；没有的是空的
    pub extra: String,
    /// 有几张重置卡；没有这回事的是 None
    pub cards: Option<u32>,
    /// 最早的那张什么时候到期（1970 年以来的秒数）；不知道是 0
    pub cards_until: u64,
    /// 重置卡要在会话里用的：怎么用；别的是空的
    pub cards_hint: String,
    /// 重置卡在这里能用（[`crate::app::Core::use_reset_card`]）时，用之前确认的话；不能用是空的
    pub cards_ask: String,
    /// 用一张时交给它的
    pub cards_from: String,
    /// 最近一次没读到的原因；上面是之前读到的
    pub error: String,
}

/// 一档。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct QuotaSpan {
    /// 前面的小标题：从这一行起是只算哪组模型的；没有的是空的
    pub head: String,
    /// 「5 小时」「本周」「本周（Fable）」
    pub label: String,
    pub used: u8,
    /// 什么时候重置（1970 年以来的秒数）；不知道是 0
    pub resets: u64,
    /// 画成双圈里的哪一圈
    pub ring: QuotaRing,
}

/// 一档画在双圈的哪一圈。
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum QuotaRing {
    Outer,
    Inner,
    /// 不在圈里：每天、每月的，另有不分模型的一档时只算某个模型的
    Off,
}

/// 能接手的一个预设（会话菜单的「转交」）。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct HandoffChoice {
    pub id: String,
    /// 内置的写程序名，别的写预设名
    pub name: String,
    pub tool: Tool,
    /// 「本周额度已用 34%」；没问、没读到是空的
    pub used: String,
}

/// 「开始」。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct NewRequest {
    pub chat: bool,
    /// 预设；空着是只开 shell（只能开终端）
    pub preset: String,
    pub model: String,
    pub effort: String,
    /// 权限模式（对话）；空着是 `ModelChoices::mode`
    #[uniffi(default = "")]
    pub mode: String,
    /// 速度（对话）；空着照程序的设置
    #[uniffi(default = "")]
    pub tier: String,
    /// 仓库或目录；空着是不选仓库
    pub dir: String,
    /// 第一句话（可以空）
    pub text: String,
    /// 运行环境：没动过的照预设
    #[uniffi(default = None)]
    pub runner: Option<RunnerNow>,
}

/// 一台主机上记着的。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct HostForm {
    #[serde(default)]
    preset: String,
    #[serde(default)]
    dir: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    recent: Vec<String>,
    #[serde(default)]
    chat_picks: BTreeMap<String, Pick>,
    #[serde(default)]
    term_picks: BTreeMap<String, Pick>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    boxes: HashMap<String, HashMap<String, String>>,
}

impl HostForm {
    /// 记住开 `request` 时选的模型、思考深度、模式。
    fn keep_pick(&mut self, request: &NewRequest, chat: bool) {
        if request.preset.is_empty() {
            return;
        }
        let when_chat = |text: &String| match chat {
            true => text.clone(),
            false => String::new(),
        };
        let pick = Pick {
            model: request.model.clone(),
            effort: request.effort.clone(),
            mode: when_chat(&request.mode),
            tier: when_chat(&request.tier),
        };
        let picks = match chat {
            true => &mut self.chat_picks,
            false => &mut self.term_picks,
        };
        match pick == Pick::default() {
            true => drop(picks.remove(&request.preset)),
            false => drop(picks.insert(request.preset.clone(), pick)),
        }
    }

    /// 记下开过会话的仓库、目录，最近的在前；不选仓库的不记。
    fn keep_recent(&mut self, dir: &str) {
        if dir.is_empty() {
            return;
        }
        self.recent.retain(|one| one != dir);
        self.recent.insert(0, dir.to_string());
        self.recent.truncate(RECENT);
    }

    /// 记住这次在运行环境里填的。
    fn keep_box(&mut self, now: Option<&RunnerNow>) {
        if let Some(now) = now.filter(|now| !now.key.is_empty())
            && let Some(typed) = &now.typed
        {
            self.boxes.insert(now.key.clone(), typed.clone());
        }
    }
}

fn load_forms(dir: &Path) -> HashMap<String, HostForm> {
    std::fs::read(dir.join(FORMS_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_forms(dir: &Path, forms: &HashMap<String, HostForm>) {
    if let Ok(bytes) = serde_json::to_vec_pretty(forms)
        && let Err(err) = std::fs::write(dir.join(FORMS_FILE), bytes)
    {
        log::warn!("New session: could not save last selection: {err}");
    }
}

/// 程序 `agent` 在 `runner` 里开不开得成对话；开不成的开成终端。
fn can_chat(agent: Option<Program>, runner: Option<&Picked>) -> bool {
    let inside = runner.is_some_and(|runner| !runner.runner.is_empty());
    agent.is_some() && !(inside && !runner::no_chat(agent).is_empty())
}

/// 新建页列哪些预设：显示着的，右键菜单里在后台跑的不算。
fn listed(presets: Vec<Preset>) -> Vec<Preset> {
    presets
        .into_iter()
        .filter(|preset| preset.shown && !preset.background)
        .collect()
}

/// 开成终端时能不能指定模型、思考深度（[`Program::term_model`]，同电脑版）。
fn term_takes_model(program: Option<Program>) -> bool {
    program.is_some_and(Program::term_model)
}

/// 开对话选着权限模式 `mode`，读到的列表是 `list`：画什么、发什么。程序没有的不发；还没读到的说不准，照记着的发、
/// 照记着的写，不能当成没选：那样「每次询问」会变成程序先用的「完全访问」。
#[uniffi::export]
pub fn settle_mode(mode: String, list: Option<ModelChoices>) -> ModeLook {
    let Some(list) = list else {
        return ModeLook {
            shown: Some(mode_named(&mode)),
            send: mode,
        };
    };
    let has = |id: &str| list.modes.iter().find(|mode| mode.id == id).cloned();
    let picked = has(&mode);
    ModeLook {
        send: (picked.as_ref()).map_or(String::new(), |mode| mode.id.clone()),
        shown: (list.modes.len() > 1).then(|| {
            picked
                .or_else(|| has(&list.mode))
                .unwrap_or_else(|| mode_named(""))
        }),
    }
}

/// 会话 `info` 用的预设在第一排里是哪一个、第一排列哪些（[`pick::talk_seats`]）。
fn talk_seats(board: &Board, session: &str, program: &str) -> TalkSeats {
    let presets: Vec<Preset> = (board.presets().into_iter())
        .filter(|preset| preset.shown && preset.chat_program(board.machine()).is_some())
        .collect();
    let start = board.info(session).and_then(|info| info.start.as_ref());
    let (seats, own) = pick::talk_seats(
        &presets,
        start.map(|start| (start.name.as_str(), start.command.as_str())),
        Program::by_id(program).unwrap_or(Program::OTHER),
        |_| None,
    );
    TalkSeats { seats, own }
}

/// 预设 `preset` 的模型从哪读：没读到时列的，和开成终端时要不要去主机上读（对话都要）。
fn known_models(machine: &str, preset: &Preset, chat: bool) -> AiSource {
    let program = Program::with_args_on(machine, &preset.run());
    match program.filter(|program| program.term_model()) {
        _ if chat => AiSource::Caps {
            caps: Box::default(),
            live: false,
        },
        Some(program) => AiSource::Known {
            program: program.id.to_string(),
        },
        None => AiSource::None,
    }
}

/// 只知道编号的模式。
fn mode_named(id: &str) -> ModeView {
    let name = fr_core::agent_view::mode_text(id).map_or(id, |mode| tr(mode.name));
    ModeView {
        id: id.to_string(),
        name: name.to_string(),
        about: String::new(),
    }
}

/// 开一个终端，拿到编号就放下流：会话留着，界面另外接上。
pub(crate) async fn open_term(
    conn: &fr_channel::Connection,
    open: &TermOpen,
) -> anyhow::Result<String> {
    let open = TermOpen {
        quiet: true,
        ..open.clone()
    };
    let mut stream = conn.term_open(&open);
    while let Some(item) = stream.next().await {
        if let TermItem::Opened { term, .. } = item? {
            return Ok(term);
        }
    }
    anyhow::bail!(tr("会话启动失败").to_string())
}

/// 思考深度写成字（空的是默认）。
#[uniffi::export]
pub fn effort_name(level: String) -> String {
    fr_core::task_text::effort_label(&level)
}

#[uniffi::export]
impl Core {
    /// 新建页要的：预设、仓库、上次选的。`chat`：先开成对话（设置里的默认显示）。主机还没连上过
    /// （不知道预设）是 None。
    pub fn new_form(&self, host: String, chat: bool) -> Option<NewForm> {
        let form = load_forms(&self.inner.dir)
            .remove(&host)
            .unwrap_or_default();
        self.inner.read_board(&host, |board| {
            let presets = listed(board.presets());
            let runners = Runners::of(board.machine());
            let views: Vec<PresetView> = presets
                .iter()
                .map(|preset| PresetView {
                    runner: runners.mark(preset.runner.as_ref()),
                    bound: runner::only_host(&Runs::Preset(preset), board.windows()),
                    no_chat: runner::no_chat(preset.chat_program(board.machine())),
                    program: (preset.chat_program(board.machine()))
                        .map(|agent| agent.label().to_string())
                        .unwrap_or_default(),
                    id: preset.id.clone(),
                    name: preset.name.clone(),
                    tool: tool_named(&preset::program_of(&preset.run())).unwrap_or(Tool::Command),
                    chat: preset.chat_program(board.machine()).is_some(),
                    term_model: term_takes_model(Program::with_args_on(
                        board.machine(),
                        &preset.run(),
                    )),
                    chat_pick: form.chat_picks.get(&preset.id).cloned().unwrap_or_default(),
                    term_pick: form.term_picks.get(&preset.id).cloned().unwrap_or_default(),
                })
                .collect();
            let preset = first_preset(&views, &form.preset, chat);
            // 记着的目录：仓库还在，或者是别的目录（主机上可能还在，开的时候再说）
            let dir = match form.dir.is_empty() || fr_core::protocol::is_session_dir(&form.dir) {
                true => String::new(),
                false => form.dir.clone(),
            };
            NewForm {
                presets: views,
                offer: pick::repos(board),
                repos: board.repo_views(),
                preset,
                dir,
                recent: form.recent,
                boxes: form.boxes,
            }
        })
    }

    /// 新建页「运行环境」一项画什么（[`RunnerLook::shown`] 是假的不画）。`now`：填到哪了；`dir`：仓库、目录，
    /// 空着是临时目录。
    pub fn new_runner(
        &self,
        host: String,
        preset: String,
        now: Option<RunnerNow>,
        dir: String,
    ) -> RunnerLook {
        let now = now.map(Filling::from);
        let look = |board: &Board| {
            let preset = board.presets().into_iter().find(|one| one.id == preset);
            runner::look_new(board, preset.as_ref(), now.as_ref(), &dir, false)
        };
        self.inner.read_board(&host, look).unwrap_or_default()
    }

    /// 预设能选的模型：开对话列程序报的，开终端列主机上读到的（Claude Code 是内置的别名）。`refresh`：不用主机存着
    /// 的；`wait`：上次回的是旧的（[`ModelChoices::stale`]），等主机重问完。
    pub fn models(
        &self,
        host: String,
        preset: String,
        chat: bool,
        refresh: bool,
        wait: bool,
    ) -> Result<ModelChoices, CoreError> {
        let (conn, preset) = self.target(&host, &preset)?;
        let preset = preset.ok_or_else(|| failed(tr("未选择程序")))?;
        let machine = &conn.hello.machine;
        if chat {
            let agent = (preset.chat_program(machine))
                .ok_or_else(|| failed(tr("此程序只能在终端中运行")))?;
            let ask = agent::CapsAsk {
                agent,
                command: preset.chat_command(),
                refresh,
                wait,
            };
            let agent::CapsReply { mut caps, stale } = runtime().block_on(conn.agent_caps(&ask))?;
            let modes: Vec<_> = (fr_core::agent_view::MODES.iter())
                .filter(|mode| caps.modes.iter().any(|m| m.id == mode.id))
                .map(|mode| crate::chat::mode_view(agent, mode.id))
                .collect();
            let (modes, mode) = match modes.len() > 1 {
                true => (modes, agent::open_mode(&caps.modes).to_string()),
                false => (Vec::new(), String::new()),
            };
            let commands = caps.commands.iter().map(command_view).collect();
            caps.commands.clear();
            let source = AiSource::Caps {
                caps: Box::new(caps),
                live: false,
            };
            return Ok(ModelChoices {
                modes,
                mode,
                commands,
                stale,
                ..ModelChoices::of(&source)
            });
        }
        let known = known_models(machine, &preset, false);
        let AiSource::Known { program } = &known else {
            return Ok(ModelChoices::of(&known));
        };
        if !Program::by_id(program).is_some_and(Program::lists_models) {
            return Ok(ModelChoices::of(&known));
        }
        let ask = ModelAsk {
            command: preset.run(),
            refresh,
            wait,
        };
        let list = runtime().block_on(conn.task_models(&ask))?;
        let program = program.clone();
        Ok(ModelChoices {
            stale: list.stale,
            ..ModelChoices::of(&AiSource::List { program, list })
        })
    }

    /// 还没读到 [`Core::models`] 时、没读成时列的。
    pub fn models_known(&self, host: String, preset: String, chat: bool) -> String {
        let source = self.inner.read_board(&host, |board| {
            let preset = board.presets().into_iter().find(|one| one.id == preset)?;
            Some(known_models(board.machine(), &preset, chat))
        });
        crate::pick::text(&source.flatten().unwrap_or(AiSource::None))
    }

    /// 新建页的第一排：显示着的预设，最后是只开终端。`inside`：选着运行环境，命令放不进去的写明原因。
    pub fn new_seats(&self, host: String, chat: bool, inside: bool) -> Vec<AiSeat> {
        let seats = |board: &Board| {
            let presets = listed(board.presets());
            let mut seats = pick::seats(&presets, |_| None, chat, true);
            if inside {
                for (seat, preset) in seats.iter_mut().zip(&presets) {
                    seat.why = runner::only_host(&Runs::Preset(preset), board.windows());
                }
            }
            seats
        };
        self.inner.read_board(&host, seats).unwrap_or_default()
    }

    /// 对话里的第一排（能接手的预设），和会话自己是哪一个。`program`：会话里的程序。
    pub fn talk_seats(&self, host: String, session: String, program: String) -> TalkSeats {
        (self.inner)
            .read_board(&host, |board| talk_seats(board, &session, &program))
            .unwrap_or_default()
    }

    /// 新建页给预设 `preset` 开对话时记下的。
    pub fn kept_pick(&self, host: String, preset: String) -> Pick {
        (load_forms(&self.inner.dir).remove(&host))
            .and_then(|mut form| form.chat_picks.remove(&preset))
            .unwrap_or_default()
    }

    /// 预设运行的程序的订阅额度；这台主机上查不了它的额度的是 None。
    pub fn quota(&self, host: String, preset: String) -> Result<Option<QuotaView>, CoreError> {
        let (conn, chosen) = self.target(&host, &preset)?;
        let Some(chosen) = chosen else {
            return Ok(None);
        };
        let machine = &conn.hello.machine;
        if quota::of(machine, &chosen.run()).is_none() {
            return Ok(None);
        }
        let presets = self
            .inner
            .read_board(&host, |board| board.presets())
            .unwrap_or_default();
        let ask = quota::QuotaAsk {
            sources: quota::sources(machine, &presets),
            refresh: false,
        };
        let got = runtime().block_on(conn.agent_quota(&ask))?;
        let Some(account) = got
            .accounts
            .iter()
            .find(|account| account.name == chosen.name || account.also.contains(&chosen.name))
        else {
            return Ok(None);
        };
        Ok(Some(QuotaView {
            windows: account
                .windows
                .iter()
                .map(|window| QuotaWindow {
                    label: quota::window_label(window),
                    used: window.used,
                })
                .collect(),
            resets: account
                .windows
                .iter()
                .filter_map(|window| window.resets)
                .min()
                .unwrap_or(0),
            error: account.error.clone(),
        }))
    }

    /// 这台主机上各个订阅的额度；`refresh` 时主机不用存着的、都重新读。没有能查额度的预设时没有行。
    pub fn quotas(&self, host: String, refresh: bool) -> Result<QuotaBoard, CoreError> {
        let (conn, _) = self.target(&host, "")?;
        let presets = self
            .inner
            .read_board(&host, |board| board.presets())
            .unwrap_or_default();
        let sources = quota::sources(&conn.hello.machine, &presets);
        if sources.is_empty() {
            return Ok(quota_board(&quota::Quota::default()));
        }
        let ask = quota::QuotaAsk { sources, refresh };
        Ok(quota_board(&runtime().block_on(conn.agent_quota(&ask))?))
    }

    /// 用掉一张重置卡，`from` 是 [`QuotaRow::cards_from`]。没重置的回原因，重置了是空的。
    pub fn use_reset_card(&self, host: String, from: String) -> Result<String, CoreError> {
        let (conn, _) = self.target(&host, "")?;
        let ask = serde_json::from_str(&from).map_err(anyhow::Error::from)?;
        let reset = runtime().block_on(conn.quota_reset(&ask))?;
        Ok(match reset.done {
            true => String::new(),
            false => reset.note,
        })
    }

    /// 会话用的那个订阅的额度，只有这一行（同电脑版收起时的那一行）；没读到的写它自己的原因，不拿别的顶。不是 AI
    /// 程序的、查不了它的额度的没有行。
    pub fn session_quota(
        &self,
        host: String,
        session: String,
        refresh: bool,
    ) -> Result<QuotaBoard, CoreError> {
        let (conn, _) = self.target(&host, "")?;
        let machine = &conn.hello.machine;
        let read = self.inner.read_board(&host, |board| {
            let using = board
                .info(&session)
                .map(|info| quota::Using::of_info(machine, info));
            (using.flatten(), board.presets())
        });
        let Some((Some(using), presets)) = read else {
            return Ok(quota_board(&quota::Quota::default()));
        };
        let sources = quota::sources(machine, &presets);
        let got = match sources.is_empty() {
            true => quota::Quota::default(),
            false => {
                let ask = quota::QuotaAsk { sources, refresh };
                runtime().block_on(conn.agent_quota(&ask))?
            }
        };
        let total = got.accounts.len() as u32;
        let own = quota_board(&own_quota(got, &using));
        Ok(QuotaBoard {
            total: total.max(own.total),
            ..own
        })
    }

    /// 开始：开好会话、等它出现在列表里，返回它的编号；传文件时点了取消（`stop`）的不开，返回空的。记住
    /// 这次选的。`images`、`files`：随首条消息带的，见 [`pack`]；只开 shell 的没有。
    pub fn start_session(
        &self,
        host: String,
        mut request: NewRequest,
        images: Vec<ImageInput>,
        files: Vec<SendFile>,
        stop: Arc<SendStop>,
        listener: Arc<dyn SendListener>,
    ) -> Result<String, CoreError> {
        let files = send::open(files);
        let (conn, preset) = self.target(&host, &request.preset)?;
        // 「其他目录」里可以写 `~`：换成完整路径，会话的名字、登记的仓库照它写
        if !request.dir.is_empty() {
            request.dir = fr_core::clone::host_dir(&request.dir, &conn.hello);
        }
        let now = request.runner.clone().map(Filling::from);
        let runner = (self.inner)
            .read_board(&host, |board| {
                runner::pick_new(board, preset.as_ref(), now.as_ref())
            })
            .unwrap_or(Ok(None))
            .map_err(|reason| failed(&reason))?;
        let agent = (preset.as_ref()).and_then(|preset| preset.chat_program(&conn.hello.machine));
        let chat = request.chat && can_chat(agent, runner.as_ref());
        let command = preset
            .as_ref()
            .map(|preset| preset.run())
            .unwrap_or_default();
        let text = request.text.trim().to_string();
        // 序号终端和对话一起排：`term.list` 只有终端，对话会话照列表里的算（同电脑版）
        let listed = self
            .inner
            .read_board(&host, |board| board.keys())
            .unwrap_or_default();
        let opened: anyhow::Result<Option<String>> = runtime().block_on(async {
            let put = |name: &str, source| conn.upload(name, source);
            let with = (images, files);
            let Some((text, images)) = pack(chat, &text, with, &stop, put, &*listener).await?
            else {
                return Ok(None);
            };
            // 不选仓库：请主机建一个临时目录（照主机报的写，Windows 上也是正斜杠）
            let dir = match request.dir.is_empty() {
                true => {
                    let ask = SessionDirAsk {
                        command: command.clone(),
                    };
                    conn.session_dir(&ask).await?.path.replace('\\', "/")
                }
                false => request.dir.clone(),
            };
            let mut keys: Vec<String> = conn
                .term_list()
                .await?
                .into_iter()
                .map(|info| info.key)
                .collect();
            keys.extend(listed);
            let key = task::term_key(&dir, next_number(&keys, &dir));
            if let (true, Some(agent)) = (chat, agent) {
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
                    // 总是写明：主机按命令找预设，两个预设的命令一样时会认错
                    runner: Some(runner.unwrap_or_else(Picked::none)),
                    text,
                    images,
                    ..agent::Open::default()
                };
                let id = conn.agent_open(&open).await?.id;
                self.inner
                    .begun(&host, (id.clone(), agent, open.text.clone()));
                return Ok(Some(id));
            }
            let program = Program::with_args_on(&conn.hello.machine, &command);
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
                prompt: text,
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
            let (cols, rows) = crate::term::last_view();
            let open = TermOpen {
                key,
                cwd: dir,
                cols,
                rows,
                launch,
                start,
                ..TermOpen::default()
            };
            Ok(Some(open_term(&conn, &open).await?))
        });
        let Some(id) = opened? else {
            return Ok(String::new());
        };
        log::info!(
            "New session: opened {id} ({})",
            if chat { "chat" } else { "terminal" }
        );
        self.remember(&host, &request, chat);
        self.await_listed(&host, &id);
        if !request.dir.is_empty() {
            self.recognize_dir(&host, &conn, request.dir);
        }
        Ok(id)
    }

    /// 能接手的预设：能开成对话的、没隐藏的，按排的先后。`quota` 时带上额度（要问主机，慢一些）。
    pub fn handoff_choices(
        &self,
        host: String,
        quota: bool,
    ) -> Result<Vec<HandoffChoice>, CoreError> {
        let (conn, _) = self.target(&host, "")?;
        let presets = (self.inner)
            .read_board(&host, |board| board.presets())
            .unwrap_or_default();
        let sources = quota::sources(&conn.hello.machine, &presets);
        let got = match quota && !sources.is_empty() {
            true => {
                let ask = quota::QuotaAsk {
                    sources,
                    refresh: false,
                };
                runtime().block_on(conn.agent_quota(&ask))?
            }
            false => quota::Quota::default(),
        };
        Ok(handoff_choices(&conn.hello.machine, presets, &got))
    }

    /// 转交：在会话 `session` 所在的仓库（目录）用预设 `preset` 开新的对话会话，带上它的对话，原会话保留。
    /// 模型、思考深度、速度照 `picked`，没给的和模式一样，照新建页给这个预设记下的。等新会话出现在列表里，返回它的
    /// 编号。
    pub fn hand_off(
        &self,
        host: String,
        session: String,
        preset: String,
        picked: Option<AiNow>,
    ) -> Result<String, CoreError> {
        let kept = self.kept_pick(host.clone(), preset.clone());
        let pick = match picked {
            Some(now) => Pick {
                model: now.model,
                effort: now.effort,
                tier: now.tier,
                ..kept
            },
            None => kept,
        };
        let (conn, preset) = self.target(&host, &preset)?;
        let preset = preset.ok_or_else(|| failed(tr("未选择程序")))?;
        let agent = (preset.chat_program(&conn.hello.machine))
            .ok_or_else(|| failed(tr("此程序只能在终端中运行")))?;
        let (dir, listed) = (self.inner)
            .read_board(&host, |board| {
                let info = board.info(&session)?;
                let dir = match split_key(&info.key).0 {
                    "" => &info.cwd,
                    dir => dir,
                };
                Some((dir.replace('\\', "/"), board.keys()))
            })
            .flatten()
            .ok_or_else(|| failed(tr("会话已结束")))?;
        let opened: anyhow::Result<String> = runtime().block_on(async {
            let terms = conn.term_list().await?;
            let mut keys: Vec<String> = terms.into_iter().map(|info| info.key).collect();
            keys.extend(listed);
            let open = agent::Open {
                agent,
                command: preset.chat_command(),
                key: task::term_key(&dir, next_number(&keys, &dir)),
                cwd: dir,
                model: pick.model,
                effort: pick.effort,
                mode: pick.mode,
                tier: pick.tier,
                runner: preset.chat_runner(),
                from: session.clone(),
                ..agent::Open::default()
            };
            Ok(conn.agent_open(&open).await?.id)
        });
        let id = opened?;
        log::info!("Handed off {session} to preset {}, opened {id}", preset.id);
        self.await_listed(&host, &id);
        Ok(id)
    }
}

/// 主机 `host` 上转交菜单的各项：能开成对话的预设，`got` 是问到的额度。
fn handoff_choices(host: &str, presets: Vec<Preset>, got: &quota::Quota) -> Vec<HandoffChoice> {
    let used = |name: &String| {
        (got.accounts.iter())
            .find(|account| account.name == *name || account.also.contains(name))
            .and_then(|account| quota::span_used(account, true))
            .map(|used| tf!("{window}额度已用 {n}%", window = tr("本周"), n = used))
    };
    (presets.into_iter())
        .filter(|preset| preset.shown && preset.chat_program(host).is_some())
        .map(|preset| HandoffChoice {
            used: used(&preset.name).unwrap_or_default(),
            name: preset.shown_name(true),
            tool: tool_named(&preset::program_of(&preset.run())).unwrap_or(Tool::Command),
            id: preset.id,
        })
        .collect()
}

impl Core {
    /// 等新开的会话 `id` 出现在列表里：会话页的标题、图标照列表里的。
    pub(crate) fn await_listed(&self, host: &str, id: &str) {
        let until = Instant::now() + LISTED;
        while Instant::now() < until {
            let listed = (self.inner)
                .read_board(host, |board| board.info(id).is_some())
                .unwrap_or(true);
            if listed {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// 会话开在「其他目录」里：那个目录自己就是仓库、列表里还没有的话登记进去（没加入工作区的那一组），
    /// 电脑上才看得到它的分支、改动、Git 页。别的仓库的工作树、列表里的仓库里面的不登记（同电脑版
    /// `recognize_dir`）。
    fn recognize_dir(&self, host: &str, conn: &Arc<Connection>, dir: String) {
        let inside = |repo: &RepoView| within(&repo.path, &dir).is_some();
        let listed = (self.inner).read_board(host, |board| {
            (board.repo_views().iter()).any(|repo| repo.listed && inside(repo))
        });
        if listed.unwrap_or(true) {
            return;
        }
        let conn = conn.clone();
        runtime().spawn(async move {
            let found = Channel::Remote(conn.clone()).repo_locate(&dir).await;
            let own = found.is_ok_and(|found| {
                let root = found.root.as_deref().unwrap_or_default();
                !found.worktree && within(root, &dir).is_some_and(|rest| rest.is_empty())
            });
            if own && let Err(err) = conn.state_apply(vec![Op::AddRepo { path: dir }]).await {
                log::warn!("Could not add to repository list: {err:#}");
            }
        });
    }

    /// 这台的连接和选的预设（只开 shell 是 None）。
    fn target(
        &self,
        host: &str,
        preset: &str,
    ) -> Result<(Arc<Connection>, Option<Preset>), CoreError> {
        let conn = self
            .inner
            .conn_of(host)
            .ok_or_else(|| failed(tr("主机未连接")))?;
        if preset.is_empty() {
            return Ok((conn, None));
        }
        let found = self
            .inner
            .read_board(host, |board| {
                board.presets().into_iter().find(|p| p.id == preset)
            })
            .flatten()
            .ok_or_else(|| failed(tr("未找到预设")))?;
        Ok((conn, Some(found)))
    }

    /// 记住这次选的：预设、仓库，这个预设的模型、思考深度、模式。
    fn remember(&self, host: &str, request: &NewRequest, chat: bool) {
        let mut forms = load_forms(&self.inner.dir);
        let form = forms.entry(host.to_string()).or_default();
        form.preset = request.preset.clone();
        form.dir = request.dir.clone();
        form.keep_recent(&request.dir);
        form.keep_box(request.runner.as_ref());
        form.keep_pick(request, chat);
        save_forms(&self.inner.dir, &forms);
    }
}

/// 新建页先选哪个预设：上次选的（`last`）。它删了，或者要开对话（`chat`）而它开不成：对话换成第一个能开的，
/// 终端换成只开 shell。
fn first_preset(views: &[PresetView], last: &str, chat: bool) -> String {
    let fits = |view: &&PresetView| !chat || view.chat;
    let last = views.iter().filter(fits).find(|view| view.id == last);
    last.or_else(|| views.iter().find(|view| chat && view.chat))
        .map(|view| view.id.clone())
        .unwrap_or_default()
}

fn failed(reason: &str) -> CoreError {
    CoreError::Failed {
        reason: reason.to_string(),
    }
}

/// 只留 `using` 这个会话用的那个订阅（[`quota::line`]）。
fn own_quota(got: quota::Quota, using: &quota::Using) -> quota::Quota {
    let account = match quota::line(&got.accounts, &got.missed, Some(using)) {
        quota::Line::Read(at) => got.accounts[at].clone(),
        quota::Line::Missed(account) => account,
    };
    quota::Quota {
        accounts: vec![account],
        missed: Vec::new(),
        ..got
    }
}

/// `quota.get` 问到的排成行。
fn quota_board(got: &quota::Quota) -> QuotaBoard {
    let rows: Vec<QuotaRow> = (got.accounts.iter())
        .map(|account| QuotaRow {
            name: account.name.clone(),
            tool: Tool::of(account.program),
            plan: account.plan.clone(),
            outer: quota::span_used(account, false),
            inner: quota::span_used(account, true),
            windows: (quota::rows(account).into_iter())
                .map(|row| QuotaSpan {
                    head: row.head.to_string(),
                    label: row.label,
                    used: row.window.used,
                    resets: row.window.resets.unwrap_or(0),
                    ring: match row.ring {
                        Some(quota::Ring::Outer) => QuotaRing::Outer,
                        Some(quota::Ring::Inner) => QuotaRing::Inner,
                        None => QuotaRing::Off,
                    },
                })
                .collect(),
            extra: account.more.extra().unwrap_or_default(),
            cards: account.more.resets_left,
            cards_until: account.more.resets_until.unwrap_or(0),
            cards_hint: account.more.resets_hint().unwrap_or_default(),
            cards_ask: account.reset_ask().unwrap_or_default(),
            cards_from: (account.reset())
                .and_then(|ask| serde_json::to_string(&ask).ok())
                .unwrap_or_default(),
            error: account.error.clone(),
        })
        .collect();
    let age = |fresh: bool| {
        (got.accounts.iter())
            .filter(|account| account.read > 0 && (!fresh || account.error.is_empty()))
            .map(|account| got.now.saturating_sub(account.read))
            .max()
    };
    QuotaBoard {
        age: age(true).or_else(|| age(false)).unwrap_or(0),
        total: rows.len() as u32,
        rows,
    }
}

/// 首条消息带的备好（同电脑版）：对话的图片随话发，文件传到主机、路径接在话后面；终端没有别的给法，图片也
/// 当文件传，排在前面。返回接好的话和要发的图；点了取消的是 None。
async fn pack<S>(
    chat: bool,
    text: &str,
    (images, mut files): (Vec<ImageInput>, send::Opened),
    stop: &SendStop,
    put: impl Fn(&str, UploadSource) -> S,
    listener: &dyn SendListener,
) -> anyhow::Result<Option<(String, Vec<NewImage>)>>
where
    S: Stream<Item = anyhow::Result<UploadItem>> + Unpin,
{
    let images = match chat {
        true => send::images(images),
        false => {
            let as_files =
                (images.into_iter()).map(|image| (image.name, Ok(UploadSource::Bytes(image.data))));
            files.splice(0..0, as_files);
            Vec::new()
        }
    };
    let count = files.len() as u32;
    let put = send::put(files, put, |index, sent, total| {
        listener.progress(index, sent, total);
    });
    match stop.unless(put).await {
        None => Ok(None),
        Some((_, Some(failed))) => Err(anyhow::anyhow!(failed)),
        Some((paths, None)) => {
            listener.progress(count, 0, 0);
            Ok(Some((agent::with_paths(text, &paths), images)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Heard(std::sync::Mutex<Vec<(u32, u64, u64)>>);

    impl SendListener for Heard {
        fn progress(&self, index: u32, sent: u64, total: u64) {
            self.0.lock().unwrap().push((index, sent, total));
        }
    }

    #[test]
    fn 首条消息带的_对话的图片随话发_终端的全传到主机() {
        let stop = SendStop::default();
        let heard = Heard::default();
        // 传上去的内容，按先后
        let sent = std::sync::Mutex::new(Vec::new());
        let go = |chat: bool, text: &str, pictures: &[&str], names: &[&str]| {
            let pictures = (pictures.iter())
                .map(|name| ImageInput {
                    mime: "image/png".into(),
                    data: b"png".to_vec(),
                    name: name.to_string(),
                })
                .collect();
            let files = (names.iter())
                .map(|name| (name.to_string(), Ok(UploadSource::Bytes(b"text".to_vec()))))
                .collect();
            let put = |name: &str, source| {
                let UploadSource::Bytes(bytes) = source else {
                    panic!("都是内存里的");
                };
                sent.lock().unwrap().push(bytes);
                futures::stream::iter(match name {
                    "坏.log" => vec![Err(anyhow::anyhow!("磁盘已满"))],
                    _ => vec![
                        Ok(UploadItem::Progress { sent: 4, total: 4 }),
                        Ok(UploadItem::Done(format!("/drop/{name}"))),
                    ],
                })
            };
            let with = (pictures, files);
            let packed = pack(chat, text, with, &stop, put, &heard);
            futures::executor::block_on(packed).map(|packed| {
                packed.map(|(said, images)| {
                    let images: Vec<_> =
                        images.into_iter().map(|one| (one.name, one.data)).collect();
                    (said, images)
                })
            })
        };
        let heard = || std::mem::take(&mut *heard.0.lock().unwrap());

        let packed = go(true, "看看", &["a.png"], &["n.txt"]).unwrap();
        let picture = ("a.png".to_string(), fr_core::b64::encode(b"png"));
        assert_eq!(packed, Some(("看看\n\n/drop/n.txt".into(), vec![picture])));
        assert_eq!(heard(), [(0, 4, 4), (1, 0, 0)]);
        assert_eq!(std::mem::take(&mut *sent.lock().unwrap()), [b"text"]);

        let packed = go(false, "看看", &["a.png"], &["n.txt"]).unwrap();
        let said = "看看\n\n/drop/a.png\n/drop/n.txt".to_string();
        assert_eq!(packed, Some((said, Vec::new())));
        assert_eq!(heard(), [(0, 4, 4), (1, 4, 4), (2, 0, 0)]);
        assert_eq!(sent.lock().unwrap()[0], b"png", "图片原样传");

        // 没带的话照旧，只有附件的只写路径
        let packed = go(false, "看看", &[], &[]).unwrap();
        assert_eq!(packed, Some(("看看".into(), Vec::new())));
        let packed = go(true, "", &[], &["n.txt"]).unwrap();
        assert_eq!(packed, Some(("/drop/n.txt".into(), Vec::new())));

        // 有一个没传上去、点了取消的：不开
        let failed = go(true, "看看", &[], &["n.txt", "坏.log"]).unwrap_err();
        assert_eq!(failed.to_string(), "坏.log 上传失败：磁盘已满");
        stop.stop();
        assert_eq!(go(true, "看看", &["a.png"], &["n.txt"]).unwrap(), None);
    }

    fn choices(modes: &[&str], mode: &str) -> ModelChoices {
        ModelChoices {
            modes: modes.iter().map(|id| mode_named(id)).collect(),
            mode: mode.into(),
            ..ModelChoices::of(&AiSource::None)
        }
    }

    #[test]
    fn 没读到权限模式时照记着的发_读到了程序没有的不发() {
        let look = settle_mode("supervised".into(), None);
        assert_eq!(look.send, "supervised");
        assert_eq!(look.shown.unwrap().name, "每次询问");
        // 没选过的写「按预设」，不空着
        assert_eq!(settle_mode(String::new(), None).shown.unwrap().id, "");
        let list = choices(&["supervised", "full"], "full");
        let look = settle_mode("supervised".into(), Some(list.clone()));
        assert_eq!(
            (look.send.as_str(), look.shown.unwrap().id.as_str()),
            ("supervised", "supervised")
        );
        // 没有的写没选时用的
        let look = settle_mode("plan".into(), Some(list));
        assert_eq!(
            (look.send.as_str(), look.shown.unwrap().id.as_str()),
            ("", "full")
        );
        // 只有一种的不画
        assert!(
            settle_mode(String::new(), Some(choices(&["full"], "full")))
                .shown
                .is_none()
        );
    }

    #[test]
    fn 开成以后记下选着的_开成终端的没有模式和速度() {
        let request = NewRequest {
            chat: true,
            preset: "p".into(),
            model: "opus".into(),
            effort: "max".into(),
            mode: "supervised".into(),
            tier: "fast".into(),
            dir: String::new(),
            text: String::new(),
            runner: None,
        };
        let mut form = HostForm::default();
        form.keep_pick(&request, true);
        let kept = &form.chat_picks["p"];
        assert_eq!(
            (kept.mode.as_str(), kept.tier.as_str()),
            ("supervised", "fast")
        );
        form.keep_pick(&request, false);
        let kept = &form.term_picks["p"];
        assert_eq!(
            (kept.model.as_str(), kept.mode.as_str(), kept.tier.as_str()),
            ("opus", "", "")
        );
    }

    #[test]
    fn 用过的目录_最近的在前_不重复_不选仓库的不记() {
        let mut form = HostForm::default();
        for dir in ["/a", "/b", "", "/a"] {
            form.keep_recent(dir);
        }
        assert_eq!(form.recent, ["/a", "/b"]);
        (0..RECENT).for_each(|n| form.keep_recent(&format!("/r{n}")));
        assert_eq!(form.recent.len(), RECENT);
    }

    #[test]
    fn 在运行环境里开不成对话的开成终端() {
        let inside = Picked {
            runner: "box/docker".into(),
            ..Picked::default()
        };
        let cant = Program::all()
            .find(|one| one.chat.as_ref().is_some_and(|chat| !chat.inside))
            .expect("有在里面开不成对话的程序");
        assert!(can_chat(Some(cant), None));
        assert!(can_chat(Some(cant), Some(&Picked::none())));
        assert!(!can_chat(Some(cant), Some(&inside)));
        assert!(can_chat(Some(Program::CLAUDE), Some(&inside)));
        assert!(!can_chat(None, None));
    }

    #[test]
    fn 上次在运行环境里填的_按主机记着() {
        let dir = std::env::temp_dir().join(format!("kuai-forms-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let typed: HashMap<String, String> = [("image".into(), "node:22".into())].into();
        let mut form = HostForm::default();
        let now = |key: &str, typed: Option<HashMap<String, String>>| {
            Some(RunnerNow {
                key: key.into(),
                typed,
            })
        };
        form.keep_box(now("box/docker", Some(typed.clone())).as_ref());
        // 照预设的、选回主机的、没填过的不动记着的
        form.keep_box(None);
        form.keep_box(now("", Some(HashMap::new())).as_ref());
        form.keep_box(now("box/docker", None).as_ref());
        save_forms(&dir, &[("h".to_string(), form)].into());
        let kept = load_forms(&dir).remove("h").unwrap();
        assert_eq!(kept.boxes, [("box/docker".to_string(), typed)].into());
        std::fs::remove_file(dir.join(FORMS_FILE)).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn 转交列能开成对话的预设_带本周额度() {
        let preset = |id: &str, name: &str, command: &str, shown: bool| Preset {
            id: id.into(),
            name: name.into(),
            command: command.into(),
            shown,
            ..preset::resolved("", &Default::default()).remove(0)
        };
        let presets = vec![
            preset("a", "审查", "claude", true),
            preset("b", "Codex", "codex", true),
            preset("c", "构建", "make", true),
            preset("d", "旧的", "claude", false),
        ];
        let got = quota::Quota {
            now: 0,
            missed: Vec::new(),
            accounts: vec![quota::Account {
                program: Program::CLAUDE,
                name: "Claude Code".into(),
                also: vec!["审查".into()],
                windows: vec![quota::Window {
                    span: "7d".into(),
                    used: 34,
                    minutes: 7 * 1440,
                    ..Default::default()
                }],
                ..Default::default()
            }],
        };
        let shown: Vec<(String, String)> = handoff_choices("", presets, &got)
            .into_iter()
            .map(|choice| (choice.id, choice.used))
            .collect();
        assert_eq!(
            shown,
            [
                ("a".to_string(), "本周额度已用 34%".to_string()),
                ("b".to_string(), String::new()),
            ]
        );
    }

    #[test]
    fn 额度排成行_外圈五小时_内圈本周() {
        let window = |span: &str, scope: &str, used: u8, minutes: u32| quota::Window {
            span: span.into(),
            scope: scope.into(),
            used,
            resets: Some(1_800_000_000),
            minutes,
        };
        let got = quota::Quota {
            now: 1_000,
            missed: Vec::new(),
            accounts: vec![
                quota::Account {
                    program: Program::CLAUDE,
                    name: "Claude Code".into(),
                    plan: "Max".into(),
                    windows: vec![
                        window("5h", "", 2, 300),
                        window("7d", "", 78, 7 * 1440),
                        window("7d", "Fable", 90, 7 * 1440),
                    ],
                    read: 940,
                    ..Default::default()
                },
                quota::Account {
                    program: Program::CODEX,
                    name: "Codex".into(),
                    windows: vec![window("5h", "", 31, 300)],
                    read: 1_000,
                    error: "登录已过期".into(),
                    ..Default::default()
                },
            ],
        };
        let board = quota_board(&got);
        // 只算某个模型的那一档不画进圈里，详情里照列
        let claude = &board.rows[0];
        assert_eq!((claude.outer, claude.inner), (Some(2), Some(78)));
        let rings: Vec<QuotaRing> = claude.windows.iter().map(|one| one.ring).collect();
        assert_eq!(rings, [QuotaRing::Outer, QuotaRing::Inner, QuotaRing::Off]);
        assert_eq!(claude.windows[2].label, "本周（Fable）");
        assert_eq!(claude.windows[0].resets, 1_800_000_000);
        assert_eq!(claude.tool, Tool::of(Program::CLAUDE));
        // 没有每周一档的内圈空着
        let codex = &board.rows[1];
        assert_eq!((codex.outer, codex.inner), (Some(31), None));
        assert_eq!(codex.error, "登录已过期");
        assert_eq!(board.age, 60);
        // 全是分模型的：都算
        let mut split = got.clone();
        split.accounts[0].windows.remove(1);
        let split = &quota_board(&split).rows[0];
        assert_eq!(split.windows[1].ring, QuotaRing::Inner);
        assert_eq!(split.inner, Some(90));
        // 一家一直读不到：标题写的是别家的，不停在它上次读到的时候
        let mut late = got.clone();
        late.accounts[1].read = 100;
        assert_eq!(quota_board(&late).age, 60);
        late.accounts[0].error = "命令超时（30 秒）".into();
        assert_eq!(quota_board(&late).age, 900);
        // 没有订阅
        let none = quota_board(&quota::Quota::default());
        assert!(none.rows.is_empty() && none.age == 0);
    }

    #[test]
    fn 会话的额度只有它用的那个账号_没读到的写原因() {
        let account = |name: &str, home: &str, error: &str| quota::Account {
            program: Program::CLAUDE,
            name: name.into(),
            homes: vec![home.into()],
            error: error.into(),
            ..Default::default()
        };
        let got = quota::Quota {
            now: 0,
            accounts: vec![
                account("Claude Code", "", ""),
                account("小号", "~/.claude-b", ""),
            ],
            missed: vec![account("旧号", "~/.claude-c", "登录已过期")],
        };
        let own = |home: &str| {
            let using = quota::Using {
                program: Program::CLAUDE,
                home: Some(home.into()),
                preset: String::new(),
            };
            let board = quota_board(&own_quota(got.clone(), &using));
            assert_eq!(board.rows.len(), 1);
            (board.rows[0].name.clone(), board.rows[0].error.clone())
        };
        assert_eq!(own("~/.claude-b"), ("小号".into(), String::new()));
        assert_eq!(own(""), ("Claude Code".into(), String::new()));
        assert_eq!(own("~/.claude-c"), ("旧号".into(), "登录已过期".into()));
    }

    #[test]
    fn 模型从哪读_终端的分三种() {
        let source = |command: &str, chat: bool| {
            let mut preset = preset::resolved("", &Default::default()).remove(0);
            preset.command = command.into();
            known_models("", &preset, chat)
        };
        assert!(matches!(source("claude", true), AiSource::Caps { .. }));
        assert!(
            matches!(source("claude", false), AiSource::Known { program } if program == "claude")
        );
        assert!(matches!(source("opencode", false), AiSource::None));
        assert!(matches!(source("make", false), AiSource::None));
    }

    #[test]
    fn 新建页先选上次的预设_开不成对话的换成能开的() {
        let view = |id: &str, chat: bool| PresetView {
            id: id.into(),
            name: id.into(),
            tool: Tool::Command,
            chat,
            term_model: false,
            chat_pick: Pick::default(),
            term_pick: Pick::default(),
            runner: None,
            bound: String::new(),
            no_chat: String::new(),
            program: String::new(),
        };
        let all = [
            view("shell", false),
            view("claude", true),
            view("codex", true),
        ];
        assert_eq!(first_preset(&all, "codex", true), "codex");
        assert_eq!(first_preset(&all, "shell", true), "claude");
        assert_eq!(first_preset(&all, "", true), "claude");
        assert_eq!(first_preset(&all, "shell", false), "shell");
        // 删了的
        assert_eq!(first_preset(&all, "gone", true), "claude");
        assert_eq!(first_preset(&all, "gone", false), "");
        assert_eq!(first_preset(&all[..1], "shell", true), "");
    }

    #[test]
    fn 记着的东西读得回来() {
        let dir = std::env::temp_dir().join(format!("fr-mobile-forms-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut forms = HashMap::new();
        let mut form = HostForm {
            preset: "codex".into(),
            ..HostForm::default()
        };
        form.term_picks.insert(
            "codex".into(),
            Pick {
                model: "gpt-6.2-sol".into(),
                effort: "high".into(),
                ..Pick::default()
            },
        );
        forms.insert("h".to_string(), form);
        save_forms(&dir, &forms);
        let back = load_forms(&dir);
        assert_eq!(back["h"].preset, "codex");
        assert_eq!(back["h"].term_picks["codex"].effort, "high");
        // 2.15 以前记的没有模式
        let old: Pick = serde_json::from_str(r#"{"model":"m","effort":""}"#).unwrap();
        assert_eq!(old.mode, "");
        std::fs::remove_dir_all(&dir).ok();
    }
}
