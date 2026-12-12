//! 驱动 ACP（Agent Client Protocol）程序：Antigravity CLI（`agy acp`），和预设里填了「ACP 命令」的别的
//! 程序（`qwen --acp`、`kimi acp`、`copilot --acp`，[`Flavor`]）。JSON-RPC 2.0，一行一条。
//!
//! - 启动：`initialize` → `session/new`（接着原来的会话：程序支持就 `session/resume`，不然
//!   `session/load`，它重放的对话不画），再按选的模型、模式设好，都在 [`start`] 里同步做完。
//! - 一句话一个 `session/prompt`，它的回答（`stopReason`）就是这一轮完了。不能插进这一轮：干活时说的
//!   排着，这一轮完了再发。
//! - 输出是 `session/update` 通知；要批准的是程序发来的 `session/request_permission`，中途向人要东西的
//!   是 `elicitation/create`（表单、链接，[`elicit`]，只对通用的程序说我们支持）。我们不提供读写文件、
//!   终端（`clientCapabilities` 都是 false），程序用自己的。
//! - 模型、思考深度、模式（[`Options`]）：别的程序先看 `configOptions`，没有再看老的 `models`、`modes`；
//!   agy 照原来的，思考深度写在模型名里（`gemini-4-hydrogen-high`）：列成一个模型、几档深度
//!   （[`group_models`]）。
//! - 「完全访问」：程序自己有（`yolo`）的交给它；没有的用它最放得开的模式，要批准的由我们直接放行。

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead as _, BufReader, Write as _};
use std::process::{ChildStdin, ChildStdout};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use fr_core::agent::{
    Answer, Ask, AskKind, Body, Caps, Choice, ChoiceKind, Command, EditOp, FileEdit, ItemStatus,
    Mode, Model, Set, Status, Todo, TodoState, ToolClass, TurnEnd,
};
use fr_core::i18n::tr;
use serde_json::{Value, json};

use super::{Delivery, Driver, Message, Sink, StartArgs, lock, now_ms};
use crate::launch_env::Tail;

/// 握手每一步最多等多久
const HANDSHAKE_WAIT: Duration = Duration::from_secs(90);
/// 命令、工具的输出最多留这么多（尾部）
const OUTPUT_MAX: usize = 64 * 1024;

/// 哪种 ACP 程序。Antigravity CLI 有几处自己的写法（`agy acp` 启动、思考深度写在模型名里、新建会话页
/// 问 `agy models`、默认用 `auto`），照它原来的；别的照协议本身读。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Flavor {
    #[default]
    Agy,
    /// 预设里填的 ACP 命令（`qwen --acp`）原样运行
    Generic,
}

impl Flavor {
    /// 启动程序时跟在程序后面的参数：agy 是 `acp`，别的是预设里 ACP 命令写的参数。
    fn args(self, command: &str) -> Vec<String> {
        match self {
            Flavor::Agy => vec!["acp".to_string()],
            Flavor::Generic => fr_core::task::program_args(command),
        }
    }
}

/// 程序的模式 → 我们的；认不出的是 None。各家的写法：agy 的 `default`、`accept-edits`、`plan`、
/// `auto`，Qwen Code 的 `auto-edit`、`yolo`，Claude 的 `acceptEdits`、`bypassPermissions`，OpenCode
/// 的 `build`（照它的权限设置问）这些。
fn our_mode(id: &str) -> Option<&'static str> {
    match id {
        "default" | "ask" | "manual" | "supervised" | "build" => Some("supervised"),
        "accept-edits" | "acceptEdits" | "auto-edit" | "autoEdit" | "auto_edit" | "edits" => {
            Some("edits")
        }
        "plan" | "read-only" | "readonly" | "read_only" => Some("plan"),
        "auto" => Some("auto"),
        "yolo" | "bypassPermissions" | "bypass-permissions" | "full-access" | "full" => {
            Some("full")
        }
        _ => None,
    }
}

/// agy 没报模式时照它已知的。
const AGY_MODES: [&str; 4] = ["default", "accept-edits", "plan", "auto"];

/// 一个下拉选项（`configOptions` 里 `type` 是 `select` 的）的值：(编号, 名字)，分了组的摊平。
fn select_values(option: &Value) -> Vec<(String, String)> {
    let mut values = Vec::new();
    for entry in option["options"].as_array().into_iter().flatten() {
        let items: Vec<&Value> = match entry["options"].as_array() {
            Some(group) if entry.get("group").is_some() => group.iter().collect(),
            _ => vec![entry],
        };
        for item in items {
            if let Some(value) = item["value"].as_str() {
                let name = item["name"].as_str().unwrap_or(value).to_string();
                values.push((value.to_string(), name));
            }
        }
    }
    values
}

/// `configOptions` 里某一类（`model`、`mode`、`thought_level`）的下拉选项。没写类别的认编号。
fn config_of<'a>(configs: &'a Value, category: &str) -> Option<&'a Value> {
    let list = configs.as_array()?;
    let select = |option: &&Value| option["type"].as_str().unwrap_or("select") == "select";
    (list.iter().filter(select))
        .find(|option| option["category"] == category)
        .or_else(|| {
            (list.iter().filter(select))
                .find(|option| option["category"].is_null() && option["id"] == category)
        })
}

/// 程序报的会话设置：模型、思考深度、权限模式各有哪些、现在是哪个、怎么改。读自 `session/new`
/// 这类回答和 `config_option_update`。新的程序报 `configOptions`（用 `session/set_config_option`
/// 改），老的报 `models`、`modes`（用 `session/set_model`、`session/set_mode` 改）；都有的通用程序
/// 用前者。agy 只认后者、`configOptions` 一概不看，和接成通用以前一样：agy 1.5.30 两套都报（新的
/// 那套模型、`thought_level`、模式分开），换深度一直是换模型名（`gemini-4-hydrogen-high`），新的
/// 那套没拿真 agy 验过，不换过去。
#[derive(Debug, Clone, Default, PartialEq)]
struct Options {
    flavor: Flavor,
    /// 模型的 config option 编号；None 是老的 `session/set_model`
    model_config: Option<String>,
    models: Vec<Model>,
    /// 现在的模型（agy 不带深度）、深度
    model: String,
    effort: String,
    /// 思考深度的 config option 编号；None 时 agy 写在模型名里，别的不能选
    effort_config: Option<String>,
    /// 模式的 config option 编号；None 是老的 `session/set_mode`
    mode_config: Option<String>,
    /// 程序报了模式（新的老的都算）
    has_modes: bool,
    /// (我们的编号, 程序的编号)，照程序列的先后
    modes: Vec<(String, String)>,
    /// 程序现在的模式（它的编号）
    mode: String,
}

impl Options {
    fn read(flavor: Flavor, result: &Value) -> Options {
        let configs = match flavor {
            Flavor::Agy => &Value::Null,
            Flavor::Generic => &result["configOptions"],
        };
        let mut options = Options {
            flavor,
            ..Default::default()
        };
        // 模型：agy 先认老的（深度并进模型），别的先认 config option
        let legacy: Vec<(String, String)> = (result["models"]["availableModels"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|model| {
                Some((
                    model["modelId"].as_str()?.to_string(),
                    model["name"].as_str().unwrap_or_default().to_string(),
                ))
            })
            .collect();
        let legacy_current = result["models"]["currentModelId"]
            .as_str()
            .unwrap_or_default();
        let model_config = config_of(configs, "model");
        match (flavor, model_config) {
            (Flavor::Agy, _) => {
                options.models = group_models(&legacy, legacy_current);
                let (model, effort) = split_effort(legacy_current);
                (options.model, options.effort) = (model.to_string(), effort.to_string());
            }
            (_, Some(config)) => {
                let current = config["currentValue"].as_str().unwrap_or_default();
                options.model_config = config["id"].as_str().map(str::to_string);
                options.models = plain_models(&select_values(config), current);
                options.model = current.to_string();
            }
            (_, None) => {
                options.models = plain_models(&legacy, legacy_current);
                options.model = legacy_current.to_string();
            }
        }
        // 思考深度单独一项的：每个模型都能选这几档
        if let Some(config) = config_of(configs, "thought_level") {
            let efforts: Vec<String> = (select_values(config).into_iter())
                .map(|(id, _)| id)
                .collect();
            let current = config["currentValue"].as_str().unwrap_or_default();
            options.effort_config = config["id"].as_str().map(str::to_string);
            options.effort = current.to_string();
            for model in &mut options.models {
                model.efforts = efforts.clone();
                model.effort = current.to_string();
            }
        }
        // 模式
        let (their_modes, current): (Vec<String>, String) = match config_of(configs, "mode") {
            Some(config) if flavor == Flavor::Generic || !result["modes"].is_object() => {
                options.mode_config = config["id"].as_str().map(str::to_string);
                (
                    select_values(config)
                        .into_iter()
                        .map(|(id, _)| id)
                        .collect(),
                    config["currentValue"].as_str().unwrap_or_default().into(),
                )
            }
            _ => (
                (result["modes"]["availableModes"]
                    .as_array()
                    .into_iter()
                    .flatten())
                .filter_map(|mode| Some(mode["id"].as_str()?.to_string()))
                .collect(),
                result["modes"]["currentModeId"]
                    .as_str()
                    .unwrap_or_default()
                    .into(),
            ),
        };
        options.has_modes = options.mode_config.is_some() || result["modes"].is_object();
        let their_modes = match (flavor, their_modes.is_empty()) {
            (Flavor::Agy, true) => AGY_MODES.iter().map(|id| id.to_string()).collect(),
            _ => their_modes,
        };
        // 认不出的模式不列；程序现在用的认不出时当它是「每次询问」（程序自己的默认做法），免得列表里
        // 没有它、也换不回去
        let mapped: Vec<&str> = their_modes.iter().filter_map(|id| our_mode(id)).collect();
        for theirs in their_modes.iter() {
            let ours = match our_mode(theirs) {
                Some(ours) => ours,
                None if flavor == Flavor::Generic
                    && *theirs == current
                    && !mapped.contains(&"supervised") =>
                {
                    "supervised"
                }
                None => continue,
            };
            if !options.modes.iter().any(|(id, _)| id == ours) {
                options.modes.push((ours.to_string(), theirs.clone()));
            }
        }
        options.mode = current;
        options
    }

    /// `config_option_update`、`session/set_config_option` 的回答带来的整份 config options：和
    /// 老的那份并起来重读（老的 `models`、`modes` 留着）。
    fn with_configs(&self, configs: &Value, legacy: &Value) -> Options {
        let mut result = legacy.clone();
        if !result.is_object() {
            result = json!({});
        }
        result["configOptions"] = configs.clone();
        Options::read(self.flavor, &result)
    }

    /// 程序的模式 → 我们的：先查它列的，没列的照通用的写法认。
    fn ours(&self, theirs: &str) -> Option<String> {
        (self.modes.iter())
            .find(|(_, id)| id == theirs)
            .map(|(ours, _)| ours.clone())
            .or_else(|| our_mode(theirs).map(str::to_string))
    }

    /// 我们的模式 → 程序的；完全访问程序没有的，用 [`Self::full_base`]。None 是不用改（程序没有
    /// 模式）。
    fn theirs(&self, ours: &str) -> Option<String> {
        let listed = |ours: &str| {
            (self.modes.iter())
                .find(|(id, _)| id == ours)
                .map(|(_, theirs)| theirs.clone())
        };
        match listed(ours) {
            Some(theirs) => Some(theirs),
            None if ours == "full" => self.full_base(),
            None => None,
        }
    }

    /// 程序自己有完全访问（`yolo` 这些）。
    fn native_full(&self) -> bool {
        self.modes.iter().any(|(ours, _)| ours == "full")
    }

    /// 程序没有完全访问时，我们放行要批准的、程序用哪个模式：`auto`，没有就用「每次询问」那个，
    /// 都没有的不改。
    fn full_base(&self) -> Option<String> {
        if self.native_full() {
            return None;
        }
        let find = |ours: &str| {
            (self.modes.iter())
                .find(|(id, _)| id == ours)
                .map(|(_, theirs)| theirs.clone())
        };
        find("auto").or_else(|| find("supervised")).or_else(|| {
            (self.modes.is_empty() && self.flavor == Flavor::Agy).then(|| "auto".into())
        })
    }

    /// 开会话时没选模式用哪个（我们的编号）：agy 是 `auto`，别的照程序现在的。
    fn default_mode(&self) -> String {
        match self.flavor {
            Flavor::Agy => "auto".to_string(),
            Flavor::Generic => self.ours(&self.mode).unwrap_or_default(),
        }
    }

    /// 能选的模式，后面加上完全访问（程序没有的由我们放行）。程序没报模式的通用程序只有「每次
    /// 询问」（照程序自己的）和完全访问。
    fn caps_modes(&self) -> Vec<Mode> {
        let mut ids: Vec<String> = self.modes.iter().map(|(ours, _)| ours.clone()).collect();
        if ids.is_empty() && !self.has_modes && self.flavor == Flavor::Generic {
            ids.push("supervised".into());
        }
        if !ids.iter().any(|id| id == "full") {
            ids.push("full".into());
        }
        let default = match self.flavor {
            Flavor::Agy => "auto".to_string(),
            Flavor::Generic => self.ours(&self.mode).unwrap_or_else(|| ids[0].clone()),
        };
        (ids.into_iter())
            .map(|id| Mode {
                default: id == default,
                id,
            })
            .collect()
    }

    /// 改模式的请求（程序的编号）。
    fn mode_request(&self, session: &str, theirs: &str) -> (&'static str, Value) {
        match &self.mode_config {
            Some(config) => (
                "session/set_config_option",
                json!({ "sessionId": session, "configId": config, "value": theirs }),
            ),
            None => (
                "session/set_mode",
                json!({ "sessionId": session, "modeId": theirs }),
            ),
        }
    }

    /// 改模型的请求：`model` 是界面上的编号，`effort` 是要的深度（agy 拼进模型名）。
    fn model_request(&self, session: &str, model: &str, effort: &str) -> (&'static str, Value) {
        match &self.model_config {
            Some(config) => (
                "session/set_config_option",
                json!({ "sessionId": session, "configId": config, "value": model }),
            ),
            None => {
                let id = match (self.flavor, &self.effort_config) {
                    (Flavor::Agy, None) => join_effort(model, effort),
                    _ => model.to_string(),
                };
                (
                    "session/set_model",
                    json!({ "sessionId": session, "modelId": id }),
                )
            }
        }
    }

    /// 改思考深度的请求：单独一项的才有（agy 的深度跟着模型换）；默认（空的）不改。
    fn effort_request(&self, session: &str, effort: &str) -> Option<(&'static str, Value)> {
        let config = self.effort_config.as_ref().filter(|_| !effort.is_empty())?;
        Some((
            "session/set_config_option",
            json!({ "sessionId": session, "configId": config, "value": effort }),
        ))
    }

    /// 深度跟着模型名走（agy）：换深度就是换模型。
    fn effort_in_model(&self) -> bool {
        self.flavor == Flavor::Agy && self.effort_config.is_none() && self.model_config.is_none()
    }
}

/// 不并深度的模型列表；`current` 是程序现在用的，没对上的第一个当默认。
fn plain_models(list: &[(String, String)], current: &str) -> Vec<Model> {
    let mut models: Vec<Model> = (list.iter())
        .map(|(id, name)| Model {
            id: id.clone(),
            name: name.clone(),
            default: id == current,
            ..Default::default()
        })
        .collect();
    if !models.iter().any(|model| model.default)
        && let Some(first) = models.first_mut()
    {
        first.default = true;
    }
    models
}

/// 程序要先登录（`session/new` 回 `auth_required`，-32000）时的说明：它在 `initialize` 里列的登录
/// 方式。
fn auth_hint(init: &Value) -> String {
    let methods: Vec<String> = (init["authMethods"].as_array().into_iter().flatten())
        .filter_map(|method| {
            let name = method["name"].as_str()?;
            Some(
                match method["description"].as_str().filter(|d| !d.is_empty()) {
                    Some(detail) => format!("- {name}：{detail}"),
                    None => format!("- {name}"),
                },
            )
        })
        .collect();
    match methods.is_empty() {
        true => tr("请先在终端里运行这个程序登录，再回来开会话。").to_string(),
        false => format!(
            "{}\n{}",
            tr("请先在终端里登录，再回来开会话。程序支持的登录方式："),
            methods.join("\n")
        ),
    }
}

/// 模型名拆成名字和思考深度（`gemini-4-hydrogen-high` → `gemini-4-hydrogen`、`high`）；不带深度的
/// 深度是空的。
fn split_effort(id: &str) -> (&str, &str) {
    match id.rsplit_once('-') {
        Some((base, tail)) if fr_core::task::EFFORTS.contains(&tail) => (base, tail),
        _ => (id, ""),
    }
}

/// 只换模型时的深度：原来的新模型也有就沿用，没有的用新模型默认的（模型列表里没有它的照旧）。
fn keep_effort(caps: &Caps, base: &str, effort: &str) -> String {
    match caps.model(base) {
        Some(model) if !model.efforts.iter().any(|e| e == effort) => model.effort.clone(),
        _ => effort.to_string(),
    }
}

/// 名字和深度拼回程序认的模型名。
fn join_effort(base: &str, effort: &str) -> String {
    match effort.is_empty() {
        true => base.to_string(),
        false => format!("{base}-{effort}"),
    }
}

/// 程序列的模型（名字、显示的名字）按思考深度并成一个个模型；`current` 是程序现在用的那个。
fn group_models(list: &[(String, String)], current: &str) -> Vec<Model> {
    let (current_base, current_effort) = split_effort(current);
    let mut models: Vec<Model> = Vec::new();
    for (id, name) in list {
        let (base, effort) = split_effort(id);
        let at = match models.iter().position(|model| model.id == base) {
            Some(at) => at,
            None => {
                // 「Gemini 4 Hydrogen (High)」去掉括号里的深度
                let name = match (effort.is_empty(), name.rsplit_once(" (")) {
                    (false, Some((head, _))) => head.to_string(),
                    _ => name.clone(),
                };
                models.push(Model {
                    id: base.to_string(),
                    name,
                    default: base == current_base,
                    ..Default::default()
                });
                models.len() - 1
            }
        };
        if !effort.is_empty() {
            models[at].efforts.push(effort.to_string());
        }
    }
    let rank = |effort: &String| fr_core::task::EFFORTS.iter().position(|e| e == effort);
    for model in &mut models {
        model.efforts.sort_by_key(rank);
        if model.id == current_base && model.efforts.iter().any(|e| e == current_effort) {
            model.effort = current_effort.to_string();
        }
    }
    if !models.iter().any(|model| model.default)
        && let Some(first) = models.first_mut()
    {
        first.default = true;
    }
    models
}

/// 程序说要先登录（`auth_required`）：带着它列的登录方式（[`auth_hint`]）。
#[derive(Debug)]
struct AuthRequired(String);

impl std::fmt::Display for AuthRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AuthRequired {}

/// 读回答用的：一行一条。
struct Io {
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
    next_id: u64,
    /// 要先登录时附在错误后面的说明（[`auth_hint`]）
    auth_hint: String,
}

impl Io {
    /// 发一个请求、等它的回答（中间别的消息不管）。
    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        write_line(
            &mut self.stdin,
            &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }),
        )?;
        let mut line = String::new();
        loop {
            line.clear();
            if self.reader.read_line(&mut line)? == 0 {
                bail!(tr("程序已退出"));
            }
            super::debug_log("acp", line.trim_end());
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            // 握手时程序发来的请求：还没有会话、卡片没处放，回「不给」，别让它干等
            if value.get("method").is_some() && value.get("id").is_some() {
                let result = match value["method"].as_str() {
                    Some("elicitation/create") => json!({ "result": { "action": "cancel" } }),
                    _ => json!({ "error": { "code": -32601, "message": "method not found" } }),
                };
                let mut reply = json!({ "jsonrpc": "2.0", "id": value["id"] });
                reply
                    .as_object_mut()
                    .unwrap()
                    .extend(result.as_object().unwrap().clone());
                write_line(&mut self.stdin, &reply)?;
                continue;
            }
            if value["id"].as_u64() == Some(id) && value.get("method").is_none() {
                if let Some(error) = value.get("error") {
                    let message = error["message"].as_str().unwrap_or("error");
                    // `auth_required`
                    if error["code"].as_i64() == Some(-32000) && !self.auth_hint.is_empty() {
                        return Err(AuthRequired(format!("{message}\n{}", self.auth_hint)).into());
                    }
                    bail!("{message}");
                }
                return Ok(value["result"].clone());
            }
        }
    }
}

fn write_line(stdin: &mut ChildStdin, value: &Value) -> Result<()> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    stdin
        .write_all(&line)
        .and_then(|()| stdin.flush())
        .context(tr("程序已退出"))
}

/// 握手：`steps` 在超过 [`HANDSHAKE_WAIT`] 还没做完时结束程序（读的那头随之读到结尾、报错）。
fn within<T>(killer: &fr_core::exec::Killer, steps: impl FnOnce() -> Result<T>) -> Result<T> {
    within_for(killer, HANDSHAKE_WAIT, steps)
}

/// 同 [`within`]，最多等 `wait`。
fn within_for<T>(
    killer: &fr_core::exec::Killer,
    wait: Duration,
    steps: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let done = Arc::new(AtomicBool::new(false));
    let timed_out = Arc::new(AtomicBool::new(false));
    {
        let (done, timed_out, killer) = (done.clone(), timed_out.clone(), killer.clone());
        std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + wait;
            while std::time::Instant::now() < deadline {
                if done.load(Ordering::SeqCst) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            timed_out.store(true, Ordering::SeqCst);
            killer.kill();
        });
    }
    let result = steps();
    done.store(true, Ordering::SeqCst);
    if timed_out.load(Ordering::SeqCst) {
        bail!(tr("程序未响应"));
    }
    result
}

/// `initialize` 的参数。中途提问（`elicitation`）、在终端里登录（`auth.terminal`）只对通用的程序说：
/// agy 没跟它们验过，照原来的。
fn initialize_params(flavor: Flavor) -> Value {
    let mut capabilities = json!({
        "fs": { "readTextFile": false, "writeTextFile": false },
        "terminal": false,
    });
    if flavor == Flavor::Generic {
        capabilities["elicitation"] = json!({ "form": {}, "url": {} });
        // 在终端里登录的方式也列出来：我们开 Kuai 终端替人运行（[`login`]）
        capabilities["auth"] = json!({ "terminal": true });
        // 给人看的提示（`notice`）、压缩对话（`compaction_update`）：对话里写一条提示
        capabilities["session"] = json!({ "notices": {}, "compaction": {} });
    }
    json!({
        "protocolVersion": 1,
        "clientCapabilities": capabilities,
        "clientInfo": { "name": "kuai", "title": "Kuai", "version": env!("CARGO_PKG_VERSION") },
    })
}

pub(crate) fn start(sink: Sink, start: &StartArgs, flavor: Flavor) -> Result<Arc<dyn Driver>> {
    // 程序报自己的名字前（没装、握手失败的）先叫命令里的程序名，不叫「ACP」
    if flavor == Flavor::Generic && sink.current().name.is_empty() {
        let program = fr_core::preset::program_of(&start.command);
        sink.info(|info| info.name = program.clone());
    }
    let (tree, pipes) = crate::launch_env::spawn(
        &start.command,
        &flavor.args(&start.command),
        &start.cwd,
        &[],
        &super::kuai_env(start),
    )?;
    let killer = tree.killer();
    let stdin = pipes.stdin.context(tr("无法获取标准输入"))?;
    let stdout = pipes.stdout.context(tr("无法获取标准输出"))?;
    let stderr = pipes.stderr.context(tr("无法获取标准错误"))?;
    let tail = stderr_tail(stderr);
    // 别的程序未必自己规整目录：Qwen Code 开会话时去掉 `..`、接着原来的会话时不去，记录就找不到了
    let cwd = match flavor {
        Flavor::Agy => start.cwd.to_string_lossy().to_string(),
        Flavor::Generic => tidy_path(&start.cwd).to_string_lossy().to_string(),
    };
    let mut io = Io {
        stdin,
        reader: BufReader::new(stdout),
        next_id: 0,
        auth_hint: String::new(),
    };
    let shaken = (|| -> Result<Shaken> {
        let init = within(&killer, || io.call("initialize", initialize_params(flavor)))?;
        io.auth_hint = auth_hint(&init);
        // 要先登录的：通用的程序在 Kuai 里登录（[`login`]），登录好了再开
        let methods = login::methods(&init);
        let mut again = false;
        let (session, opened) = loop {
            match within(&killer, || open_session(&mut io, &init, start, &cwd)) {
                Ok(opened) => break opened,
                Err(err)
                    if flavor == Flavor::Generic
                        && !methods.is_empty()
                        && err.downcast_ref::<AuthRequired>().is_some() =>
                {
                    // 卡片上用程序自己报的名字，没报再用命令里的程序名
                    let info = &init["agentInfo"];
                    let name = [&info["title"], &info["name"]]
                        .into_iter()
                        .filter_map(Value::as_str)
                        .find(|name| !name.trim().is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| fr_core::preset::program_of(&start.command));
                    login::login(&sink, &mut io, &killer, &methods, start, &name, again)?;
                    again = true;
                }
                Err(err) => return Err(err),
            }
        };
        within(&killer, || {
            settle(&mut io, flavor, start, init, session, opened)
        })
    })();
    let shaken = match shaken {
        Ok(done) => done,
        Err(err) => {
            killer.kill();
            return Err(failure(err, &tail, &start.command));
        }
    };
    let Shaken {
        init,
        session,
        opened,
        mode,
        failed,
    } = shaken;
    let options = Options::read(flavor, &opened);
    let version = init["agentInfo"]["version"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let name = match flavor {
        Flavor::Agy => String::new(),
        Flavor::Generic => agent_name(&init),
    };
    let images = init["agentCapabilities"]["promptCapabilities"]["image"].as_bool() == Some(true);
    let full = mode == "full" && !options.native_full();
    sink.info(|info| {
        info.session = session.clone();
        info.version = version.clone();
        info.name = name.clone();
        info.model = options.model.clone();
        info.effort = options.effort.clone();
        info.mode = mode.clone();
    });
    sink.caps(Caps {
        models: options.models.clone(),
        modes: options.caps_modes(),
        ..Default::default()
    });
    for error in failed {
        notice(&sink, fr_core::tf!("更换失败：{err}", err = error));
    }
    if sink.current().status == Status::Starting {
        sink.status(Status::Idle);
    }
    let acp = Arc::new(Acp {
        inner: Mutex::new(Inner {
            stdin: io.stdin,
            next_id: io.next_id + 10,
            pending: HashMap::new(),
            handler: Handler {
                session,
                full,
                options,
                legacy: legacy_part(&opened),
                // agy 照原来的都发；别的程序没说收图片的不发图
                images: images || flavor == Flavor::Agy,
                ..Default::default()
            },
        }),
        killer,
        killed: AtomicBool::new(false),
        sink: sink.clone(),
    });
    {
        let acp = acp.clone();
        let mut reader = io.reader;
        std::thread::spawn(move || {
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                super::debug_log("acp", line.trim_end());
                if let Ok(value) = serde_json::from_str::<Value>(&line) {
                    acp.on_line(&value);
                }
            }
            let status = tree.wait();
            if acp.killed.load(Ordering::SeqCst) {
                return;
            }
            let failed = !status.as_ref().is_ok_and(|status| status.success());
            let tail = tail.settled().join("\n");
            let error = match (failed, tail.is_empty()) {
                (false, _) => None,
                (true, true) => Some(tr("程序意外退出").to_string()),
                (true, false) => Some(tail),
            };
            acp.sink.exited(error);
        });
    }
    Ok(acp)
}

/// 开会话：新的 `session/new`；接着原来的照程序支持的 `session/resume` 或 `session/load`。
fn open_session(
    io: &mut Io,
    init: &Value,
    start: &StartArgs,
    cwd: &str,
) -> Result<(String, Value)> {
    let open = json!({ "cwd": cwd, "mcpServers": [] });
    if start.resume.is_empty() {
        let opened = io.call("session/new", open)?;
        let session = (opened["sessionId"].as_str())
            .context(tr("程序未返回会话 ID"))?
            .to_string();
        return Ok((session, opened));
    }
    let mut params = open;
    params["sessionId"] = json!(start.resume);
    let caps = &init["agentCapabilities"];
    let method = match (
        caps["sessionCapabilities"].get("resume").is_some(),
        caps["loadSession"].as_bool() == Some(true),
    ) {
        (true, _) => "session/resume",
        (false, true) => "session/load",
        _ => bail!(tr("程序不支持继续原会话")),
    };
    Ok((start.resume.clone(), io.call(method, params)?))
}

/// 开了会话：选的模式、模型、深度设好。
fn settle(
    io: &mut Io,
    flavor: Flavor,
    start: &StartArgs,
    init: Value,
    session: String,
    mut opened: Value,
) -> Result<Shaken> {
    // 选的模式、模型、深度和程序现在的不一样才设。通用的程序设不成不算启动失败（记着的可能是
    // 程序已经没有的模型），对话里写原因；agy 照原来的，设不成就失败
    let mut failed = Vec::new();
    let mut apply = |io: &mut Io, opened: &mut Value, (method, params): (&str, Value)| match io
        .call(method, params.clone())
    {
        Ok(result) => {
            merge_set(opened, method, &params, &result);
            Ok(())
        }
        Err(err) if flavor == Flavor::Generic => {
            failed.push(format!("{err:#}"));
            Ok(())
        }
        Err(err) => Err(err),
    };
    let options = Options::read(flavor, &opened);
    let wanted_mode = match start.mode.is_empty() {
        true => options.default_mode(),
        false => start.mode.clone(),
    };
    if let Some(theirs) = options.theirs(&wanted_mode)
        && options.has_modes
        && theirs != options.mode
    {
        apply(
            &mut *io,
            &mut opened,
            options.mode_request(&session, &theirs),
        )?;
    }
    let options = Options::read(flavor, &opened);
    match options.effort_in_model() {
        // agy：深度写在模型名里，模型和深度一起换
        true => {
            let (want_base, want_effort) = split_effort(&start.model);
            let want_base = match want_base.is_empty() {
                true => options.model.as_str(),
                false => want_base,
            };
            let want_effort = match (want_effort, start.effort.as_str()) {
                ("", "") => options.effort.as_str(),
                ("", chosen) => chosen,
                (named, _) => named,
            };
            let current = join_effort(&options.model, &options.effort);
            if !options.model.is_empty() && join_effort(want_base, want_effort) != current {
                apply(
                    &mut *io,
                    &mut opened,
                    options.model_request(&session, want_base, want_effort),
                )?;
            }
        }
        false => {
            if !start.model.is_empty() && start.model != options.model {
                apply(
                    &mut *io,
                    &mut opened,
                    options.model_request(&session, &start.model, &start.effort),
                )?;
            }
            let options = Options::read(flavor, &opened);
            if start.effort != options.effort
                && let Some(request) = options.effort_request(&session, &start.effort)
            {
                apply(&mut *io, &mut opened, request)?;
            }
        }
    }
    Ok(Shaken {
        init,
        session,
        opened,
        mode: wanted_mode,
        failed,
    })
}

/// 握手做完得到的。
struct Shaken {
    init: Value,
    session: String,
    /// `session/new` 这类的回答，后面设成了的改进去
    opened: Value,
    /// 用的模式（我们的编号）
    mode: String,
    /// 设不成的（通用的程序）：对话里写原因
    failed: Vec<String>,
}

/// 设成了：回答带了整份 config options 的换上；老的接口照请求改「现在的」。
fn merge_set(opened: &mut Value, method: &str, params: &Value, result: &Value) {
    match method {
        "session/set_config_option" => {
            if result["configOptions"].is_array() {
                opened["configOptions"] = result["configOptions"].clone();
            } else if let Some(list) = opened["configOptions"].as_array_mut()
                && let Some(option) =
                    (list.iter_mut()).find(|option| option["id"] == params["configId"])
            {
                option["currentValue"] = params["value"].clone();
            }
        }
        "session/set_model" if opened["models"].is_object() => {
            opened["models"]["currentModelId"] = params["modelId"].clone();
        }
        "session/set_mode" if opened["modes"].is_object() => {
            opened["modes"]["currentModeId"] = params["modeId"].clone();
        }
        _ => {}
    }
}

/// 目录里的 `.`、`..` 按字面去掉（不碰盘、不解开链接）。
fn tidy_path(path: &std::path::Path) -> std::path::PathBuf {
    use std::path::Component;
    let mut out = std::path::PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if !matches!(
                    out.components().next_back(),
                    None | Some(Component::RootDir | Component::Prefix(_) | Component::ParentDir)
                ) {
                    out.pop();
                } else if !matches!(
                    out.components().next_back(),
                    Some(Component::RootDir | Component::Prefix(_))
                ) {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// 回答里老的那部分（`models`、`modes`）：config options 更新时和它并起来重读。
fn legacy_part(result: &Value) -> Value {
    json!({ "models": result["models"], "modes": result["modes"] })
}

/// 程序自己报的名字（`agentInfo` 的 `title`，没有用 `name`）。
fn agent_name(init: &Value) -> String {
    let info = &init["agentInfo"];
    (info["title"].as_str())
        .filter(|title| !title.trim().is_empty())
        .or_else(|| info["name"].as_str())
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// 对话里写一条提示（黄色）。
fn notice(sink: &Sink, text: String) {
    notice_as(sink, text, true);
}

/// 对话里写一条提示：`warn` 黄色，不然灰色。
fn notice_as(sink: &Sink, text: String, warn: bool) {
    let id = sink.local_id();
    let mut item = sink.new_item(id, ItemStatus::Done, Body::Notice { text, warn });
    item.end = Some(item.at);
    sink.item(item);
}

/// 握手没做成：附上程序标准错误的最后几行。shell 说找不到命令里的程序（没装）的，换成说清楚怎么装、
/// 装好后怎么登录（[`missing_program`]）。
fn failure(err: anyhow::Error, tail: &Tail, command: &str) -> anyhow::Error {
    // 程序一下子就退出时标准错误可能还没收完
    let tail = tail.settled();
    let word = fr_core::preset::program_of(command);
    if !word.is_empty() && (tail.iter()).any(|line| fr_core::programs::not_found_line(line, &word))
    {
        return anyhow::anyhow!(missing_program(&word, cfg!(windows)));
    }
    match tail.is_empty() {
        true => err,
        false => anyhow::anyhow!("{err:#}\n{}", tail.join("\n")),
    }
}

/// 主机上找不到程序 `word` 时说的：认得的给出安装命令（[`fr_core::programs::install_for`]）。
/// `windows`：主机是 Windows。
pub(crate) fn missing_program(word: &str, windows: bool) -> String {
    match fr_core::programs::install_for(word, windows) {
        Some((cmd, false)) => fr_core::tf!(
            "主机上找不到 {word}，可能还没安装。请在终端里运行 {cmd} 安装，装好后运行 {word} 登录。",
            word,
            cmd
        ),
        Some((cmd, true)) => fr_core::tf!(
            "主机上找不到 {word}，可能还没安装。请在终端里运行 {cmd} 安装（需 Node.js 和 npm），装好后运行 {word} 登录。",
            word,
            cmd
        ),
        None => fr_core::tf!(
            "主机上找不到 {word}，可能还没安装。请先安装，装好后在终端里运行 {word} 登录。",
            word
        ),
    }
}

/// 收程序的标准错误，留最后几行（报错时附上）。
fn stderr_tail(stderr: std::process::ChildStderr) -> Arc<Tail> {
    let tail = Arc::new(Tail::default());
    let kept = tail.clone();
    std::thread::spawn(move || {
        keep_tail(stderr, &kept.lines, crate::launch_env::text_of);
        kept.finish();
    });
    tail
}

/// 一行一行按字节读 `from`，用 `decode` 解成文字，最后 12 行留在 `tail` 里。不能按 UTF-8 读：
/// 中文 Windows 上 cmd 说找不到程序用的是 GBK，按 UTF-8 读到那行就停了，提示和后面几行都没了。
fn keep_tail(from: impl std::io::Read, tail: &Mutex<Vec<String>>, decode: fn(&[u8]) -> String) {
    for line in crate::launch_env::lines_with(from, decode) {
        let line = line.trim();
        if line.is_empty() || crate::launch_env::noise(line) {
            continue;
        }
        crate::launch_env::keep_line(tail, line.to_string());
    }
}

/// 新建会话页列模型（`chat.caps`）。agy 问 `agy models`（借定时任务的那份，见 `crate::models`；
/// `refresh`：不用存着的，重新问程序），不开会话：`session/new` 会在程序那边留下一个会话。别的程序
/// 没有列模型的命令，只能照协议问：支持 `session/options` 的问它（不开会话），不然开一个会话读完
/// 就关（支持 `session/close` 的先关）。
pub(crate) fn probe(command: &str, refresh: bool, flavor: Flavor) -> Result<Caps> {
    if flavor == Flavor::Generic {
        return probe_session(command);
    }
    let list = crate::models::list(&fr_core::tasks::ModelAsk {
        style: fr_core::task::ArgStyle::Antigravity,
        command: command.to_string(),
        refresh,
    })?;
    let pairs: Vec<(String, String)> = (list.models.into_iter())
        .map(|model| (model.id, model.name))
        .collect();
    let options = Options::read(Flavor::Agy, &Value::Null);
    Ok(Caps {
        models: group_models(&pairs, ""),
        modes: options.caps_modes(),
        ..Default::default()
    })
}

/// 照协议问通用程序的模型、模式（见 [`probe`]）。在用户目录里起，问完就结束程序。
fn probe_session(command: &str) -> Result<Caps> {
    let home = std::path::PathBuf::from(fr_core::dir::home());
    let flavor = Flavor::Generic;
    let (tree, pipes) = crate::launch_env::spawn(command, &flavor.args(command), &home, &[], &[])?;
    let killer = tree.killer();
    std::thread::spawn(move || {
        let _ = tree.wait();
    });
    let tail = stderr_tail(pipes.stderr.context(tr("无法获取标准错误"))?);
    let mut io = Io {
        stdin: pipes.stdin.context(tr("无法获取标准输入"))?,
        reader: BufReader::new(pipes.stdout.context(tr("无法获取标准输出"))?),
        next_id: 0,
        auth_hint: String::new(),
    };
    let cwd = home.to_string_lossy().to_string();
    let asked = within(&killer, || -> Result<Value> {
        let init = io.call("initialize", initialize_params(Flavor::Generic))?;
        io.auth_hint = auth_hint(&init);
        let caps = &init["agentCapabilities"]["sessionCapabilities"];
        if caps
            .get("options")
            .is_some_and(|options| !options.is_null())
        {
            return io.call("session/options", json!({ "cwd": cwd }));
        }
        let opened = io.call("session/new", json!({ "cwd": cwd, "mcpServers": [] }))?;
        if caps.get("close").is_some_and(|close| !close.is_null())
            && let Some(session) = opened["sessionId"].as_str()
        {
            let _ = io.call("session/close", json!({ "sessionId": session }));
        }
        Ok(opened)
    });
    killer.kill();
    let result = match asked {
        Ok(result) => result,
        Err(err) => return Err(failure(err, &tail, command)),
    };
    let options = Options::read(flavor, &result);
    Ok(Caps {
        models: options.models.clone(),
        modes: options.caps_modes(),
        ..Default::default()
    })
}

/// 我们发的请求等的是什么回答。
enum Pending {
    /// `session/prompt`：回答就是这一轮完了
    Prompt,
    /// 换模型（`session/set_model` 或模型的 config option）：程序答应了才换（名字；深度一起换的
    /// 带着深度）
    Model(String, Option<String>),
    /// 换思考深度（深度的 config option）
    Effort(String),
    /// 换模式：程序答应了才换（我们的、程序的编号，连同本地的完全访问）
    Mode(String, String),
}

struct Acp {
    inner: Mutex<Inner>,
    killer: fr_core::exec::Killer,
    killed: AtomicBool,
    sink: Sink,
}

struct Inner {
    stdin: ChildStdin,
    next_id: u64,
    pending: HashMap<u64, Pending>,
    handler: Handler,
}

impl Inner {
    fn request(&mut self, method: &str, params: Value, pending: Pending) -> Result<()> {
        self.next_id += 1;
        let id = self.next_id;
        self.pending.insert(id, pending);
        write_line(
            &mut self.stdin,
            &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }),
        )
    }

    fn prompt(&mut self, content: Vec<Value>) -> Result<()> {
        self.handler.running = true;
        let session = self.handler.session.clone();
        self.request(
            "session/prompt",
            json!({ "sessionId": session, "prompt": content }),
            Pending::Prompt,
        )
    }
}

impl Acp {
    fn on_line(&self, value: &Value) {
        let mut guard = lock(&self.inner);
        let inner = &mut *guard;
        let has_method = value.get("method").is_some();
        let has_id = value.get("id").is_some_and(|id| !id.is_null());
        let replies = match (has_method, has_id) {
            (false, true) => {
                let Some(pending) = (value["id"].as_u64()).and_then(|id| inner.pending.remove(&id))
                else {
                    return;
                };
                let error = (value.get("error"))
                    .map(|e| e["message"].as_str().unwrap_or("error").to_string());
                let result = &value["result"];
                match (pending, error) {
                    (Pending::Model(base, effort), None) => {
                        let handler = &mut inner.handler;
                        handler.options.model = base.clone();
                        if let Some(effort) = &effort {
                            handler.options.effort = effort.clone();
                        }
                        self.sink.info(|info| {
                            info.model = base.clone();
                            if let Some(effort) = &effort {
                                info.effort = effort.clone();
                            }
                        });
                        handler.on_configs(&self.sink, &result["configOptions"]);
                    }
                    (Pending::Effort(effort), None) => {
                        inner.handler.options.effort = effort.clone();
                        self.sink.info(|info| info.effort = effort.clone());
                        inner
                            .handler
                            .on_configs(&self.sink, &result["configOptions"]);
                    }
                    (Pending::Mode(mode, theirs), None) => {
                        let handler = &mut inner.handler;
                        handler.options.mode = theirs;
                        handler.full = mode == "full" && !handler.options.native_full();
                        self.sink.info(|info| info.mode = mode.clone());
                        handler.on_configs(&self.sink, &result["configOptions"]);
                    }
                    // 程序不答应：原来的不动，对话里写原因
                    (Pending::Model(..) | Pending::Effort(_) | Pending::Mode(..), Some(error)) => {
                        notice(&self.sink, fr_core::tf!("更换失败：{err}", err = error));
                    }
                    (Pending::Prompt, error) => {
                        inner
                            .handler
                            .on_prompt_done(&self.sink, &value["result"], error);
                        // 排着的话：这一轮完了接着发。写不进去的标未送达，这一轮算失败
                        if let Some((id, content)) = inner.handler.queue.pop_front() {
                            self.sink.delivered(&id);
                            self.sink.begin_turn();
                            if inner.prompt(content).is_err() {
                                inner.handler.running = false;
                                self.sink.undelivered(&id);
                                self.sink.end_turn(TurnEnd::Failed);
                            }
                        }
                    }
                }
                Vec::new()
            }
            (true, true) => inner.handler.on_request(&self.sink, value),
            (true, false) => match value["method"].as_str() {
                Some("session/update") => {
                    (inner.handler).on_update(&self.sink, &value["params"]["update"]);
                    Vec::new()
                }
                Some("elicitation/complete") => {
                    (inner.handler).on_complete(&self.sink, &value["params"])
                }
                _ => Vec::new(),
            },
            (false, false) => Vec::new(),
        };
        for reply in replies {
            let _ = write_line(&mut inner.stdin, &reply);
        }
    }
}

/// 一句话 → `session/prompt` 的内容。`images`：程序收图片（没说收的不发，对话里写一句）。
fn content_of(message: &Message, images: bool, sink: &Sink) -> Vec<Value> {
    let mut content = Vec::new();
    if !images && !message.images.is_empty() {
        notice(sink, tr("这个程序不收图片，图片没有发出。").to_string());
    }
    for image in message.images.iter().filter(|_| images) {
        content.push(json!({
            "type": "image",
            "mimeType": image.image.mime,
            "data": fr_core::b64::encode(&image.bytes),
        }));
    }
    if !message.text.is_empty() {
        content.push(json!({ "type": "text", "text": message.text }));
    }
    content
}

impl Driver for Acp {
    fn send(&self, message: &Message, how: Delivery) -> Result<()> {
        let mut inner = lock(&self.inner);
        let content = content_of(message, inner.handler.images, &self.sink);
        match (how, inner.handler.running) {
            (Delivery::Start, _) => inner.prompt(content),
            // 排着的，这一轮刚好完了：照交出排着的那样记进对话再发；写不进去的这一轮算失败
            (_, false) => {
                self.sink.delivered(&message.id);
                self.sink.begin_turn();
                let sent = inner.prompt(content);
                if sent.is_err() {
                    inner.handler.running = false;
                    self.sink.undelivered(&message.id);
                    self.sink.end_turn(TurnEnd::Failed);
                }
                sent
            }
            (_, true) => {
                inner.handler.queue.push_back((message.id.clone(), content));
                Ok(())
            }
        }
    }

    fn answer(&self, ask: &Ask, answer: &Answer) -> Result<()> {
        let mut inner = lock(&self.inner);
        let pending = (inner.handler.asks.remove(&ask.id)).context(tr("此问题已回答"))?;
        let result = match &pending {
            PendingAsk::Permission { options, .. } => {
                // 选的是程序给的选项（编号原样）；别的（客户端通用的「拒绝」）找它的拒绝
                let option = match options.iter().any(|(id, _)| *id == answer.choice) {
                    true => answer.choice.clone(),
                    false => (options.iter())
                        .find(|(_, kind)| kind.starts_with("reject"))
                        .map(|(id, _)| id.clone())
                        .unwrap_or_default(),
                };
                let outcome = match option.is_empty() {
                    true => json!({ "outcome": "cancelled" }),
                    false => json!({ "outcome": "selected", "optionId": option }),
                };
                json!({ "outcome": outcome })
            }
            // 跳过是不给；填得不对的报错，卡片留着再答
            PendingAsk::Form { fields, .. } => match answer.answers.is_empty() {
                true => json!({ "action": "decline" }),
                false => match elicit::content(fields, &answer.answers) {
                    Ok(content) => json!({ "action": "accept", "content": content }),
                    Err(err) => {
                        inner.handler.asks.insert(ask.id.clone(), pending);
                        return Err(err);
                    }
                },
            },
            PendingAsk::Url { .. } => match answer.choice == "accept" {
                true => json!({ "action": "accept" }),
                false => json!({ "action": "decline" }),
            },
        };
        let written = write_line(
            &mut inner.stdin,
            &json!({ "jsonrpc": "2.0", "id": pending.request(), "result": result }),
        );
        // 没写进去：放回待答，卡片还能再点（同 OpenCode）
        if written.is_err() {
            inner.handler.asks.insert(ask.id.clone(), pending);
        }
        written
    }

    fn notes(&self) -> bool {
        false
    }

    fn queues(&self) -> bool {
        true
    }

    fn unqueue(&self, id: &str) -> bool {
        let mut inner = lock(&self.inner);
        let queue = &mut inner.handler.queue;
        let before = queue.len();
        queue.retain(|(queued, _)| queued != id);
        queue.len() != before
    }

    fn interrupt(&self) -> Result<()> {
        let mut guard = lock(&self.inner);
        let inner = &mut *guard;
        if !inner.handler.running {
            return Ok(());
        }
        inner.handler.interrupted = true;
        // 等着回答的请求先回「取消」
        for (id, ask) in inner.handler.asks.drain() {
            self.sink.answered(&id);
            let _ = write_line(
                &mut inner.stdin,
                &json!({ "jsonrpc": "2.0", "id": ask.request(), "result": ask.cancelled() }),
            );
        }
        let session = inner.handler.session.clone();
        write_line(
            &mut inner.stdin,
            &json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": session } }),
        )
    }

    /// 换模型、深度、权限模式：程序答应了才改显示和本地的完全访问（见 [`Pending::Model`]）。
    fn set(&self, set: &Set) -> Result<()> {
        let info = self.sink.current();
        let caps = sink_caps(&self.sink);
        let mut inner = lock(&self.inner);
        let session = inner.handler.session.clone();
        let options = inner.handler.options.clone();
        if let Some(mode) = &set.mode {
            match options.theirs(mode).filter(|_| options.has_modes) {
                Some(theirs) => {
                    let (method, params) = options.mode_request(&session, &theirs);
                    inner.request(method, params, Pending::Mode(mode.clone(), theirs))?;
                }
                // 程序没有模式（「每次询问」照它自己的、完全访问由我们放行）：只改这边
                None => {
                    inner.handler.full = mode == "full" && !options.native_full();
                    self.sink.info(|info| info.mode = mode.clone());
                }
            }
        }
        if set.model.is_none() && set.effort.is_none() {
            return Ok(());
        }
        if options.effort_in_model() {
            // agy：深度写在模型名里，换哪个都是换模型
            let model = set.model.clone().unwrap_or(info.model.clone());
            let (base, named) = split_effort(&model);
            let effort = match (named, &set.effort) {
                ("", Some(effort)) => effort.clone(),
                ("", None) => keep_effort(&caps, base, &info.effort),
                (named, _) => named.to_string(),
            };
            let (method, params) = options.model_request(&session, base, &effort);
            return inner.request(
                method,
                params,
                Pending::Model(base.to_string(), Some(effort)),
            );
        }
        if let Some(model) = set.model.as_ref().filter(|model| **model != info.model) {
            let (method, params) = options.model_request(&session, model, "");
            inner.request(method, params, Pending::Model(model.clone(), None))?;
        }
        if let Some(effort) = set.effort.as_ref().filter(|effort| **effort != info.effort)
            && let Some((method, params)) = options.effort_request(&session, effort)
        {
            inner.request(method, params, Pending::Effort(effort.clone()))?;
        }
        Ok(())
    }

    fn kill(&self) {
        self.killed.store(true, Ordering::SeqCst);
        self.killer.kill();
    }

    fn process(&self) -> Option<(u32, bool)> {
        self.killer.pid().map(|pid| (pid, true))
    }
}

/// 等人回答的批准。
enum PendingAsk {
    /// `session/request_permission`：程序给的选项 (编号, 类别 `allow_once` 这些)
    Permission {
        request: Value,
        options: Vec<(String, String)>,
    },
    /// `elicitation/create` 的表单（[`elicit::form`]）
    Form {
        request: Value,
        fields: Vec<elicit::Field>,
    },
    /// `elicitation/create` 的链接
    Url {
        request: Value,
        /// `elicitationId`：程序做完了发 `elicitation/complete` 带着它
        id: String,
    },
}

impl PendingAsk {
    /// 程序那边的请求编号（原样回）
    fn request(&self) -> &Value {
        match self {
            PendingAsk::Permission { request, .. }
            | PendingAsk::Form { request, .. }
            | PendingAsk::Url { request, .. } => request,
        }
    }

    /// 不答了（打断）回的
    fn cancelled(&self) -> Value {
        match self {
            PendingAsk::Permission { .. } => json!({ "outcome": { "outcome": "cancelled" } }),
            PendingAsk::Form { .. } | PendingAsk::Url { .. } => json!({ "action": "cancel" }),
        }
    }
}

/// 读程序的通知和请求、改会话（不碰进程，测试直接喂 JSON）。
#[derive(Default)]
struct Handler {
    session: String,
    /// `session/prompt` 还没回
    running: bool,
    /// 干活时说的：(编号, 内容)，这一轮完了再发
    queue: VecDeque<(String, Vec<Value>)>,
    asks: HashMap<String, PendingAsk>,
    /// 工具调用到现在为止的样子（`tool_call_update` 只带变了的，合进来）
    calls: HashMap<String, Value>,
    /// 正逐字接着的回复、思考
    message: Option<String>,
    thought: Option<String>,
    /// 完全访问（程序自己没有的）：要批准的直接放行
    full: bool,
    interrupted: bool,
    /// 程序报的模型、深度、模式（[`Options`]）
    options: Options,
    /// 开会话时回答里老的 `models`、`modes`：config options 更新时和它并起来重读
    legacy: Value,
    /// 程序收图片（`promptCapabilities.image`）
    images: bool,
    /// 说过做完了、没做成的压缩对话（`compactionId`）
    compactions: std::collections::HashSet<String>,
}

impl Handler {
    /// 程序报的模式（它的编号）显示出来。完全访问是我们放行的时候程序那边是 [`Options::full_base`]：
    /// 报了别的就不再是完全访问，本地放行跟着关。
    fn show_mode(&mut self, sink: &Sink, theirs: &str) {
        let Some(mode) = self.options.ours(theirs) else {
            return;
        };
        if self.full && self.options.full_base().as_deref() != Some(theirs) {
            self.full = false;
        }
        if !self.full {
            sink.info(|info| info.mode = mode.clone());
        }
    }

    /// 程序报了整份 config options（`config_option_update`、改设置的回答）：重读模型、深度、模式，
    /// 能选的和现在的都换上。不是数组的（老的接口的回答）不管。
    fn on_configs(&mut self, sink: &Sink, configs: &Value) {
        // agy 不看 config options（见 [`Options`]）：它的 `config_option_update` 也不管
        if !configs.is_array() || self.options.flavor == Flavor::Agy {
            return;
        }
        self.options = self.options.with_configs(configs, &self.legacy);
        let options = self.options.clone();
        sink.info(|info| {
            info.model = options.model.clone();
            info.effort = options.effort.clone();
        });
        let mut caps = sink_caps(sink);
        caps.models = options.models.clone();
        caps.modes = options.caps_modes();
        sink.caps(caps);
        self.show_mode(sink, &options.mode);
    }

    /// 正接着的回复、思考收尾（后面来了别的）。
    fn close_text(&mut self, sink: &Sink) {
        for id in [self.message.take(), self.thought.take()]
            .into_iter()
            .flatten()
        {
            if let Some(mut item) = sink.get(&id) {
                item.status = ItemStatus::Done;
                item.end = Some(now_ms());
                sink.item(item);
            }
        }
    }

    /// 接一段逐字的回复（`thought` 时是思考）。
    fn chunk(&mut self, sink: &Sink, text: &str, thought: bool) {
        if text.is_empty() {
            return;
        }
        let open = match thought {
            true => self.thought.clone(),
            false => self.message.clone(),
        };
        let id = match open {
            Some(id) => id,
            None => {
                self.close_text(sink);
                let id = sink.local_id();
                let body = match thought {
                    true => Body::Reasoning {
                        text: String::new(),
                    },
                    false => Body::Assistant {
                        text: String::new(),
                    },
                };
                sink.item(sink.new_item(id.clone(), ItemStatus::Running, body));
                match thought {
                    true => self.thought = Some(id.clone()),
                    false => self.message = Some(id.clone()),
                }
                id
            }
        };
        sink.append(&id, text);
    }

    fn on_update(&mut self, sink: &Sink, update: &Value) {
        let text = |value: &Value| value["text"].as_str().unwrap_or_default().to_string();
        match update["sessionUpdate"].as_str().unwrap_or_default() {
            "agent_message_chunk" => self.chunk(sink, &text(&update["content"]), false),
            "agent_thought_chunk" => self.chunk(sink, &text(&update["content"]), true),
            "tool_call" | "tool_call_update" => {
                self.close_text(sink);
                self.on_call(sink, update);
            }
            "plan" => {
                let todos: Vec<Todo> = (update["entries"].as_array().into_iter().flatten())
                    .map(|entry| Todo {
                        text: entry["content"].as_str().unwrap_or_default().to_string(),
                        state: match entry["status"].as_str() {
                            Some("completed") => TodoState::Done,
                            Some("in_progress") => TodoState::Active,
                            _ => TodoState::Pending,
                        },
                    })
                    .collect();
                let id = format!("plan-{}", sink.turn());
                let item = match sink.get(&id) {
                    Some(mut item) => {
                        item.body = Body::Todo { todos };
                        item
                    }
                    None => sink.new_item(id, ItemStatus::Done, Body::Todo { todos }),
                };
                sink.item(item);
            }
            "available_commands_update" => {
                let commands: Vec<Command> =
                    (update["availableCommands"].as_array().into_iter().flatten())
                        .filter_map(|command| {
                            Some(Command {
                                name: command["name"]
                                    .as_str()?
                                    .trim_start_matches('/')
                                    .to_string(),
                                detail: command["description"]
                                    .as_str()
                                    .unwrap_or_default()
                                    .to_string(),
                                hint: command["input"]["hint"]
                                    .as_str()
                                    .unwrap_or_default()
                                    .to_string(),
                                skill: false,
                            })
                        })
                        .collect();
                let mut caps = sink_caps(sink);
                caps.commands = commands;
                sink.caps(caps);
            }
            "current_mode_update" => {
                if let Some(theirs) = update["currentModeId"].as_str() {
                    self.options.mode = theirs.to_string();
                    self.show_mode(sink, theirs);
                }
            }
            "config_option_update" => self.on_configs(sink, &update["configOptions"]),
            "session_info_update" => {
                if let Some(title) = update["title"].as_str().filter(|title| !title.is_empty()) {
                    let title = title.to_string();
                    sink.info(|info| info.title = title.clone());
                }
            }
            "usage_update" => {
                let (used, max) = (update["used"].as_u64(), update["size"].as_u64());
                if let (Some(used), Some(max)) = (used, max.filter(|max| *max > 0)) {
                    sink.info(|info| info.context = Some(fr_core::agent::Context { used, max }));
                }
            }
            "notice" => {
                let field = |key: &str| update[key].as_str().unwrap_or_default().trim().to_string();
                let (title, detail) = (field("title"), field("description"));
                if !title.is_empty() {
                    let text = match detail.is_empty() {
                        true => title,
                        false => format!("{title}\n{detail}"),
                    };
                    notice_as(sink, text, update["severity"] != "info");
                }
            }
            // 压缩对话：做完了、没做成时说一声（同一次压缩只说一次）。留下的摘要不显示
            "compaction_update" => {
                let id = update["compactionId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                let status = update["status"].as_str().unwrap_or_default();
                if matches!(status, "completed" | "failed") && self.compactions.insert(id) {
                    match status {
                        "completed" => notice_as(sink, tr("对话已压缩").to_string(), false),
                        _ => {
                            let error = update["error"].as_str().unwrap_or_default().trim();
                            let text = match error.is_empty() {
                                true => tr("压缩对话没有成功").to_string(),
                                false => fr_core::tf!("压缩对话没有成功：{err}", err = error),
                            };
                            notice_as(sink, text, true);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// 工具调用（新的或更新的）→ 一条。
    fn on_call(&mut self, sink: &Sink, update: &Value) {
        let Some(id) = update["toolCallId"].as_str().filter(|id| !id.is_empty()) else {
            return;
        };
        let call = self
            .calls
            .entry(id.to_string())
            .or_insert_with(|| json!({}));
        if let (Some(call), Some(update)) = (call.as_object_mut(), update.as_object()) {
            for (key, value) in update {
                if !value.is_null() {
                    call.insert(key.clone(), value.clone());
                }
            }
        }
        let call = call.clone();
        let status = match call["status"].as_str() {
            Some("completed") => ItemStatus::Done,
            Some("failed") => ItemStatus::Failed,
            _ => ItemStatus::Running,
        };
        let body = call_body(&call);
        let mut item = match sink.get(id) {
            Some(mut item) => {
                item.body = body;
                item.status = status;
                item
            }
            None => sink.new_item(id, status, body),
        };
        if status != ItemStatus::Running {
            item.end = Some(now_ms());
            self.calls.remove(id);
        }
        sink.item(item);
    }

    fn on_request(&mut self, sink: &Sink, value: &Value) -> Vec<Value> {
        let request = value["id"].clone();
        let params = &value["params"];
        if value["method"] == "elicitation/create" {
            return self.on_elicitation(sink, request, params);
        }
        if value["method"] != "session/request_permission" {
            // 读写文件、终端：没说我们提供
            return vec![json!({
                "jsonrpc": "2.0",
                "id": request,
                "error": { "code": -32601, "message": "method not found" },
            })];
        }
        let call = &params["toolCall"];
        self.close_text(sink);
        self.on_call(sink, call);
        let options: Vec<(String, String)> = (params["options"].as_array().into_iter().flatten())
            .filter_map(|option| {
                Some((
                    option["optionId"].as_str()?.to_string(),
                    option["kind"].as_str().unwrap_or_default().to_string(),
                ))
            })
            .collect();
        if self.full {
            // 完全访问：放行（只有一次的先，没有用「以后都允许」）
            let allow = (options.iter().find(|(_, kind)| kind == "allow_once"))
                .or_else(|| options.iter().find(|(_, kind)| kind.starts_with("allow")));
            if let Some((option, _)) = allow {
                return vec![json!({
                    "jsonrpc": "2.0",
                    "id": request,
                    "result": { "outcome": { "outcome": "selected", "optionId": option } },
                })];
            }
        }
        let mut choices: Vec<Choice> = Vec::new();
        for (option, kind) in &options {
            let kind = match kind.as_str() {
                "allow_once" => ChoiceKind::Allow,
                "allow_always" => ChoiceKind::Always,
                "reject_once" | "reject_always" => ChoiceKind::Deny,
                _ => ChoiceKind::Other,
            };
            if choices.iter().any(|choice| choice.kind == kind) {
                continue;
            }
            choices.push(Choice {
                id: option.clone(),
                kind,
                label: String::new(),
            });
        }
        let ask_id = format!("r{}", request.to_string().trim_matches('"'));
        let item = call["toolCallId"].as_str().unwrap_or_default().to_string();
        self.asks
            .insert(ask_id.clone(), PendingAsk::Permission { request, options });
        sink.ask(Ask {
            id: ask_id,
            item,
            kind: AskKind::Approve {
                title: call["title"].as_str().unwrap_or_default().to_string(),
                detail: String::new(),
                choices,
            },
        });
        Vec::new()
    }

    /// `elicitation/create`：表单列成问题，链接列成卡片（[`elicit`]）。
    fn on_elicitation(&mut self, sink: &Sink, request: Value, params: &Value) -> Vec<Value> {
        self.close_text(sink);
        let ask_id = format!("e{}", request.to_string().trim_matches('"'));
        let item = params["toolCallId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let message = params["message"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_string();
        let (kind, pending) = match params["mode"].as_str() {
            Some("form") => {
                let (questions, fields) = elicit::form(params);
                (
                    AskKind::Question { questions },
                    PendingAsk::Form { request, fields },
                )
            }
            Some("url") => (
                AskKind::Approve {
                    title: match message.is_empty() {
                        true => tr("程序要你在网页上完成一步").to_string(),
                        false => message,
                    },
                    detail: elicit::url_detail(params),
                    choices: elicit::url_choices(),
                },
                PendingAsk::Url {
                    request,
                    id: params["elicitationId"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                },
            ),
            // 以后的模式认不得：不给
            _ => {
                return vec![json!({
                    "jsonrpc": "2.0",
                    "id": request,
                    "result": { "action": "decline" },
                })];
            }
        };
        self.asks.insert(ask_id.clone(), pending);
        sink.ask(Ask {
            id: ask_id,
            item,
            kind,
        });
        Vec::new()
    }

    /// `elicitation/complete`：链接那一步程序那边已经做完了。卡片还没点的收起来、替人回「打开了」。
    fn on_complete(&mut self, sink: &Sink, params: &Value) -> Vec<Value> {
        let Some(done) = params["elicitationId"].as_str().filter(|id| !id.is_empty()) else {
            return Vec::new();
        };
        let found = (self.asks.iter())
            .find(|(_, ask)| matches!(ask, PendingAsk::Url { id, .. } if id == done))
            .map(|(ask_id, _)| ask_id.clone());
        let Some(ask_id) = found else {
            return Vec::new();
        };
        let ask = self.asks.remove(&ask_id).expect("刚找到的");
        sink.answered(&ask_id);
        vec![json!({ "jsonrpc": "2.0", "id": ask.request(), "result": { "action": "accept" } })]
    }

    /// `session/prompt` 回了：这一轮完了。
    fn on_prompt_done(&mut self, sink: &Sink, result: &Value, error: Option<String>) {
        self.close_text(sink);
        let end = match (error, result["stopReason"].as_str(), self.interrupted) {
            (Some(text), ..) => {
                let id = sink.local_id();
                let mut item = sink.new_item(id, ItemStatus::Failed, Body::Error { text });
                item.end = Some(item.at);
                sink.item(item);
                TurnEnd::Failed
            }
            (None, Some("cancelled"), _) | (None, _, true) => TurnEnd::Stopped,
            (None, Some("refusal"), _) => TurnEnd::Failed,
            (None, Some(reason @ ("max_tokens" | "max_turn_requests")), _) => {
                let id = sink.local_id();
                let text = format!("{}（{reason}）", tr("已达到上限，本轮已停止"));
                let mut item =
                    sink.new_item(id, ItemStatus::Done, Body::Notice { text, warn: true });
                item.end = Some(item.at);
                sink.item(item);
                TurnEnd::Done
            }
            _ => TurnEnd::Done,
        };
        for id in self.asks.keys() {
            sink.answered(id);
        }
        self.asks.clear();
        self.calls.clear();
        self.running = false;
        self.interrupted = false;
        sink.end_turn(end);
    }
}

/// 现在的能力（改一部分再交回去）。
fn sink_caps(sink: &Sink) -> Caps {
    sink.with(|_, core| core.state.caps.clone())
        .unwrap_or_default()
}

/// 程序报的路径：agy 在 Windows 上写成 `/C:/x`，去掉开头的 `/`。
fn local_path(path: &str) -> String {
    let bytes = path.as_bytes();
    match bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':'
    {
        true => path[1..].to_string(),
        false => path.to_string(),
    }
}

/// 工具调用的内容里的文字。
fn call_text(call: &Value) -> String {
    let parts: Vec<&str> = (call["content"].as_array().into_iter().flatten())
        .filter_map(|block| match block["type"].as_str() {
            Some("content") => block["content"]["text"].as_str(),
            Some("text") => block["text"].as_str(),
            _ => None,
        })
        .collect();
    parts.join("\n")
}

/// 留尾部 `max` 字节（在字符边界上）。
fn tail(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut at = text.len() - max;
    while !text.is_char_boundary(at) {
        at += 1;
    }
    text[at..].to_string()
}

/// 工具调用 → 一条的内容。按 ACP 的 `kind` 分：运行命令、改文件、读、搜、取网页，别的是通用的工具。
fn call_body(call: &Value) -> Body {
    let title = call["title"].as_str().unwrap_or_default().to_string();
    let raw = &call["rawInput"];
    let field = |keys: &[&str]| {
        (keys.iter())
            .find_map(|key| raw[*key].as_str())
            .unwrap_or_default()
            .to_string()
    };
    let path = local_path(
        (call["locations"].as_array().into_iter().flatten())
            .find_map(|location| location["path"].as_str())
            .unwrap_or_default(),
    );
    let output = match call["rawOutput"]["output"].as_str() {
        Some(output) => output.to_string(),
        None => call_text(call),
    };
    let tool = |class: ToolClass, target: String| Body::Tool {
        class,
        name: call["name"].as_str().unwrap_or(&title).to_string(),
        target,
        detail: String::new(),
        input: match raw.is_null() {
            true => String::new(),
            false => serde_json::to_string_pretty(raw).unwrap_or_default(),
        },
        output: tail(&call_text(call), OUTPUT_MAX),
    };
    match call["kind"].as_str().unwrap_or_default() {
        "execute" => Body::Command {
            command: match field(&["CommandLine", "command", "cmd"]) {
                command if command.is_empty() => title,
                command => command,
            },
            cwd: field(&["Cwd", "cwd"]),
            detail: field(&["toolSummary", "description"]),
            output: tail(&output, OUTPUT_MAX),
            exit: call["rawOutput"]["exit_code"]
                .as_i64()
                .map(|code| code as i32),
            background: false,
        },
        "edit" | "delete" | "move" => {
            let mut files: Vec<FileEdit> = (call["content"].as_array().into_iter().flatten())
                .filter(|block| block["type"] == "diff")
                .map(|diff| {
                    let path = local_path(diff["path"].as_str().unwrap_or_default());
                    let new = diff["newText"].as_str().unwrap_or_default();
                    match diff["oldText"].as_str() {
                        None => FileEdit::new(path, EditOp::Add, fr_core::agent::whole_file(new)),
                        Some(old) => FileEdit::new(
                            path,
                            EditOp::Update,
                            vec![fr_core::agent::replace_hunk(old, new)],
                        ),
                    }
                })
                .collect();
            if files.is_empty() && !path.is_empty() {
                let op = match call["kind"].as_str() {
                    Some("delete") => EditOp::Delete,
                    Some("move") => EditOp::Move,
                    _ => EditOp::Update,
                };
                files.push(FileEdit::new(path, op, Vec::new()));
            }
            let failed = call["status"] == "failed";
            Body::Edit {
                files,
                output: match failed {
                    true => tail(&output, OUTPUT_MAX),
                    false => String::new(),
                },
            }
        }
        "read" => tool(
            ToolClass::Read,
            if path.is_empty() { title.clone() } else { path },
        ),
        "search" => tool(ToolClass::Search, title.clone()),
        "fetch" => tool(ToolClass::Fetch, title.clone()),
        _ => tool(ToolClass::Other, title.clone()),
    }
}

#[cfg(test)]
#[path = "acp_tests.rs"]
mod tests;

#[path = "acp_elicit.rs"]
mod elicit;

#[path = "acp_login.rs"]
mod login;
