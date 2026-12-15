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
use std::io::{BufReader, Write as _};
use std::process::{ChildStdin, ChildStdout};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use fr_core::agent::{
    Answer, Ask, AskKind, Body, Caps, Choice, ChoiceKind, Command, EditOp, Fail, FileEdit,
    ItemStatus, Mode, Model, Set, Status, Todo, TodoState, ToolClass, TurnEnd,
};
use fr_core::i18n::tr;
use fr_core::program::{Driver as ChatDriver, Program};
use serde_json::{Value, json};

use super::{Delivery, Driver, Message, Sink, StartArgs, lock, now_ms};
use crate::launch_env::Tail;

/// 握手每一步最多等多久
const HANDSHAKE_WAIT: Duration = Duration::from_secs(90);
/// 命令、工具的输出最多留这么多（尾部）
const OUTPUT_MAX: usize = 64 * 1024;

/// 哪种 ACP 程序（程序表的 [`Driver`]）。Antigravity CLI 有几处自己的写法（思考深度写在模型名里、新建
/// 会话页问 `agy models`、默认用 `auto`），照它原来的；别的照协议本身读。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Flavor {
    #[default]
    Agy,
    /// 预设里填的 ACP 命令（`qwen --acp`）原样运行
    Generic,
}

impl Flavor {
    fn of(program: Program) -> Flavor {
        match program.driver() {
            Some(ChatDriver::Agy) => Flavor::Agy,
            _ => Flavor::Generic,
        }
    }
}

/// 启动程序时跟在程序后面的参数：agy 的命令是终端预设的，照程序表（`acp`）；别的是 ACP 命令里写的。
fn acp_args(program: Program, command: &str) -> Vec<String> {
    match (Flavor::of(program), program.spec().chat.as_ref()) {
        (Flavor::Agy, Some(chat)) => chat.acp.iter().map(|arg| arg.to_string()).collect(),
        _ => fr_core::task::program_args(command),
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

/// agy 的模式 → 我们的：只认它那四种（原来就这样）。别家的写法（`yolo`、`build` 这些）在 agy 上
/// 不认：它要是列了，没跟真的 agy 核对过是什么意思，完全访问照旧由我们放行。
fn agy_mode(id: &str) -> Option<&'static str> {
    match id {
        "default" => Some("supervised"),
        "accept-edits" | "acceptEdits" => Some("edits"),
        "plan" => Some("plan"),
        "auto" => Some("auto"),
        _ => None,
    }
}

/// 我们的模式 → agy 的（它没列出来的也照这个发，原来就这样）。完全访问用 `auto`，要批准的我们放行。
fn agy_mode_id(ours: &str) -> &'static str {
    match ours {
        "supervised" => "default",
        "edits" => "accept-edits",
        "plan" => "plan",
        _ => "auto",
    }
}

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
    /// 思考深度单独一项的：现在的模型能选的几档
    efforts: Vec<String>,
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
        // 思考深度单独一项的：程序报的是现在这个模型能选的几档，只标给现在的模型。别的模型有哪几档
        // 要换过去才知道（程序每次回整份设置）：OpenCode 每个模型的档位不一样，没有档位的模型这一项
        // 干脆不报。都标成一样的话，新建会话页上别的模型列的就是不存在的档位
        if let Some(config) = config_of(configs, "thought_level") {
            let efforts: Vec<String> = (select_values(config).into_iter())
                .map(|(id, _)| id)
                .collect();
            let current = config["currentValue"].as_str().unwrap_or_default();
            options.effort_config = config["id"].as_str().map(str::to_string);
            options.effort = current.to_string();
            let at = (options.models.iter())
                .position(|model| model.id == options.model)
                .or_else(|| options.models.iter().position(|model| model.default));
            if let Some(model) = at.and_then(|at| options.models.get_mut(at)) {
                model.efforts = efforts.clone();
                model.effort = current.to_string();
            }
            options.efforts = efforts;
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
        let known = |id: &str| match flavor {
            Flavor::Agy => agy_mode(id),
            Flavor::Generic => our_mode(id),
        };
        let mapped: Vec<&str> = their_modes.iter().filter_map(|id| known(id)).collect();
        for theirs in their_modes.iter() {
            let ours = match known(theirs) {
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

    /// 程序的模式 → 我们的：先查它列的，没列的照通用的写法认（agy 只认它那四种）。
    fn ours(&self, theirs: &str) -> Option<String> {
        (self.modes.iter())
            .find(|(_, id)| id == theirs)
            .map(|(ours, _)| ours.clone())
            .or_else(|| {
                let known = match self.flavor {
                    Flavor::Agy => agy_mode(theirs),
                    Flavor::Generic => our_mode(theirs),
                };
                known.map(str::to_string)
            })
    }

    /// 我们的模式 → 程序的；完全访问程序没有的，用 [`Self::full_base`]。None 是不用改（程序没有
    /// 模式）。agy 没列出来的照它已知的写法（[`agy_mode_id`]）。
    fn theirs(&self, ours: &str) -> Option<String> {
        let listed = |ours: &str| {
            (self.modes.iter())
                .find(|(id, _)| id == ours)
                .map(|(_, theirs)| theirs.clone())
        };
        match listed(ours) {
            Some(theirs) => Some(theirs),
            None if ours == "full" => self.full_base(),
            None if self.flavor == Flavor::Agy => Some(agy_mode_id(ours).to_string()),
            None => None,
        }
    }

    /// 运行中换模式要不要告诉程序：报了模式的才告诉；agy 不管报没报都认 `session/set_mode`
    /// （原来就一直发）。
    fn sets_mode(&self) -> bool {
        self.has_modes || self.flavor == Flavor::Agy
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
        match self.flavor {
            // agy 一直是 `auto`，列没列都一样
            Flavor::Agy => Some(find("auto").unwrap_or_else(|| agy_mode_id("full").to_string())),
            Flavor::Generic => find("auto").or_else(|| find("supervised")),
        }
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

    /// 改思考深度的请求（深度单独一项的程序）。现在的模型不能选深度、没有这一档的，是 Err(给人看的
    /// 原因)：不发给程序（发了它也只回一句「参数不对」）。`known` 是 false 时（刚换了模型、程序
    /// 还没报新模型的几档）不查有没有这一档，交给程序说。
    fn effort_change(
        &self,
        session: &str,
        effort: &str,
        known: bool,
    ) -> Result<(&'static str, Value), String> {
        // 说模型用它显示的名字（编号有的很长：Qwen 的是 `$runtime|openai|…`）
        let listed = self.models.iter().find(|model| model.id == self.model);
        let model = match (listed, self.model.is_empty()) {
            (Some(model), _) => Some(model.label().to_string()),
            (None, true) => None,
            (None, false) => Some(self.model.clone()),
        };
        let Some(config) = &self.effort_config else {
            return Err(match model {
                Some(model) => fr_core::tf!("{model} 不支持思考深度", model),
                None => tr("当前模型不支持思考深度").to_string(),
            });
        };
        if known && !self.efforts.iter().any(|level| level == effort) {
            return Err(match model {
                Some(model) => fr_core::tf!("{model} 不支持思考深度 {effort}", model, effort),
                None => fr_core::tf!("当前模型不支持思考深度 {effort}", effort),
            });
        }
        Ok((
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
        true => tr("请先在终端中运行此程序登录。").to_string(),
        false => format!(
            "{}\n{}",
            tr("请先登录。支持的登录方式："),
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
    /// 握手时程序问人的（`elicitation/create`，不属于哪个会话：登录时要人在网页上点一下这类）
    /// 卡片放进哪个会话；没有会话的（新建页读模型）是 None，回「取消」
    asker: Option<Sink>,
    /// 正等着人回答：握手这时不计时（[`within_for`]）
    hold: Arc<AtomicBool>,
}

impl Io {
    fn new(stdin: ChildStdin, stdout: ChildStdout) -> Io {
        Io {
            stdin,
            reader: BufReader::new(stdout),
            next_id: 0,
            auth_hint: String::new(),
            asker: None,
            hold: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 握手时程序发来的提问：有会话的照会话里那样列成卡片、等人回答（回答从启动的线程收，见
    /// [`Sink::ask_while_starting`]），填得不对的说一声再问；没处放的回「取消」。返回回给程序的
    /// `result` 或 `error`。
    fn ask_person(&self, request: &Value) -> Value {
        let cancel = json!({ "result": { "action": "cancel" } });
        let Some(sink) = &self.asker else {
            return cancel;
        };
        let (kind, pending) = match elicitation_ask(request["id"].clone(), &request["params"]) {
            Ok(ask) => ask,
            Err(error) => return error,
        };
        self.hold.store(true, Ordering::SeqCst);
        let result = loop {
            let id = format!("e{}", sink.local_id());
            let ask = Ask {
                id: id.clone(),
                item: String::new(),
                kind: kind.clone(),
            };
            let Some(answers) = sink.ask_while_starting(ask) else {
                break None;
            };
            let answer = loop {
                match answers.recv_timeout(Duration::from_millis(500)) {
                    Ok(answer) => break Some(answer),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) if !sink.closed() => {}
                    Err(_) => break None,
                }
            };
            sink.done_asking_while_starting();
            let Some(answer) = answer else {
                break None;
            };
            match pending.reply(&answer) {
                Ok(result) => break Some(result),
                // 填得不对：说是哪里不对，再问一遍
                Err(err) => notice_as(sink, format!("{err:#}"), true),
            }
        };
        self.hold.store(false, Ordering::SeqCst);
        match result {
            Some(result) => json!({ "result": result }),
            None => cancel,
        }
    }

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
            if !crate::launch_env::read_json_line(&mut self.reader, &mut line)? {
                bail!(tr("程序已退出"));
            }
            super::debug_log("acp", line.trim_end());
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            // 握手时程序发来的请求：提问（`elicitation/create`）列成卡片等人回答；别的不认，回它
            // 没有这个方法，别让它干等
            if value.get("method").is_some() && value.get("id").is_some() {
                let result = match value["method"].as_str() {
                    Some("elicitation/create") => self.ask_person(&value),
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
                    let message = error_text(error);
                    // `auth_required`：只有开会话时的才是要先登录。别的请求（换模型、换深度）回同一个
                    // 号的是别的事（额度不够这类），照它说的报，不说成要登录
                    let opening =
                        matches!(method, "session/new" | "session/load" | "session/resume");
                    if opening
                        && error["code"].as_i64() == Some(-32000)
                        && !self.auth_hint.is_empty()
                    {
                        return Err(AuthRequired(format!("{message}\n{}", self.auth_hint)).into());
                    }
                    bail!("{message}");
                }
                return Ok(value["result"].clone());
            }
        }
    }
}

/// 回答里的错误写成一句：`message` 后面带上 `data` 里的细节（字符串，或其中 `details`、`message`、
/// `detail` 的字符串）。有的程序只说「Internal error」，原因在 `data` 里。
fn error_text(error: &Value) -> String {
    let message = error["message"].as_str().unwrap_or("error").trim();
    let data = &error["data"];
    let detail = (data.as_str())
        .or_else(|| {
            ["details", "message", "detail"]
                .into_iter()
                .find_map(|key| data[key].as_str())
        })
        .map(str::trim)
        .unwrap_or_default();
    if detail.is_empty() || message.contains(detail) {
        message.to_string()
    } else if detail.contains(message) {
        detail.to_string()
    } else {
        format!("{message}: {detail}")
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
/// `hold`（[`Io::hold`]）为真时是在等人回答程序的提问，不计时：答完了重新算。
fn within<T>(
    killer: &fr_core::exec::Killer,
    hold: &Arc<AtomicBool>,
    steps: impl FnOnce() -> Result<T>,
) -> Result<T> {
    within_for(killer, HANDSHAKE_WAIT, hold, steps)
}

/// 同 [`within`]，最多等 `wait`。
fn within_for<T>(
    killer: &fr_core::exec::Killer,
    wait: Duration,
    hold: &Arc<AtomicBool>,
    steps: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let done = Arc::new(AtomicBool::new(false));
    let timed_out = Arc::new(AtomicBool::new(false));
    {
        let (done, timed_out, killer) = (done.clone(), timed_out.clone(), killer.clone());
        let hold = hold.clone();
        std::thread::spawn(move || {
            let mut deadline = std::time::Instant::now() + wait;
            loop {
                if done.load(Ordering::SeqCst) {
                    return;
                }
                if hold.load(Ordering::SeqCst) {
                    deadline = std::time::Instant::now() + wait;
                } else if std::time::Instant::now() >= deadline {
                    break;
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

/// 起好的程序：进程、读写它的那头、标准错误的最后几行。
struct Proc {
    tree: Arc<fr_core::exec::Tree>,
    killer: fr_core::exec::Killer,
    io: Io,
    tail: Arc<Tail>,
}

/// 启动程序（还没握手）。
fn launch(start: &StartArgs, program: Program) -> Result<Proc> {
    let (tree, pipes) = crate::launch_env::spawn(
        &start.command,
        &acp_args(program, &start.command),
        &start.cwd,
        &[],
        &super::kuai_env(start),
    )?;
    let killer = tree.killer();
    let stdin = pipes.stdin.context(tr("无法获取标准输入"))?;
    let stdout = pipes.stdout.context(tr("无法获取标准输出"))?;
    let stderr = pipes.stderr.context(tr("无法获取标准错误"))?;
    Ok(Proc {
        tree,
        killer,
        io: Io::new(stdin, stdout),
        tail: stderr_tail(stderr),
    })
}

/// 握手：`initialize`、开会话、设好选的模式、模型、深度。要先登录的，通用的程序在 Kuai 里登录
/// （[`login`]），登录好了再开：程序自己办的就在这条连接上再开；在终端里、在别处登录的，照规范重新
/// 连接（程序重新启动、重新 `initialize`，`proc` 换成新起的）。
fn shake(
    sink: &Sink,
    start: &StartArgs,
    program: Program,
    cwd: &str,
    proc: &mut Proc,
) -> Result<Shaken> {
    let flavor = Flavor::of(program);
    let initialize = |proc: &mut Proc| {
        // 通用的程序握手时问人的，卡片放进这个会话（agy 没说支持提问，照原来的）
        if flavor == Flavor::Generic {
            proc.io.asker = Some(sink.clone());
        }
        let hold = proc.io.hold.clone();
        within(&proc.killer, &hold, || {
            proc.io.call("initialize", initialize_params(flavor))
        })
    };
    let mut init = initialize(proc)?;
    let mut again = false;
    let (session, opened) = loop {
        proc.io.auth_hint = auth_hint(&init);
        let methods = login::methods(&init);
        let hold = proc.io.hold.clone();
        match within(&proc.killer, &hold, || {
            open_session(&mut proc.io, &init, start, cwd)
        }) {
            Ok(opened) => break opened,
            Err(err)
                if flavor == Flavor::Generic
                    && !methods.is_empty()
                    && err.downcast_ref::<AuthRequired>().is_some() =>
            {
                // 卡片上、会话列表里用程序自己报的名字，没报再用命令里的程序名
                let name = match agent_name(&init) {
                    name if name.is_empty() => fr_core::preset::program_of(&start.command),
                    name => name,
                };
                sink.info(|info| info.name = name.clone());
                let done = login::login(
                    sink,
                    &mut proc.io,
                    &proc.killer,
                    &methods,
                    start,
                    &name,
                    again,
                )?;
                again = true;
                if done == login::Done::Restart {
                    // 先结束原来的再起新的：有的程序同时只让开一个
                    proc.killer.end();
                    *proc = launch(start, program)?;
                    init = initialize(proc)?;
                }
            }
            Err(err) => return Err(err),
        }
    };
    let hold = proc.io.hold.clone();
    within(&proc.killer, &hold, || {
        settle(&mut proc.io, flavor, start, init, session, opened)
    })
}

pub(crate) fn start(sink: Sink, start: &StartArgs, program: Program) -> Result<Arc<dyn Driver>> {
    let flavor = Flavor::of(program);
    // 程序报自己的名字前（没装、握手失败的）先叫命令里的程序名，不叫「ACP」
    if flavor == Flavor::Generic && sink.current().name.is_empty() {
        let program = fr_core::preset::program_of(&start.command);
        sink.info(|info| info.name = program.clone());
    }
    // 别的程序未必自己规整目录：Qwen Code 开会话时去掉 `..`、接着原来的会话时不去，记录就找不到了
    let cwd = match flavor {
        Flavor::Agy => start.cwd.to_string_lossy().to_string(),
        Flavor::Generic => tidy_path(&start.cwd).to_string_lossy().to_string(),
    };
    let mut proc = launch(start, program)?;
    let shaken = shake(&sink, start, program, &cwd, &mut proc);
    let Proc {
        tree,
        killer,
        io,
        tail,
    } = proc;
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
                match crate::launch_env::read_json_line(&mut reader, &mut line) {
                    Ok(false) | Err(_) => break,
                    Ok(true) => {}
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
        // 写成 null 的是不支持（有的程序把没有的能力照样列出来）
        (caps["sessionCapabilities"].get("resume")).is_some_and(|resume| !resume.is_null()),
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
            // 模型换好了再设深度：能选哪几档跟着模型变，照换好之后程序报的。选的那一档这个模型
            // 没有的（记着的是另一个模型的档位），不设，对话里说一声
            let options = Options::read(flavor, &opened);
            if !start.effort.is_empty() && start.effort != options.effort {
                match options.effort_change(&session, &start.effort, true) {
                    Ok(request) => apply(&mut *io, &mut opened, request)?,
                    Err(why) => failed.push(why),
                }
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
            "主机上未找到 {word}（可能未安装）。请在终端中运行 {cmd} 安装，然后运行 {word} 登录。",
            word,
            cmd
        ),
        Some((cmd, true)) => fr_core::tf!(
            "主机上未找到 {word}（可能未安装）。请在终端中运行 {cmd} 安装（需要 Node.js 和 npm），然后运行 {word} 登录。",
            word,
            cmd
        ),
        None => fr_core::tf!(
            "主机上未找到 {word}（可能未安装）。请先安装，然后在终端中运行 {word} 登录。",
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
pub(crate) fn probe(command: &str, refresh: bool, program: Program) -> Result<Caps> {
    if Flavor::of(program) == Flavor::Generic {
        return probe_session(command);
    }
    let list = crate::models::list(&fr_core::tasks::ModelAsk {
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
    let args = fr_core::task::program_args(command);
    let (tree, pipes) = crate::launch_env::spawn(command, &args, &home, &[], &[])?;
    let killer = tree.killer();
    std::thread::spawn(move || {
        let _ = tree.wait();
    });
    let tail = stderr_tail(pipes.stderr.context(tr("无法获取标准错误"))?);
    let mut io = Io::new(
        pipes.stdin.context(tr("无法获取标准输入"))?,
        pipes.stdout.context(tr("无法获取标准输出"))?,
    );
    let cwd = home.to_string_lossy().to_string();
    let hold = io.hold.clone();
    let asked = within(&killer, &hold, || -> Result<Value> {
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
    /// 换模型，换好了接着设思考深度（深度单独一项的程序；模型、要设的深度）：新模型能选哪几档，
    /// 要它答应了、回了整份设置才知道，深度的请求等到这时候才发
    ModelThenEffort(String, String),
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
        self.sink.alive();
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
                let error = value.get("error").map(error_text);
                let code = value["error"]["code"].as_i64();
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
                    (Pending::ModelThenEffort(model, effort), None) => {
                        let handler = &mut inner.handler;
                        handler.options.model = model.clone();
                        self.sink.info(|info| info.model = model.clone());
                        // 回答里带着整份设置的，新模型能选的几档就在里面；没带的（老的
                        // `session/set_model`）不知道，有没有这一档交给程序说
                        let known = result["configOptions"].is_array();
                        handler.on_configs(&self.sink, &result["configOptions"]);
                        if effort != handler.options.effort {
                            let change =
                                (handler.options).effort_change(&handler.session, &effort, known);
                            match change {
                                // 写不进去的是程序没了：读的那头会收尾
                                Ok((method, params)) => {
                                    let _ = inner.request(method, params, Pending::Effort(effort));
                                }
                                Err(why) => {
                                    notice(&self.sink, fr_core::tf!("更换失败：{err}", err = why))
                                }
                            }
                        }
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
                    (
                        Pending::Model(..)
                        | Pending::ModelThenEffort(..)
                        | Pending::Effort(_)
                        | Pending::Mode(..),
                        Some(error),
                    ) => {
                        notice(&self.sink, fr_core::tf!("更换失败：{err}", err = error));
                    }
                    (Pending::Prompt, error) => {
                        let error = error.map(|text| {
                            let fail = match code {
                                // `auth_required`
                                Some(-32000) => Fail::Auth,
                                _ => super::guess_fail(&text),
                            };
                            (text, fail)
                        });
                        let unanswered =
                            (inner.handler).on_prompt_done(&self.sink, &value["result"], error);
                        // 先回掉这一轮里没等到回答的请求，再发下一句
                        for reply in unanswered {
                            let _ = write_line(&mut inner.stdin, &reply);
                        }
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
        notice(sink, tr("此程序不支持图片，图片未发送。").to_string());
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
        // 填得不对的报错，卡片留着再答
        let result = match pending.reply(answer) {
            Ok(result) => result,
            Err(err) => {
                inner.handler.asks.insert(ask.id.clone(), pending);
                return Err(err);
            }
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
            match options.theirs(mode).filter(|_| options.sets_mode()) {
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
        // 默认（空的）不改：程序的设置项没有「不设」
        let effort = set.effort.as_ref().filter(|effort| !effort.is_empty());
        match set.model.as_ref().filter(|model| **model != info.model) {
            // 模型和深度一起换的：先只换模型，程序答应了、报了新模型能选的几档再设深度。两个请求
            // 一起发的话，深度是照旧模型的几档发的，新模型没有这一档程序只回一句参数不对
            Some(model) => {
                let (method, params) = options.model_request(&session, model, "");
                let pending = match effort {
                    Some(effort) => Pending::ModelThenEffort(model.clone(), effort.clone()),
                    None => Pending::Model(model.clone(), None),
                };
                inner.request(method, params, pending)
            }
            None => match effort.filter(|effort| **effort != info.effort) {
                Some(effort) => match options.effort_change(&session, effort, true) {
                    Ok((method, params)) => {
                        inner.request(method, params, Pending::Effort(effort.clone()))
                    }
                    Err(why) => {
                        notice(&self.sink, fr_core::tf!("更换失败：{err}", err = why));
                        Ok(())
                    }
                },
                None => Ok(()),
            },
        }
    }

    fn kill(&self) {
        self.killed.store(true, Ordering::SeqCst);
        self.killer.kill();
    }

    fn process(&self) -> Option<(u32, bool)> {
        self.killer.pid().map(|pid| (pid, true))
    }
}

/// `session/request_permission` 的选项列成卡片上的：程序给几个列几个，带着它起的名字（`label`）。
///
/// 一类只有一个的照类别（批准、以后都允许、拒绝），客户端按类别写、名字跟在后面。同一类有几个的
/// （Qwen 运行命令给「这个项目里总是允许」「对这个用户总是允许」两个 `allow_always`，批准计划给
/// 两个 `allow_once`）光看类别分不出来：都算「其他」，照程序的名字原样列，哪个都选得到。
/// `reject_always` 在有 `reject_once` 时也照名字列（「拒绝」按钮是只拒绝这一次的那个）。
fn permission_choices(options: &Value) -> Vec<Choice> {
    let options: Vec<(&str, &str, &str)> = (options.as_array().into_iter().flatten())
        .filter_map(|option| {
            Some((
                option["optionId"].as_str()?,
                option["kind"].as_str().unwrap_or_default(),
                option["name"].as_str().unwrap_or_default().trim(),
            ))
        })
        .collect();
    let count = |kind: &str| options.iter().filter(|(_, k, _)| *k == kind).count();
    (options.iter())
        .map(|&(id, kind, name)| {
            let ours = match kind {
                "allow_once" => ChoiceKind::Allow,
                "allow_always" => ChoiceKind::Always,
                "reject_once" => ChoiceKind::Deny,
                "reject_always" if count("reject_once") == 0 => ChoiceKind::Deny,
                _ => ChoiceKind::Other,
            };
            match ours != ChoiceKind::Other && count(kind) == 1 {
                true => Choice {
                    id: id.to_string(),
                    kind: ours,
                    label: name.to_string(),
                },
                // 没起名字的拿编号当名字，总比一排「其他」强
                false => Choice {
                    id: id.to_string(),
                    kind: ChoiceKind::Other,
                    label: match name.is_empty() {
                        true => id.to_string(),
                        false => name.to_string(),
                    },
                },
            }
        })
        .collect()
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

    /// 人的回答 → 回给程序的 `result`。表单填得不对的是 Err（卡片留着再答）。
    fn reply(&self, answer: &Answer) -> Result<Value> {
        Ok(match self {
            PendingAsk::Permission { options, .. } => {
                // 选的是程序给的选项（编号原样）；别的（客户端通用的「拒绝」）找它的拒绝，只拒绝
                // 这一次的优先
                let option = match options.iter().any(|(id, _)| *id == answer.choice) {
                    true => answer.choice.clone(),
                    false => (options.iter().find(|(_, kind)| kind == "reject_once"))
                        .or_else(|| options.iter().find(|(_, kind)| kind.starts_with("reject")))
                        .map(|(id, _)| id.clone())
                        .unwrap_or_default(),
                };
                let outcome = match option.is_empty() {
                    true => json!({ "outcome": "cancelled" }),
                    false => json!({ "outcome": "selected", "optionId": option }),
                };
                json!({ "outcome": outcome })
            }
            // 跳过是不给
            PendingAsk::Form { fields, .. } => match answer.answers.is_empty() {
                true => json!({ "action": "decline" }),
                false => {
                    let content = elicit::content(fields, &answer.answers)?;
                    json!({ "action": "accept", "content": content })
                }
            },
            PendingAsk::Url { .. } => match answer.choice == "accept" {
                true => json!({ "action": "accept" }),
                false => json!({ "action": "decline" }),
            },
        })
    }
}

/// `elicitation/create`（`request` 是它的请求编号）→ 卡片的样子和等回答时记着的：表单列成问题，链接
/// 列成卡片（[`elicit`]）。没说过支持的模式（以后新加的）照规范回参数不对（-32602），是 Err 里那条。
fn elicitation_ask(request: Value, params: &Value) -> Result<(AskKind, PendingAsk), Value> {
    let message = params["message"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_string();
    match params["mode"].as_str() {
        Some("form") => {
            let (questions, fields) = elicit::form(params);
            Ok((
                AskKind::Question { questions },
                PendingAsk::Form { request, fields },
            ))
        }
        Some("url") => Ok((
            AskKind::Approve {
                title: match message.is_empty() {
                    true => tr("需要在网页中完成操作").to_string(),
                    false => message,
                },
                detail: elicit::url_detail(params),
                choices: elicit::url_choices(),
                custom: true,
            },
            PendingAsk::Url {
                request,
                id: params["elicitationId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            },
        )),
        _ => Err(json!({
            "error": { "code": -32602, "message": "unsupported elicitation mode" },
        })),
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
    /// 正接着的那条回复、思考在程序那边的 `messageId`（程序标了才有）
    message_id: Option<String>,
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
    /// 还在做的压缩对话到现在为止留下的摘要（`compactionId` → 文字）：做完时跟提示一起显示
    summaries: HashMap<String, String>,
}

/// 压缩对话的摘要最多显示这么多字：再长的截掉，对话里不该被一条提示占满
const SUMMARY_MAX: usize = 4000;

/// 摘要的内容块（`ContentBlock` 的数组）里的文字，一块接一块。
fn summary_text(blocks: &Value) -> String {
    (blocks.as_array().into_iter().flatten())
        .filter_map(|block| block["text"].as_str())
        .collect()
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
        self.message_id = None;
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

    /// 接一段逐字的回复（`thought` 时是思考）。`message` 是程序给这一段标的 `messageId`：和正接着
    /// 的那条不一样就是另一条了，前面的收尾、另起一条（没标的照旧接在后面）。
    fn chunk(&mut self, sink: &Sink, text: &str, thought: bool, message: Option<&str>) {
        if text.is_empty() {
            return;
        }
        if let (Some(now), Some(open)) = (message, self.message_id.as_deref())
            && now != open
        {
            self.close_text(sink);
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
        if let Some(now) = message {
            self.message_id = Some(now.to_string());
        }
        sink.append(&id, text);
    }

    fn on_update(&mut self, sink: &Sink, update: &Value) {
        let text = |value: &Value| value["text"].as_str().unwrap_or_default().to_string();
        match update["sessionUpdate"].as_str().unwrap_or_default() {
            "agent_message_chunk" => {
                let message = update["messageId"].as_str();
                self.chunk(sink, &text(&update["content"]), false, message)
            }
            "agent_thought_chunk" => {
                let message = update["messageId"].as_str();
                self.chunk(sink, &text(&update["content"]), true, message)
            }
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
            // 压缩对话留下的摘要，一块一块来的：接在这次压缩已有的后面。做完了的不再收
            "compaction_summary_chunk" => {
                let id = update["compactionId"].as_str().unwrap_or_default();
                if !self.compactions.contains(id)
                    && let Some(text) = update["content"]["text"].as_str()
                {
                    self.summaries
                        .entry(id.to_string())
                        .or_default()
                        .push_str(text);
                }
            }
            // 压缩对话：做完了、没做成时说一声（同一次压缩只说一次），做完的带上留下的摘要；取消的
            // 不说。带了 `summary` 的是整份摘要，换掉一块一块攒的（空的、null 是清掉）；没带的
            // 照攒的
            "compaction_update" => {
                let id = update["compactionId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                if self.compactions.contains(&id) {
                    return;
                }
                if let Some(summary) = update.get("summary") {
                    self.summaries.insert(id.clone(), summary_text(summary));
                }
                let status = update["status"].as_str().unwrap_or_default();
                let done = matches!(status, "completed" | "failed" | "cancelled");
                sink.compacting(!done);
                if !done {
                    return;
                }
                let summary = self.summaries.remove(&id).unwrap_or_default();
                self.compactions.insert(id);
                match status {
                    "completed" => {
                        let title = tr("对话已压缩");
                        let summary = summary.trim();
                        let text = match summary.char_indices().nth(SUMMARY_MAX) {
                            _ if summary.is_empty() => title.to_string(),
                            None => format!("{title}\n{summary}"),
                            Some((cut, _)) => format!("{title}\n{}…", &summary[..cut]),
                        };
                        notice_as(sink, text, false);
                    }
                    "failed" => {
                        let error = update["error"].as_str().unwrap_or_default().trim();
                        let text = match error.is_empty() {
                            true => tr("压缩对话失败").to_string(),
                            false => fr_core::tf!("压缩对话失败：{err}", err = error),
                        };
                        notice_as(sink, text, true);
                    }
                    _ => {}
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
        let choices = permission_choices(&params["options"]);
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
                custom: false,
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
        let (kind, pending) = match elicitation_ask(request.clone(), params) {
            Ok(ask) => ask,
            Err(error) => {
                let mut reply = json!({ "jsonrpc": "2.0", "id": request });
                if let (Some(reply), Some(error)) = (reply.as_object_mut(), error.as_object()) {
                    reply.extend(error.clone());
                }
                return vec![reply];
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

    /// `elicitation/complete`：链接那一步程序那边已经做完了。卡片还没点的收起来、替人回「完成」。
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

    /// `session/prompt` 回了：这一轮完了。返回要回给程序的：还等着回答的请求（程序没等就把这一轮
    /// 结束了）回「取消」，不让它的请求一直悬着。
    fn on_prompt_done(
        &mut self,
        sink: &Sink,
        result: &Value,
        error: Option<(String, Fail)>,
    ) -> Vec<Value> {
        self.close_text(sink);
        let failed = |text: String, fail: Fail| {
            let id = sink.local_id();
            let mut item = sink.new_item(id, ItemStatus::Failed, Body::failure(text, fail));
            item.end = Some(item.at);
            sink.item(item);
            TurnEnd::Failed
        };
        let end = match (error, result["stopReason"].as_str(), self.interrupted) {
            (Some((text, fail)), ..) => failed(text, fail),
            (None, Some("cancelled"), _) | (None, _, true) => TurnEnd::Stopped,
            // 拒绝回答：写原因（原来只标失败）
            (None, Some("refusal"), _) => failed("refusal".to_string(), Fail::Refused),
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
        let mut replies = Vec::new();
        for (id, ask) in self.asks.drain() {
            sink.answered(&id);
            replies
                .push(json!({ "jsonrpc": "2.0", "id": ask.request(), "result": ask.cancelled() }));
        }
        self.calls.clear();
        self.running = false;
        self.interrupted = false;
        sink.end_turn(end);
        replies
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
