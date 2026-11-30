//! Claude Code 的对话视图（协议 20 起，设计见 `docs/design/chat-view/`）：kuaid 读 Claude Code 交互界面
//! 自己写在主机上的会话记录（`~/.claude/projects/<目录>/<会话号>.jsonl`），精简成 [`ChatEntry`] 推给
//! 客户端；客户端画成对话，输入照旧送进终端。Kuai 不驱动 Claude Code（不用 `claude -p`），只读它的
//! 文件、往它的交互界面里打字。
//!
//! 记录的格式是 Claude Code 自己的，没有文档，随版本会变（2.1.332 实测，见 `product-facts.md`）。只认
//! 用得上的几类：用户消息、回复的文字和工具调用、工具结果、一轮的用时、斜杠命令和它的输出、几种提示；
//! 别的跳过，认不出的字段不算错。
//!
//! - 一行一条，同一条回复的思考、文字、每次工具调用各占一行。每行有 `uuid` 和上一行的 `parentUuid`：
//!   回退、改写过的消息在记录里另起一支。跳过的行（附件、元数据）也在这条链上，[`Reader`] 记着它们，
//!   发出去的条目的 `parent` 指到最近一个也发了的祖先；客户端从最后一条顺着往回走，只画这一支。
//! - 长的东西截断（文件内容、命令输出），图片不发内容，换成 [`ChatImage`]，客户端要看时用
//!   `chat_image` 按位置取（[`image_at`]）。

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// 字符串最长发这么多字节（工具的参数、结果里的）
const STRING_MAX: usize = 16 * 1024;
/// 回复的文字、用户消息、工具结果的文字最长发这么多字节
const TEXT_MAX: usize = 64 * 1024;
/// 数组最多发这么多项，多的换成一个 `{"…": 剩下几项}`
const ARRAY_MAX: usize = 200;
/// 往里最多看这么多层
const DEPTH_MAX: usize = 8;
/// 工具结果里不发的字段：改文件前的整份内容、读图时的 base64（图在消息内容里另有一份）
const HEAVY: [&str; 2] = ["originalFile", "base64"];

/// `chat_watch` 推来的一块。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatPush {
    /// 从这一块起是另一个会话（第一次、`/clear`、`/resume`、Claude Code 退出或者换了一个）：客户端
    /// 丢掉已有的，从这一块重新来。`session` 为空是终端里现在没有在跑的 Claude Code
    #[serde(default, skip_serializing_if = "is_false")]
    pub reset: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<ChatSession>,
    /// Claude Code 登记的状态：`idle`（空闲）、`busy`（干活）、`waiting`（等人确认）；变了才带
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// 新读到的条目，按记录里的先后
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<ChatEntry>,
    /// 已有的记录读完了：之前收到的是打开时就有的，之后的是新写的
    #[serde(default, skip_serializing_if = "is_false")]
    pub loaded: bool,
}

/// 终端里在跑的 Claude Code 的会话。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatSession {
    /// 会话号（记录的文件名）
    pub id: String,
    /// Claude Code 的进程号
    pub pid: u32,
    #[serde(default)]
    pub cwd: String,
    /// Claude Code 的版本
    #[serde(default)]
    pub version: String,
    /// 会话记录找到了：新会话第一条消息发出去以前还没有
    #[serde(default)]
    pub found: bool,
}

/// 记录里的一条（精简过的）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatEntry {
    /// 记录里的 `uuid`；不在消息链上的（[`ChatBody::Mode`]）是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub uuid: String,
    /// 最近一个也发了的祖先（见 [`Reader`]）；第一条是空的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// 记录里的时间（ISO 8601，原样）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub at: String,
    #[serde(flatten)]
    pub body: ChatBody,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatBody {
    /// 用户发的消息（不含工具结果、元数据）
    User {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<ChatImage>,
    },
    /// 回复里的一段文字（Markdown）
    Text {
        text: String,
        /// 哪个模型写的
        #[serde(default, skip_serializing_if = "String::is_empty")]
        model: String,
    },
    /// 一次工具调用。结果是后面 `id` 一样的 [`ChatBody::Result`]
    Tool {
        id: String,
        name: String,
        /// 参数（长字符串截断过）
        #[serde(default)]
        input: Value,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        model: String,
    },
    /// 工具的结果
    Result {
        id: String,
        #[serde(default, skip_serializing_if = "is_false")]
        error: bool,
        /// 给模型看的结果文字（截断过）
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<ChatImage>,
        /// Claude Code 另记的结构化结果（`toolUseResult`，精简过）：改文件的对比、命令的输出……
        #[serde(default, skip_serializing_if = "Value::is_null")]
        detail: Value,
        /// 怎么批准的；没记的是空
        #[serde(default, skip_serializing_if = "Option::is_none")]
        decision: Option<Decision>,
    },
    /// 一轮结束，用了多久
    Turn { ms: u64 },
    /// 斜杠命令（`/clear`），或者 `!` 开头直接运行的命令（`name` 是 `!`）
    Command {
        name: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        args: String,
    },
    /// 斜杠命令、`!` 命令的输出
    Output { text: String },
    /// 提示：`interrupt`（用户打断了）、`compact`（压缩了对话，`text` 是摘要）、`recap`（闲久了写的
    /// 回顾）、`task`（后台任务的通知）、`error`、`info`
    Note {
        tag: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
    },
    /// 权限模式变了（`default`、`acceptEdits`、`plan`、`auto`、`bypassPermissions`……）
    Mode { mode: String },
    /// 更新的 kuaid 发来的、这个客户端还不认得的
    #[serde(other)]
    Unknown,
}

/// 工具调用是怎么批准的（记录里的 `permissionDecision`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    /// `accept`、`reject`
    pub decision: String,
    /// `config`（按设置、模式自动）、`user_temporary`（这次允许）、`user_permanent`（不再询问）、`hook`……
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// `mode`、`classifier`、`rule`……
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// `once`、`session`……
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub scope: String,
}

impl Decision {
    pub fn rejected(&self) -> bool {
        self.decision == "reject"
    }
}

/// 记录里的一张图：内容不发，客户端要看时按 `at`、`index` 取（`chat_image`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatImage {
    /// `image/png` 这类
    #[serde(default)]
    pub media: String,
    /// 图在记录里哪一行：那一行从第几个字节开始
    pub at: u64,
    /// 那一行里的第几张（从 0 起，按出现的先后，见 [`image_at`]）
    pub index: u32,
    /// 解开以后大约多大（字节）
    #[serde(default)]
    pub size: u64,
}

/// `chat_image` 的结果（字节跟在后面）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChatImageReply {
    pub media: String,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// 每行先只读这几样，看是哪一类：附件、请求的原文这类行很大（几十上百 KB），不整行解析。
#[derive(Deserialize)]
struct Head {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    uuid: Option<String>,
    #[serde(rename = "parentUuid", default)]
    parent: Option<String>,
    #[serde(rename = "logicalParentUuid", default)]
    logical_parent: Option<String>,
    #[serde(rename = "isSidechain", default)]
    sidechain: bool,
}

/// 一行读成什么。
#[derive(Debug, PartialEq)]
enum Parsed {
    Entries(Vec<ChatEntry>),
    /// 不发，但在消息链上：记下它的上一条
    Skip {
        uuid: String,
        parent: Option<String>,
    },
    /// 不在消息链上的元数据、读不了的行
    Nothing,
}

/// 一行记录读成哪几条（`at` 是这一行从第几个字节开始，图的位置用它）。
fn parse_line(line: &str, at: u64) -> Parsed {
    let Ok(head) = serde_json::from_str::<Head>(line) else {
        return Parsed::Nothing;
    };
    let uuid = head.uuid.unwrap_or_default();
    // 压缩对话后的第一条 `parentUuid` 是空的，`logicalParentUuid` 接着压缩前的
    let parent = head.parent.or(head.logical_parent);
    let skip = |uuid: String, parent: Option<String>| match uuid.is_empty() {
        true => Parsed::Nothing,
        false => Parsed::Skip { uuid, parent },
    };
    // 子任务（Task、Agent 工具）自己的对话
    if head.sidechain {
        return skip(uuid, parent);
    }
    let wanted = matches!(
        head.kind.as_str(),
        "user" | "assistant" | "system" | "permission-mode"
    );
    if !wanted {
        return skip(uuid, parent);
    }
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return skip(uuid, parent);
    };
    let bodies = match head.kind.as_str() {
        "user" => user_bodies(&value, at),
        "assistant" => assistant_bodies(&value),
        "system" => system_bodies(&value),
        _ => match value["permissionMode"].as_str() {
            Some(mode) => vec![ChatBody::Mode {
                mode: mode.to_string(),
            }],
            None => Vec::new(),
        },
    };
    if bodies.is_empty() {
        return skip(uuid, parent);
    }
    let time = value["timestamp"].as_str().unwrap_or_default().to_string();
    Parsed::Entries(chain(uuid, parent, time, bodies))
}

/// 一行拆成几条时串起来：最后一条用这一行的 uuid（后面的行接在它后面），前面的加 `#序号`。
fn chain(
    uuid: String,
    parent: Option<String>,
    at: String,
    bodies: Vec<ChatBody>,
) -> Vec<ChatEntry> {
    let last = bodies.len() - 1;
    let mut parent = parent;
    let mut entries = Vec::with_capacity(bodies.len());
    for (index, body) in bodies.into_iter().enumerate() {
        let id = match (uuid.is_empty(), index == last) {
            (true, _) => String::new(),
            (false, true) => uuid.clone(),
            (false, false) => format!("{uuid}#{index}"),
        };
        let entry = ChatEntry {
            uuid: id.clone(),
            parent: match id.is_empty() {
                true => None,
                false => parent.clone(),
            },
            at: at.clone(),
            body,
        };
        if !id.is_empty() {
            parent = Some(id);
        }
        entries.push(entry);
    }
    entries
}

/// 从头读一份记录：记着跳过的行在消息链上的位置，发出去的条目的 `parent` 指到最近一个发了的祖先。
#[derive(Default)]
pub struct Reader {
    /// 跳过的行：uuid → 它最近一个发了的祖先
    skipped: HashMap<String, Option<String>>,
}

impl Reader {
    /// 读一行（不带换行），`at` 是它从第几个字节开始。
    pub fn line(&mut self, line: &str, at: u64) -> Vec<ChatEntry> {
        match parse_line(line, at) {
            Parsed::Entries(mut entries) => {
                // 一行拆成几条时只有第一条的 parent 是记录里的
                if let Some(first) = entries.first_mut() {
                    first.parent = self.resolve(first.parent.take());
                }
                entries
            }
            Parsed::Skip { uuid, parent } => {
                let parent = self.resolve(parent);
                self.skipped.insert(uuid, parent);
                Vec::new()
            }
            Parsed::Nothing => Vec::new(),
        }
    }

    /// 跳过的行换成它最近一个发了的祖先（记下时已经换好了，查一次就够）。
    fn resolve(&self, parent: Option<String>) -> Option<String> {
        match parent {
            Some(uuid) => match self.skipped.get(&uuid) {
                Some(up) => up.clone(),
                None => Some(uuid),
            },
            None => None,
        }
    }
}

fn user_bodies(value: &Value, at: u64) -> Vec<ChatBody> {
    // 元数据：图片原来的路径、提醒、命令的说明……；只在记录模式里显示的也不要
    if value["isMeta"] == Value::Bool(true)
        || value["isVisibleInTranscriptOnly"] == Value::Bool(true)
    {
        return Vec::new();
    }
    let content = &value["message"]["content"];
    if value["isCompactSummary"] == Value::Bool(true) {
        return vec![ChatBody::Note {
            tag: "compact".into(),
            text: clip(&plain_text(content), TEXT_MAX),
        }];
    }
    let mut bodies = Vec::new();
    let mut texts = Vec::new();
    let mut images = Vec::new();
    let mut counter = 0;
    match content {
        Value::String(text) => texts.push(text.clone()),
        Value::Array(blocks) => {
            for block in blocks {
                match block["type"].as_str() {
                    Some("text") => texts.push(block["text"].as_str().unwrap_or_default().into()),
                    Some("image") => {
                        if let Some(image) = image_ref(block, at, &mut counter) {
                            images.push(image);
                        }
                    }
                    Some("tool_result") => bodies.push(result_body(value, block, at, &mut counter)),
                    _ => {}
                }
            }
        }
        _ => {}
    }
    let text = texts.join("\n");
    if !text.trim().is_empty() || !images.is_empty() {
        bodies.extend(said(&text, images));
    }
    bodies
}

/// 用户这一侧的一段字是什么：Claude Code 把斜杠命令、命令的输出、打断、后台任务的通知也记成用户消息，
/// 用标签包着。
fn said(text: &str, images: Vec<ChatImage>) -> Vec<ChatBody> {
    let trimmed = text.trim_start();
    if trimmed.starts_with("<command-name>") || trimmed.starts_with("<command-message>") {
        let name = between(trimmed, "<command-name>", "</command-name>")
            .or_else(|| between(trimmed, "<command-message>", "</command-message>"))
            .unwrap_or_default();
        let args = between(trimmed, "<command-args>", "</command-args>").unwrap_or_default();
        return vec![ChatBody::Command {
            name: name.trim().to_string(),
            args: clip(args.trim(), STRING_MAX),
        }];
    }
    if trimmed.starts_with("<bash-input>") {
        let args = between(trimmed, "<bash-input>", "</bash-input>").unwrap_or_default();
        return vec![ChatBody::Command {
            name: "!".into(),
            args: clip(args.trim(), STRING_MAX),
        }];
    }
    let outputs: Vec<&str> = [
        ("<local-command-stdout>", "</local-command-stdout>"),
        ("<local-command-stderr>", "</local-command-stderr>"),
        ("<bash-stdout>", "</bash-stdout>"),
        ("<bash-stderr>", "</bash-stderr>"),
    ]
    .iter()
    .filter_map(|(open, close)| between(trimmed, open, close))
    .filter(|part| !part.trim().is_empty())
    .collect();
    let tagged_output = ["<local-command-", "<bash-stdout>", "<bash-stderr>"]
        .iter()
        .any(|tag| trimmed.starts_with(tag));
    if tagged_output {
        if outputs.is_empty() {
            return Vec::new();
        }
        return vec![ChatBody::Output {
            text: clip(&strip_ansi(&outputs.join("\n")), TEXT_MAX),
        }];
    }
    if trimmed.starts_with("<task-notification>") {
        let summary = between(trimmed, "<summary>", "</summary>").unwrap_or_default();
        return vec![ChatBody::Note {
            tag: "task".into(),
            text: clip(summary.trim(), STRING_MAX),
        }];
    }
    // Claude Code 自己加的提醒、说明
    let quiet = [
        "<system-reminder>",
        "<local-command-caveat>",
        "<fork-boilerplate>",
    ];
    if quiet.iter().any(|tag| trimmed.starts_with(tag)) {
        return Vec::new();
    }
    if trimmed.starts_with("[Request interrupted by user") {
        return vec![ChatBody::Note {
            tag: "interrupt".into(),
            text: String::new(),
        }];
    }
    vec![ChatBody::User {
        text: clip(text, TEXT_MAX),
        images,
    }]
}

fn result_body(line: &Value, block: &Value, at: u64, counter: &mut u32) -> ChatBody {
    let id = block["tool_use_id"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let mut texts = Vec::new();
    let mut images = Vec::new();
    match &block["content"] {
        Value::String(text) => texts.push(text.as_str()),
        Value::Array(parts) => {
            for part in parts {
                match part["type"].as_str() {
                    Some("text") => texts.push(part["text"].as_str().unwrap_or_default()),
                    Some("image") => {
                        if let Some(image) = image_ref(part, at, counter) {
                            images.push(image);
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    let decision = line.get("permissionDecision").and_then(|d| {
        Some(Decision {
            decision: d["decision"].as_str()?.to_string(),
            source: d["source"].as_str().unwrap_or_default().to_string(),
            reason: d["reasonType"].as_str().unwrap_or_default().to_string(),
            scope: d["grantScope"].as_str().unwrap_or_default().to_string(),
        })
    });
    let detail = match line.get("toolUseResult") {
        Some(Value::String(text)) => Value::String(clip(text, STRING_MAX)),
        Some(other) => slim(other, 0),
        None => Value::Null,
    };
    ChatBody::Result {
        id,
        error: block["is_error"] == Value::Bool(true),
        text: clip(&texts.join("\n"), TEXT_MAX),
        images,
        detail,
        decision,
    }
}

fn assistant_bodies(value: &Value) -> Vec<ChatBody> {
    let message = &value["message"];
    let model = match message["model"].as_str() {
        Some(model) if model != "<synthetic>" => model.to_string(),
        _ => String::new(),
    };
    match &message["content"] {
        Value::String(text) if !text.trim().is_empty() => vec![ChatBody::Text {
            text: clip(text, TEXT_MAX),
            model,
        }],
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| match block["type"].as_str()? {
                "text" => {
                    let text = block["text"].as_str()?;
                    (!text.trim().is_empty()).then(|| ChatBody::Text {
                        text: clip(text, TEXT_MAX),
                        model: model.clone(),
                    })
                }
                "tool_use" | "server_tool_use" => Some(ChatBody::Tool {
                    id: block["id"].as_str().unwrap_or_default().to_string(),
                    name: block["name"].as_str().unwrap_or_default().to_string(),
                    input: slim(&block["input"], 0),
                    model: model.clone(),
                }),
                // 思考的正文是空的（只记了有过思考）
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn system_bodies(value: &Value) -> Vec<ChatBody> {
    let content = value["content"].as_str().unwrap_or_default();
    let note = |tag: &str, text: &str| {
        vec![ChatBody::Note {
            tag: tag.to_string(),
            text: clip(text.trim(), TEXT_MAX),
        }]
    };
    match value["subtype"].as_str().unwrap_or_default() {
        "turn_duration" => vec![ChatBody::Turn {
            ms: value["durationMs"].as_u64().unwrap_or_default(),
        }],
        // 斜杠命令和它的输出（新一点的版本记在这里）
        "local_command" => said(content, Vec::new()),
        "compact_boundary" => note("compact", ""),
        "away_summary" => note("recap", content),
        "informational" => note("info", content),
        "api_error" => {
            let error = &value["error"];
            let text = error["message"]
                .as_str()
                .or_else(|| error["error"]["message"].as_str())
                .or_else(|| error["error"]["error"]["message"].as_str())
                .unwrap_or(content);
            note("error", text)
        }
        _ => Vec::new(),
    }
}

/// 一张 base64 的图：记下位置，计数加一。不是 base64 的（网址）不算。
fn image_ref(block: &Value, at: u64, counter: &mut u32) -> Option<ChatImage> {
    let source = &block["source"];
    if source["type"].as_str() != Some("base64") {
        return None;
    }
    let data = source["data"].as_str().unwrap_or_default();
    let image = ChatImage {
        media: source["media_type"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        at,
        index: *counter,
        size: data.len() as u64 / 4 * 3,
    };
    *counter += 1;
    Some(image)
}

/// 一行记录里的第 `index` 张图（顺序同 [`image_ref`]：消息内容里的图，和工具结果里的图，按出现的
/// 先后）：类型和解开的内容。
pub fn image_at(line: &str, index: u32) -> Option<(String, Vec<u8>)> {
    let value: Value = serde_json::from_str(line).ok()?;
    let mut found = Vec::new();
    if let Value::Array(blocks) = &value["message"]["content"] {
        for block in blocks {
            match block["type"].as_str() {
                Some("image") => found.push(&block["source"]),
                Some("tool_result") => {
                    if let Value::Array(parts) = &block["content"] {
                        found.extend(
                            parts
                                .iter()
                                .filter(|part| part["type"].as_str() == Some("image"))
                                .map(|part| &part["source"]),
                        );
                    }
                }
                _ => {}
            }
        }
    }
    let source = found
        .into_iter()
        .filter(|source| source["type"].as_str() == Some("base64"))
        .nth(index as usize)?;
    let media = source["media_type"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let bytes = decode_base64(source["data"].as_str()?)?;
    Some((media, bytes))
}

/// 精简 JSON：长字符串截断，数组只留前 [`ARRAY_MAX`] 项（剩下的换成 `{"…": 几项}`），太深的不要，
/// [`HEAVY`] 里的字段不要。
fn slim(value: &Value, depth: usize) -> Value {
    if depth > DEPTH_MAX {
        return Value::Null;
    }
    match value {
        Value::String(text) => Value::String(clip(text, STRING_MAX)),
        Value::Array(items) => {
            let mut out: Vec<Value> = items
                .iter()
                .take(ARRAY_MAX)
                .map(|item| slim(item, depth + 1))
                .collect();
            if items.len() > ARRAY_MAX {
                let mut more = Map::new();
                more.insert("…".into(), Value::from(items.len() - ARRAY_MAX));
                out.push(Value::Object(more));
            }
            Value::Array(out)
        }
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .filter(|(key, _)| !HEAVY.contains(&key.as_str()))
                // 读文件的结果：内容不发（给模型的那份在结果文字里）
                .filter(|(key, _)| {
                    !(depth > 0 && key.as_str() == "content" && fields.contains_key("numLines"))
                })
                .map(|(key, item)| (key.clone(), slim(item, depth + 1)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// 消息内容里的字（字符串，或者几块里的文字块连起来）。
fn plain_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// `text` 里 `open` 和 `close` 之间的字（找不到 `close` 时到末尾）。
fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = text.find(open)? + open.len();
    let rest = &text[start..];
    Some(match rest.find(close) {
        Some(end) => &rest[..end],
        None => rest,
    })
}

/// 最长 `max` 字节，截在字的边界上，截了的在末尾加「…」。
pub fn clip(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// 去掉终端的颜色序列（斜杠命令的输出里带着）。
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            // CSI：到第一个 @～~ 为止
            Some('[') => {
                chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            // OSC：到 BEL 或 ESC \ 为止
            Some(']') => {
                chars.next();
                while let Some(c) = chars.next() {
                    if c == '\u{7}' {
                        break;
                    }
                    if c == '\u{1b}' {
                        chars.next_if_eq(&'\\');
                        break;
                    }
                }
            }
            _ => {
                chars.next();
            }
        }
    }
    out
}

/// Base64（标准的和网址用的两种字母表都认；空白跳过，结尾的 `=` 可有可无）。
pub fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let value = |byte: u8| match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    };
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut count) = (0u32, 0u32);
    for byte in text.bytes() {
        if byte.is_ascii_whitespace() || byte == b'=' {
            continue;
        }
        bits = (bits << 6) | u32::from(value(byte)?);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    Some(out)
}

/// Claude Code 登记的一个运行中的会话（`~/.claude/sessions/<进程号>.json`）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Registered {
    #[serde(default)]
    pub pid: u32,
    #[serde(rename = "sessionId", default)]
    pub session: String,
    #[serde(default)]
    pub cwd: String,
    /// `idle`、`busy`、`waiting`
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub version: String,
}

impl Registered {
    pub fn parse(text: &str) -> Option<Registered> {
        let registered: Registered = serde_json::from_str(text).ok()?;
        (!registered.session.is_empty()).then_some(registered)
    }
}

/// Claude Code 把工作目录写成 `~/.claude/projects/` 下面的目录名：字母、数字以外的都换成 `-`
/// （`C:\a\b` 是 `C--a-b`）。很长的路径另有规则（截断加哈希），找不到时到各个目录下找会话号。
pub fn project_dir(cwd: &str) -> String {
    cwd.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// 会话号只能是这些字符（拿它拼路径，不能带 `..`、分隔符）。
pub fn valid_session(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(lines: &[Value]) -> Vec<ChatEntry> {
        let mut reader = Reader::default();
        let mut at = 0;
        let mut out = Vec::new();
        for line in lines {
            let text = line.to_string();
            out.extend(reader.line(&text, at));
            at += text.len() as u64 + 1;
        }
        out
    }

    fn user(uuid: &str, parent: Option<&str>, content: Value) -> Value {
        json!({"type": "user", "uuid": uuid, "parentUuid": parent, "timestamp": "2026-11-29T13:47:00.000Z",
               "isSidechain": false, "message": {"role": "user", "content": content}})
    }

    fn assistant(uuid: &str, parent: &str, content: Value) -> Value {
        json!({"type": "assistant", "uuid": uuid, "parentUuid": parent, "isSidechain": false,
               "message": {"id": "msg_1", "model": "claude-haiku-5-5", "role": "assistant", "content": content}})
    }

    #[test]
    fn 一轮对话_跳过的行不断链() {
        let lines = [
            json!({"type": "permission-mode", "permissionMode": "default", "sessionId": "s"}),
            user("u1", None, json!("读一下 shot.png")),
            json!({"type": "attachment", "uuid": "a1", "parentUuid": "u1", "attachment": {"big": "x"}}),
            assistant(
                "t1",
                "a1",
                json!([{"type": "thinking", "thinking": "", "signature": "x"}]),
            ),
            assistant(
                "c1",
                "t1",
                json!([{"type": "tool_use", "id": "toolu_1", "name": "Glob", "input": {"pattern": "**/shot.png"}}]),
            ),
            json!({"type": "user", "uuid": "r1", "parentUuid": "c1", "isSidechain": false,
                   "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "toolu_1", "content": "shot.png"}]},
                   "toolUseResult": {"filenames": ["shot.png"], "numFiles": 1, "durationMs": 104},
                   "permissionDecision": {"decision": "accept", "source": "config", "reasonType": "mode"}}),
            assistant("x1", "r1", json!([{"type": "text", "text": "找到了。"}])),
            json!({"type": "system", "subtype": "turn_duration", "uuid": "d1", "parentUuid": "x1", "durationMs": 8009}),
            json!({"type": "last-prompt", "lastPrompt": "x", "leafUuid": "d1"}),
        ];
        let entries = read(&lines);
        let kinds: Vec<&str> = entries
            .iter()
            .map(|e| match &e.body {
                ChatBody::Mode { .. } => "mode",
                ChatBody::User { .. } => "user",
                ChatBody::Tool { .. } => "tool",
                ChatBody::Result { .. } => "result",
                ChatBody::Text { .. } => "text",
                ChatBody::Turn { .. } => "turn",
                _ => "?",
            })
            .collect();
        assert_eq!(kinds, ["mode", "user", "tool", "result", "text", "turn"]);
        // 工具调用跳过了附件和思考，接在用户消息后面
        assert_eq!(entries[2].parent.as_deref(), Some("u1"));
        assert_eq!(entries[3].parent.as_deref(), Some("c1"));
        assert_eq!(entries[1].at, "2026-11-29T13:47:00.000Z");
        let ChatBody::Result {
            decision,
            detail,
            text,
            ..
        } = &entries[3].body
        else {
            panic!()
        };
        assert_eq!(text, "shot.png");
        assert_eq!(detail["numFiles"], 1);
        assert_eq!(decision.as_ref().unwrap().reason, "mode");
        assert!(matches!(entries[5].body, ChatBody::Turn { ms: 8009 }));
        // 模式不在链上
        assert!(entries[0].uuid.is_empty() && entries[0].parent.is_none());
    }

    #[test]
    fn 图片_记位置_按位置取得回来() {
        // 1×1 的 PNG 开头几个字节
        let png = "iVBORw0KGgo=";
        let pasted = user(
            "u1",
            None,
            json!([{"type": "text", "text": "看这张 [Image #1]"},
                   {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": png}}]),
        );
        let read_image = json!({"type": "user", "uuid": "r1", "parentUuid": "u1",
            "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t",
                "content": [{"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": png}}]}]},
            "toolUseResult": {"type": "image", "file": {"base64": png, "type": "image/png", "originalSize": 8,
                "dimensions": {"originalWidth": 1}}}});
        let first = pasted.to_string();
        let entries = read(&[pasted, read_image.clone()]);
        let ChatBody::User { images, text } = &entries[0].body else {
            panic!()
        };
        assert_eq!(text, "看这张 [Image #1]");
        assert_eq!(images[0].at, 0);
        assert_eq!(images[0].index, 0);
        assert_eq!(images[0].media, "image/png");
        let ChatBody::Result { images, detail, .. } = &entries[1].body else {
            panic!()
        };
        assert_eq!(images[0].at, first.len() as u64 + 1);
        assert_eq!(images[0].media, "image/jpeg");
        // 结果里重复的那份 base64 不发
        assert!(detail["file"].get("base64").is_none());
        assert_eq!(detail["file"]["originalSize"], 8);
        let (media, bytes) = image_at(&read_image.to_string(), 0).unwrap();
        assert_eq!(media, "image/jpeg");
        assert_eq!(&bytes[..4], b"\x89PNG");
        assert!(image_at(&read_image.to_string(), 1).is_none());
    }

    #[test]
    fn 斜杠命令_命令输出_打断_通知_提醒() {
        let said_one = |text: &str| said(text, Vec::new());
        assert_eq!(
            said_one(
                "<command-name>/model</command-name>\n<command-message>model</command-message>\n<command-args>haiku</command-args>"
            ),
            [ChatBody::Command {
                name: "/model".into(),
                args: "haiku".into()
            }]
        );
        assert_eq!(
            said_one(
                "<local-command-stdout>Set model to \u{1b}[1mHaiku\u{1b}[22m</local-command-stdout>"
            ),
            [ChatBody::Output {
                text: "Set model to Haiku".into()
            }]
        );
        assert!(said_one("<local-command-stdout></local-command-stdout>").is_empty());
        assert_eq!(
            said_one("<bash-input>git status</bash-input>"),
            [ChatBody::Command {
                name: "!".into(),
                args: "git status".into()
            }]
        );
        assert_eq!(
            said_one("[Request interrupted by user for tool use]"),
            [ChatBody::Note {
                tag: "interrupt".into(),
                text: String::new()
            }]
        );
        assert_eq!(
            said_one(
                "<task-notification>\n<task-id>b1</task-id>\n<summary>Background command \"npm test\" completed</summary>\n</task-notification>"
            ),
            [ChatBody::Note {
                tag: "task".into(),
                text: "Background command \"npm test\" completed".into()
            }]
        );
        assert!(said_one("<system-reminder>x</system-reminder>").is_empty());
        // 元数据整行不要
        let meta = json!({"type": "user", "uuid": "m", "parentUuid": "u", "isMeta": true,
            "message": {"role": "user", "content": [{"type": "text", "text": "[Image: source: C:\\a.png]"}]}});
        assert_eq!(
            parse_line(&meta.to_string(), 0),
            Parsed::Skip {
                uuid: "m".into(),
                parent: Some("u".into())
            }
        );
    }

    #[test]
    fn 系统条目_用时_压缩_出错() {
        let entries = read(&[
            json!({"type": "system", "subtype": "compact_boundary", "uuid": "b", "parentUuid": null,
                   "logicalParentUuid": "old", "content": "Conversation compacted"}),
            json!({"type": "system", "subtype": "api_error", "uuid": "e", "parentUuid": "b",
                   "error": {"error": {"error": {"message": "Overloaded"}}}}),
            json!({"type": "system", "subtype": "stop_hook_summary", "uuid": "h", "parentUuid": "e"}),
            assistant("x", "h", json!([{"type": "text", "text": "好"}])),
        ]);
        assert_eq!(entries.len(), 3);
        // 压缩以后接着压缩前的
        assert_eq!(entries[0].parent.as_deref(), Some("old"));
        assert_eq!(
            entries[1].body,
            ChatBody::Note {
                tag: "error".into(),
                text: "Overloaded".into()
            }
        );
        // 钩子的汇总跳过，回复接在出错后面
        assert_eq!(entries[2].parent.as_deref(), Some("e"));
    }

    #[test]
    fn 子任务的对话和别的元数据不发() {
        let side = json!({"type": "assistant", "uuid": "s", "parentUuid": "p", "isSidechain": true,
            "message": {"content": [{"type": "text", "text": "子任务"}]}});
        assert!(matches!(
            parse_line(&side.to_string(), 0),
            Parsed::Skip { .. }
        ));
        let blob = json!({"type": "api-request-blob", "message": {"role": "user", "content": "x"}});
        assert_eq!(parse_line(&blob.to_string(), 0), Parsed::Nothing);
        assert_eq!(parse_line("{不是 JSON", 0), Parsed::Nothing);
    }

    #[test]
    fn 一行里几块_串成一条链() {
        let entries = read(&[
            user("u", None, json!("hi")),
            assistant(
                "a",
                "u",
                json!([
                    {"type": "text", "text": "先看看"},
                    {"type": "tool_use", "id": "t1", "name": "Read", "input": {"file_path": "a.rs"}}
                ]),
            ),
            user(
                "r",
                Some("a"),
                json!([{"type": "tool_result", "tool_use_id": "t1", "content": "1\tfn main"}]),
            ),
        ]);
        assert_eq!(entries[1].uuid, "a#0");
        assert_eq!(entries[1].parent.as_deref(), Some("u"));
        assert_eq!(entries[2].uuid, "a");
        assert_eq!(entries[2].parent.as_deref(), Some("a#0"));
        assert_eq!(entries[3].parent.as_deref(), Some("a"));
    }

    #[test]
    fn 精简_截断长字符串_数组_不发整份文件() {
        let long = "x".repeat(STRING_MAX + 10);
        let items: Vec<Value> = (0..ARRAY_MAX + 5).map(Value::from).collect();
        let slimmed = slim(
            &json!({"stdout": long, "lines": items, "originalFile": "整份", "file": {"content": "内容", "numLines": 3}}),
            0,
        );
        assert_eq!(
            slimmed["stdout"].as_str().unwrap().len(),
            STRING_MAX + "…".len()
        );
        assert_eq!(slimmed["lines"].as_array().unwrap().len(), ARRAY_MAX + 1);
        assert_eq!(slimmed["lines"][ARRAY_MAX]["…"], 5);
        assert!(slimmed.get("originalFile").is_none());
        assert!(slimmed["file"].get("content").is_none());
        assert_eq!(slimmed["file"]["numLines"], 3);
        assert_eq!(clip("中文字", 4), "中…");
    }

    #[test]
    fn 新的种类_旧客户端认不得也不出错() {
        let entry: ChatEntry =
            serde_json::from_value(json!({"uuid": "u", "kind": "future_kind", "x": 1})).unwrap();
        assert_eq!(entry.body, ChatBody::Unknown);
        let push = ChatPush {
            reset: true,
            entries: vec![ChatEntry {
                uuid: "u".into(),
                parent: None,
                at: String::new(),
                body: ChatBody::Turn { ms: 5 },
            }],
            ..Default::default()
        };
        let back: ChatPush = serde_json::from_str(&serde_json::to_string(&push).unwrap()).unwrap();
        assert_eq!(back, push);
    }

    #[test]
    fn 登记文件和目录名() {
        let text = r#"{"pid":1234,"sessionId":"c323b398-7bc2","cwd":"C:\\x","status":"waiting","version":"2.1.332","kind":"interactive"}"#;
        let registered = Registered::parse(text).unwrap();
        assert_eq!(registered.pid, 1234);
        assert_eq!(registered.status, "waiting");
        assert!(Registered::parse(r#"{"pid":1}"#).is_none());
        assert_eq!(
            project_dir("C:\\Users\\dev\\src\\mochi-api\\.worktrees\\fix"),
            "C--Users-dev-src-mochi-api--worktrees-fix"
        );
        assert_eq!(project_dir("/root/mochi_web"), "-root-mochi-web");
        assert!(valid_session("c323b398-7bc2-40fc-9210-a4de57fa9f5e"));
        assert!(!valid_session("../x") && !valid_session(""));
    }
}
