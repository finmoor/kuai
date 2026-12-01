//! 对话视图的数据：收 kuaid 推来的条目（[`fr_core::chat`]），排成要画的一行行（[`Item`]）。不碰界面，
//! 单独测。
//!
//! - 条目按记录里的先后收着。要画的是当前这一支：从最后一条不是工具结果的顺着 `parent` 往回走（回退、
//!   改写过的旧分支不画）。一条回复里并行的几次工具调用串成一串，结果却各自接在自己那次调用后面：
//!   最后一条是结果时它多半在旁支上，所以不从它起。
//! - 工具调用和它的结果合成一行（按工具调用的 `id` 在收到的全部条目里找，结果不一定在这一支上）；
//!   连着的几次读取、搜索合成一行；压缩的边界和摘要合成一行。
//! - 每一行有个 `key`（组成它的第一条的 uuid）和 `sig`（组成它的所有条目的 uuid 算出来的数）：记录里
//!   的条目写下就不变，组成一样内容就一样。界面按它们只换变了的那几行（`ListState::splice`）。

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use fr_core::chat::{ChatBody, ChatEntry, ChatImage, ChatPush, ChatSession, Decision};
use serde_json::Value;

/// 只读不改的工具：连着的几次合成一行（读到的图照样显示）
const READS: [&str; 8] = [
    "Read",
    "Glob",
    "Grep",
    "LS",
    "WebSearch",
    "WebFetch",
    "ToolSearch",
    "NotebookRead",
];

/// 拒绝以后工具结果里写的话（按 Esc 拒绝时记录里没有 `permissionDecision`，只有这句）
const REJECTED: &str = "The user doesn't want to proceed";

/// 一个会话收到的全部条目，和排好的一行行。
#[derive(Default)]
pub struct Chat {
    /// 终端里现在在跑的 Claude Code 的会话；`None` 是还没认出来（没起、停在信任目录的询问上）
    pub session: Option<ChatSession>,
    /// `idle`、`busy`、`waiting`；还不知道是空的
    pub status: String,
    /// 打开时已有的记录读完了
    pub loaded: bool,
    /// 权限模式（`default`、`acceptEdits`、`plan`、`auto`……），最新的一次
    pub mode: String,
    /// 最近一段回复是哪个模型写的
    pub model: String,
    entries: Vec<ChatEntry>,
    /// uuid → 在 `entries` 里第几条
    index: HashMap<String, usize>,
    /// 工具调用的 `id` → 它的结果在 `entries` 里第几条（全部条目里的，见模块说明）
    results: HashMap<String, usize>,
    /// 最后收到的、在消息链上的一条
    last: Option<usize>,
    /// 最后收到的、在消息链上、不是工具结果的一条：当前这一支从它往回走
    tip: Option<usize>,
    layout: Layout,
}

/// 排好的一行行，和排的时候记下的：再来新条目时只从变了的那一行往后重排（[`Chat::relayout`]）。
/// 很长的会话有几千行，每来一条都从头排要几十上百毫秒。
#[derive(Default)]
struct Layout {
    items: Vec<Item>,
    /// 排的时候的这一支（`entries` 里第几条）
    branch: Vec<usize>,
    /// 每一行从这一支的第几条起
    starts: Vec<usize>,
    /// 工具调用的 `id` → 画在第几行
    tools: HashMap<String, usize>,
    /// `entries` 里前这么多条排的时候已经有了（后来的结果要重画它的调用那一行）
    seen: usize,
}

/// 收一块以后变了什么。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Applied {
    /// 换了会话（或者终端里的 Claude Code 退出了）：从头排
    pub reset: bool,
    /// 有新条目
    pub entries: bool,
    /// 打开时已有的记录这一块读完了
    pub loaded: bool,
    /// 用户发了新消息、斜杠命令（刚发出去、还没出现在记录里的那条可以不显示了）
    pub user: bool,
    /// 状态、模式、会话的信息变了
    pub status: bool,
}

impl Chat {
    /// 收 kuaid 推来的一块。
    pub fn apply(&mut self, push: ChatPush) -> Applied {
        let mut applied = Applied::default();
        if push.reset {
            *self = Chat::default();
            applied.reset = true;
            applied.status = true;
        }
        if let Some(session) = push.session {
            self.session = Some(session);
            applied.status = true;
        }
        if let Some(status) = push.status
            && status != self.status
        {
            self.status = status;
            applied.status = true;
        }
        if push.loaded && !self.loaded {
            self.loaded = true;
            applied.loaded = true;
            applied.status = true;
        }
        for entry in push.entries {
            match &entry.body {
                ChatBody::Mode { mode } => {
                    if *mode != self.mode {
                        self.mode = mode.clone();
                        applied.status = true;
                    }
                    continue;
                }
                ChatBody::Text { model, .. } | ChatBody::Tool { model, .. }
                    if !model.is_empty() && *model != self.model =>
                {
                    self.model = model.clone();
                    applied.status = true;
                }
                ChatBody::User { .. } | ChatBody::Command { .. } => applied.user = true,
                _ => {}
            }
            if entry.uuid.is_empty() {
                continue;
            }
            let at = self.entries.len();
            self.index.insert(entry.uuid.clone(), at);
            match &entry.body {
                ChatBody::Result { id, .. } => {
                    if !id.is_empty() {
                        self.results.insert(id.clone(), at);
                    }
                }
                _ => self.tip = Some(at),
            }
            self.entries.push(entry);
            self.last = Some(at);
            applied.entries = true;
        }
        applied
    }

    /// 当前这一支（`entries` 里第几条），从早到晚。
    fn branch(&self) -> Vec<usize> {
        let mut out = Vec::new();
        let mut at = self.tip.or(self.last);
        while let Some(index) = at {
            out.push(index);
            // 链上有环（记录坏了）也不会一直走下去
            if out.len() > self.entries.len() {
                break;
            }
            at = self.entries[index]
                .parent
                .as_ref()
                .and_then(|parent| self.index.get(parent))
                .copied();
        }
        out.reverse();
        out
    }

    /// 这次工具调用的结果。
    fn result(&self, id: &str) -> Option<&ChatEntry> {
        self.results.get(id).map(|&at| &self.entries[at])
    }

    /// 排好的一行行（[`Chat::relayout`] 排的）。
    pub fn shown(&self) -> &[Item] {
        &self.layout.items
    }

    /// 把要画的一行行排成现在的样子：变了的那一行以前的照旧，只从它往后重排（新的几乎都加在最后；
    /// 回退了、新来的结果配上了前面的调用时从那里起）。和 [`Chat::items`] 从头排的一样。
    pub fn relayout(&mut self) {
        let branch = self.branch();
        let mut layout = std::mem::take(&mut self.layout);
        let same = layout
            .branch
            .iter()
            .zip(&branch)
            .take_while(|(old, new)| old == new)
            .count();
        // 从变了的那一条以前的最后一行起：后面的条目可能并进它（连着的读取、命令的输出、压缩的摘要）
        let mut dirty = layout
            .starts
            .partition_point(|start| *start < same)
            .saturating_sub(1);
        // 新来的结果配上了前面的调用
        for entry in &self.entries[layout.seen.min(self.entries.len())..] {
            if let ChatBody::Result { id, .. } = &entry.body
                && let Some(&row) = layout.tools.get(id)
            {
                dirty = dirty.min(row);
            }
        }
        let from = layout.starts.get(dirty).copied().unwrap_or(0);
        layout.items.truncate(dirty);
        layout.starts.truncate(dirty);
        layout.tools.retain(|_, row| *row < dirty);
        self.build(&branch, from, &mut layout);
        layout.branch = branch;
        layout.seen = self.entries.len();
        self.layout = layout;
    }

    /// 要画的一行行，从头排：[`Chat::relayout`] 排出来的得和它一样（测试，和拿真实记录对照的探针用）。
    #[allow(dead_code)]
    pub fn items(&self) -> Vec<Item> {
        let mut layout = Layout::default();
        self.build(&self.branch(), 0, &mut layout);
        layout.items
    }

    /// 从这一支的第 `from` 条起排，接在 `layout` 已有的行后面。
    fn build(&self, branch: &[usize], from: usize, layout: &mut Layout) {
        for (position, &index) in branch.iter().enumerate().skip(from) {
            let entry = &self.entries[index];
            let rows = layout.items.len();
            self.place(entry, layout);
            if layout.items.len() > rows {
                layout.starts.push(position);
            }
        }
    }

    /// 一条画成新的一行，或者并进最后一行（最多加一行）。
    fn place(&self, entry: &ChatEntry, layout: &mut Layout) {
        let items = &mut layout.items;
        match &entry.body {
            ChatBody::User { text, images } => {
                let text = strip_image_marks(text, !images.is_empty());
                if text.is_empty() && images.is_empty() {
                    return;
                }
                items.push(Item::new(
                    entry,
                    Row::User {
                        text,
                        images: images.clone(),
                    },
                ));
            }
            ChatBody::Text { text, .. } => {
                if !text.trim().is_empty() {
                    items.push(Item::new(entry, Row::Text { text: text.clone() }));
                }
            }
            ChatBody::Tool {
                id, name, input, ..
            } => {
                let result = self.result(id);
                let call = Call {
                    uuid: entry.uuid.clone(),
                    id: id.clone(),
                    name: name.clone(),
                    input: input.clone(),
                    result: result.and_then(outcome),
                };
                let parts = [Some(entry), result];
                let read = READS.contains(&name.as_str());
                if read
                    && let Some(last) = items.last_mut()
                    && let Row::Reads { calls } = &mut last.row
                {
                    calls.push(call);
                    last.mix(parts.iter().flatten().copied());
                } else {
                    let row = match read {
                        true => Row::Reads { calls: vec![call] },
                        false => Row::Tool {
                            call: Box::new(call),
                        },
                    };
                    let mut item = Item::new(entry, row);
                    item.mix(result);
                    items.push(item);
                }
                layout.tools.insert(id.clone(), items.len() - 1);
            }
            // 和它的工具调用画在一起
            ChatBody::Result { .. } => {}
            ChatBody::Turn { ms } => items.push(Item::new(entry, Row::Turn { ms: *ms })),
            ChatBody::Command { name, args } => items.push(Item::new(
                entry,
                Row::Command {
                    name: name.clone(),
                    args: args.clone(),
                    output: Vec::new(),
                },
            )),
            ChatBody::Output { text } => {
                // 接在它的命令后面
                if let Some(last) = items.last_mut()
                    && let Row::Command { output, .. } = &mut last.row
                {
                    output.push(text.clone());
                    last.mix([entry]);
                    return;
                }
                items.push(Item::new(
                    entry,
                    Row::Note {
                        tag: "output".into(),
                        text: text.clone(),
                    },
                ));
            }
            ChatBody::Note { tag, text } => {
                // 压缩的边界（没有字）和摘要连着来，合成一行
                if tag == "compact"
                    && let Some(last) = items.last_mut()
                    && let Row::Note {
                        tag: last_tag,
                        text: last_text,
                    } = &mut last.row
                    && last_tag == "compact"
                {
                    if last_text.is_empty() {
                        *last_text = text.clone();
                    }
                    last.mix([entry]);
                    return;
                }
                items.push(Item::new(
                    entry,
                    Row::Note {
                        tag: tag.clone(),
                        text: text.clone(),
                    },
                ))
            }
            ChatBody::Mode { .. } | ChatBody::Unknown => {}
        }
    }

    /// 等确认的那次工具调用（状态是 `waiting` 时才有意义）：当前这一支最后那一组调用（一条回复里
    /// 连着的几次）里第一个还没有结果的。Claude Code 按顺序一个个问，后面的还没轮到。这一组里都有
    /// 结果了，就是这一支上最后一次还没有结果的。
    pub fn waiting_call(&self) -> Option<Call> {
        let branch: Vec<&ChatEntry> = self.branch().iter().map(|&at| &self.entries[at]).collect();
        let open = |entry: &&&ChatEntry| match &entry.body {
            ChatBody::Tool { id, .. } => self.result(id).is_none(),
            _ => false,
        };
        let group = branch
            .iter()
            .rev()
            .take_while(|entry| {
                matches!(entry.body, ChatBody::Tool { .. } | ChatBody::Result { .. })
            })
            .count();
        let entry = branch[branch.len() - group..]
            .iter()
            .find(open)
            .or_else(|| branch.iter().rev().find(open))?;
        let ChatBody::Tool {
            id, name, input, ..
        } = &entry.body
        else {
            return None;
        };
        Some(Call {
            uuid: entry.uuid.clone(),
            id: id.clone(),
            name: name.clone(),
            input: input.clone(),
            result: None,
        })
    }
}

fn outcome(entry: &ChatEntry) -> Option<Outcome> {
    match &entry.body {
        ChatBody::Result {
            error,
            text,
            images,
            detail,
            decision,
            ..
        } => Some(Outcome {
            uuid: entry.uuid.clone(),
            error: *error,
            text: text.clone(),
            images: images.clone(),
            detail: detail.clone(),
            decision: decision.clone(),
        }),
        _ => None,
    }
}

/// 去掉用户消息里 Claude Code 给贴的图占的位（`[Image #1]`），图另外画。没有图时原样留着。
fn strip_image_marks(text: &str, images: bool) -> String {
    if !images {
        return text.trim().to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("[Image #") {
        let tail = &rest[at + "[Image #".len()..];
        let digits = tail.chars().take_while(char::is_ascii_digit).count();
        match (digits > 0, tail[digits..].starts_with(']')) {
            (true, true) => {
                out.push_str(&rest[..at]);
                rest = &tail[digits + 1..];
            }
            _ => {
                out.push_str(&rest[..at + 1]);
                rest = &rest[at + 1..];
            }
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

/// 要画的一行。
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// 组成它的第一条的 uuid
    pub key: String,
    /// 组成它的条目算出来的数：一样就不用重画（见模块说明）
    pub sig: u64,
    pub row: Row,
}

impl Item {
    fn new(entry: &ChatEntry, row: Row) -> Self {
        let mut item = Item {
            key: entry.uuid.clone(),
            sig: 0,
            row,
        };
        item.mix([entry]);
        item
    }

    /// 又多了几条组成它的。
    fn mix<'a>(&mut self, entries: impl IntoIterator<Item = &'a ChatEntry>) {
        let mut hasher = DefaultHasher::new();
        self.sig.hash(&mut hasher);
        for entry in entries {
            entry.uuid.hash(&mut hasher);
        }
        self.sig = hasher.finish();
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    /// 用户的消息（贴的图另外列着）
    User {
        text: String,
        images: Vec<ChatImage>,
    },
    /// 回复的一段文字（Markdown）
    Text { text: String },
    /// 连着的几次读取、搜索
    Reads { calls: Vec<Call> },
    /// 一次别的工具调用：运行命令、改文件、子任务……（比别的行大得多，放到堆上）
    Tool { call: Box<Call> },
    /// 斜杠命令、`!` 命令（`name` 是 `!`），带着它的输出
    Command {
        name: String,
        args: String,
        output: Vec<String>,
    },
    /// 提示：`interrupt`、`compact`、`recap`、`task`、`error`、`info`；没有命令的输出是 `output`
    Note { tag: String, text: String },
    /// 一轮的用时
    Turn { ms: u64 },
}

impl Row {
    /// 这一行只画了一次工具调用的话，是哪一次（它的 uuid）。
    pub fn single_call(&self) -> Option<&str> {
        match self {
            Row::Tool { call } => Some(&call.uuid),
            Row::Reads { calls } if calls.len() == 1 => Some(&calls[0].uuid),
            _ => None,
        }
    }
}

/// 一次工具调用和它的结果。
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub uuid: String,
    pub id: String,
    pub name: String,
    pub input: Value,
    pub result: Option<Outcome>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub uuid: String,
    pub error: bool,
    pub text: String,
    pub images: Vec<ChatImage>,
    pub detail: Value,
    pub decision: Option<Decision>,
}

/// 工具卡片上写的怎么批准的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Approval {
    /// 按设置、模式自动批准的
    Auto,
    /// 用户这次允许
    Once,
    /// 用户允许，且以后不再问
    Always,
    Rejected,
}

impl Outcome {
    /// 怎么批准的；记录里没写、看不出来的是 `None`。
    pub fn approval(&self) -> Option<Approval> {
        if self.error && self.text.starts_with(REJECTED) {
            return Some(Approval::Rejected);
        }
        let decision = self.decision.as_ref()?;
        if decision.rejected() {
            return Some(Approval::Rejected);
        }
        match decision.source.as_str() {
            "user_temporary" => Some(Approval::Once),
            "user_permanent" => Some(Approval::Always),
            "config" | "hook" => Some(Approval::Auto),
            _ => None,
        }
    }
}

impl Call {
    /// 参数里的一个字符串字段（没有是空的）。
    pub fn arg(&self, name: &str) -> &str {
        self.input[name].as_str().unwrap_or_default()
    }
}

/// 改文件的一段对比：每行带着是加的（`+`）、删的（`-`）还是没变的（空格）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    /// 旧文件、新文件里从第几行起（没有行号的是 0）
    pub old_start: u64,
    pub new_start: u64,
    pub lines: Vec<String>,
}

/// 改文件的工具（`Edit`、`MultiEdit`、`Write`、`NotebookEdit`）的对比。做完了的用 Claude Code 记的
/// `structuredPatch`；还在等确认的用参数里的 `old_string`、`new_string`（新建文件是 `content`）。
/// 不是改文件的、看不出来的是 `None`。
pub fn edit_hunks(call: &Call) -> Option<Vec<Hunk>> {
    if !matches!(
        call.name.as_str(),
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit"
    ) {
        return None;
    }
    if let Some(result) = &call.result
        && let Some(patch) = result.detail["structuredPatch"].as_array()
        && !patch.is_empty()
    {
        let hunks: Vec<Hunk> = patch
            .iter()
            .filter_map(|hunk| {
                let lines = hunk["lines"]
                    .as_array()?
                    .iter()
                    .filter_map(|line| line.as_str().map(str::to_string))
                    .collect();
                Some(Hunk {
                    old_start: hunk["oldStart"].as_u64().unwrap_or(0),
                    new_start: hunk["newStart"].as_u64().unwrap_or(0),
                    lines,
                })
            })
            .collect();
        if !hunks.is_empty() {
            return Some(hunks);
        }
    }
    // 新建的文件：整份都是加的
    let whole = |text: &str| Hunk {
        old_start: 0,
        new_start: 1,
        lines: text.lines().map(|line| format!("+{line}")).collect(),
    };
    if let Some(result) = &call.result
        && result.detail["type"].as_str() == Some("create")
        && let Some(content) = result.detail["content"].as_str()
    {
        return Some(vec![whole(content)]);
    }
    let pair = |old: &str, new: &str| Hunk {
        old_start: 0,
        new_start: 0,
        lines: old
            .lines()
            .map(|line| format!("-{line}"))
            .chain(new.lines().map(|line| format!("+{line}")))
            .collect(),
    };
    match call.name.as_str() {
        "Write" => Some(vec![whole(call.arg("content"))]),
        "Edit" => Some(vec![pair(call.arg("old_string"), call.arg("new_string"))]),
        "MultiEdit" => Some(
            call.input["edits"]
                .as_array()?
                .iter()
                .map(|edit| {
                    pair(
                        edit["old_string"].as_str().unwrap_or_default(),
                        edit["new_string"].as_str().unwrap_or_default(),
                    )
                })
                .collect(),
        ),
        _ => None,
    }
}

/// 一行对比加了几行、删了几行。
pub fn counts(hunks: &[Hunk]) -> (usize, usize) {
    hunks
        .iter()
        .flat_map(|hunk| &hunk.lines)
        .fold((0, 0), |(added, removed), line| match line.chars().next() {
            Some('+') => (added + 1, removed),
            Some('-') => (added, removed + 1),
            _ => (added, removed),
        })
}

/// 运行命令的输出：Claude Code 记的 `stdout`、`stderr`，没有就用给模型看的结果文字。
pub fn command_output(call: &Call) -> String {
    let Some(result) = &call.result else {
        return String::new();
    };
    let stdout = result.detail["stdout"].as_str().unwrap_or_default();
    let stderr = result.detail["stderr"].as_str().unwrap_or_default();
    match (stdout.trim().is_empty(), stderr.trim().is_empty()) {
        (false, false) => format!("{}\n{}", stdout.trim_end(), stderr.trim_end()),
        (false, true) => stdout.trim_end().to_string(),
        (true, false) => stderr.trim_end().to_string(),
        (true, true) if result.detail.is_object() && !result.error => String::new(),
        (true, true) => result.text.trim_end().to_string(),
    }
}

/// 「claude-haiku-5-5」→「Haiku 5.5」，「claude-opus-5-5-20261101」→「Opus 5.5」；认不出的原样。
pub fn model_label(model: &str) -> String {
    let Some(rest) = model.strip_prefix("claude-") else {
        return model.to_string();
    };
    let mut parts = rest.split('-');
    let Some(family) = parts.next().filter(|family| !family.is_empty()) else {
        return model.to_string();
    };
    // 版本号是后面的一两个小数字；日期（八位）、别的不要
    let version: Vec<&str> = parts
        .take_while(|part| part.len() <= 2 && part.chars().all(|c| c.is_ascii_digit()))
        .take(2)
        .collect();
    let mut name = String::new();
    let mut chars = family.chars();
    if let Some(first) = chars.next() {
        name.extend(first.to_uppercase());
        name.push_str(chars.as_str());
    }
    if !version.is_empty() {
        name.push(' ');
        name.push_str(&version.join("."));
    }
    name
}

/// 用时：「6.2 秒」「42 秒」「1 分 05 秒」（十秒以上和任务页的写法一样）。
pub fn duration_label(ms: u64) -> String {
    match ms / 1000 {
        secs @ 0..10 => fr_core::tf!("{s} 秒", s = format!("{}.{}", secs, ms % 1000 / 100)),
        secs => crate::tasks::text::duration(secs),
    }
}

/// 这一行组成它的东西：测试用。
#[cfg(test)]
impl Row {
    fn kind(&self) -> &'static str {
        match self {
            Row::User { .. } => "user",
            Row::Text { .. } => "text",
            Row::Reads { .. } => "reads",
            Row::Tool { .. } => "tool",
            Row::Command { .. } => "command",
            Row::Note { .. } => "note",
            Row::Turn { .. } => "turn",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(uuid: &str, parent: Option<&str>, body: ChatBody) -> ChatEntry {
        ChatEntry {
            uuid: uuid.into(),
            parent: parent.map(str::to_string),
            at: String::new(),
            body,
        }
    }

    fn user(text: &str) -> ChatBody {
        ChatBody::User {
            text: text.into(),
            images: Vec::new(),
        }
    }

    fn text(text: &str) -> ChatBody {
        ChatBody::Text {
            text: text.into(),
            model: "claude-haiku-5-5".into(),
        }
    }

    fn tool(id: &str, name: &str, input: Value) -> ChatBody {
        ChatBody::Tool {
            id: id.into(),
            name: name.into(),
            input,
            model: String::new(),
        }
    }

    fn result(id: &str, text: &str) -> ChatBody {
        ChatBody::Result {
            id: id.into(),
            error: false,
            text: text.into(),
            images: Vec::new(),
            detail: Value::Null,
            decision: None,
        }
    }

    fn push(entries: Vec<ChatEntry>) -> ChatPush {
        ChatPush {
            entries,
            ..ChatPush::default()
        }
    }

    fn kinds(chat: &Chat) -> Vec<&'static str> {
        chat.items().iter().map(|item| item.row.kind()).collect()
    }

    #[test]
    fn 读取合成一行_结果接在调用上() {
        let mut chat = Chat::default();
        let applied = chat.apply(push(vec![
            entry("u1", None, user("看看这两个文件")),
            entry(
                "t1",
                Some("u1"),
                tool("a", "Read", json!({"file_path": "a.rs"})),
            ),
            entry(
                "t2",
                Some("t1"),
                tool("b", "Grep", json!({"pattern": "foo"})),
            ),
            entry("r1", Some("t2"), result("a", "1 行")),
            entry("r2", Some("r1"), result("b", "没有")),
            entry(
                "t3",
                Some("r2"),
                tool("c", "Bash", json!({"command": "ls"})),
            ),
            entry("r3", Some("t3"), result("c", "a.rs")),
            entry("x1", Some("r3"), text("看完了")),
            entry("d1", Some("x1"), ChatBody::Turn { ms: 6201 }),
        ]));
        assert!(applied.entries && applied.user);
        assert_eq!(chat.model, "claude-haiku-5-5");
        assert_eq!(kinds(&chat), ["user", "reads", "tool", "text", "turn"]);
        let items = chat.items();
        let Row::Reads { calls } = &items[1].row else {
            panic!("不是读取");
        };
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1].result.as_ref().unwrap().text, "没有");
        // 结果来了，那一行的签名变了，key 不变
        let mut waiting = Chat::default();
        waiting.apply(push(vec![
            entry("u1", None, user("跑一下")),
            entry(
                "t3",
                Some("u1"),
                tool("c", "Bash", json!({"command": "ls"})),
            ),
        ]));
        let before = waiting.items();
        assert_eq!(waiting.waiting_call().unwrap().id, "c");
        waiting.apply(push(vec![entry("r3", Some("t3"), result("c", "a.rs"))]));
        let after = waiting.items();
        assert_eq!(before[1].key, after[1].key);
        assert_ne!(before[1].sig, after[1].sig);
        assert_eq!(before[0], after[0]);
        assert!(waiting.waiting_call().is_none());
    }

    /// 照真记录里的样子：一条回复里并行的几次调用串成一串，结果各自接在自己那次调用后面。
    #[test]
    fn 并行的调用_结果在旁支上也配得上_等确认的是这一组里第一个没结果的() {
        let mut chat = Chat::default();
        let edit = |id: &str, file: &str| tool(id, "Edit", json!({"file_path": file}));
        chat.apply(push(vec![
            entry("u1", None, user("改三个文件")),
            entry("t1", Some("u1"), edit("a", "a.rs")),
            entry("t2", Some("t1"), edit("b", "b.rs")),
            entry("t3", Some("t2"), edit("c", "c.rs")),
            // 第一个改完了（结果接在 t1 后面），第二个在等确认
            entry("r1", Some("t1"), result("a", "ok")),
        ]));
        // 最后一条是旁支上的结果，还是从 t3 往回走：三次调用都在
        assert_eq!(kinds(&chat), ["user", "tool", "tool", "tool"]);
        assert_eq!(chat.waiting_call().unwrap().id, "b");
        chat.apply(push(vec![
            entry("r2", Some("t2"), result("b", "ok")),
            entry("r3", Some("t3"), result("c", "ok")),
            entry("x1", Some("r3"), text("改好了")),
        ]));
        assert_eq!(kinds(&chat), ["user", "tool", "tool", "tool", "text"]);
        for item in &chat.items()[1..4] {
            let Row::Tool { call } = &item.row else {
                panic!("不是工具");
            };
            assert!(call.result.is_some(), "{} 没配上结果", call.id);
        }
        assert!(chat.waiting_call().is_none());
    }

    #[test]
    fn 压缩的边界和摘要合成一行() {
        let mut chat = Chat::default();
        let compact = |text: &str| ChatBody::Note {
            tag: "compact".into(),
            text: text.into(),
        };
        chat.apply(push(vec![
            entry("x1", None, text("压缩前")),
            entry("b1", Some("x1"), compact("")),
            entry("s1", Some("b1"), compact("摘要")),
            entry("x2", Some("s1"), text("压缩后")),
        ]));
        let items = chat.items();
        assert_eq!(kinds(&chat), ["text", "note", "text"]);
        assert_eq!(
            items[1].row,
            Row::Note {
                tag: "compact".into(),
                text: "摘要".into()
            }
        );
    }

    /// 一条条收（像会话进行中那样），每次只重排变了的部分，都和从头排的一样：并进最后一行的
    /// （读取、命令的输出、压缩的摘要），晚到的结果，回退另起一支。
    #[test]
    fn 只重排变了的部分_和从头排的一样() {
        let compact = |text: &str| ChatBody::Note {
            tag: "compact".into(),
            text: text.into(),
        };
        let all = vec![
            entry("u1", None, user("看看")),
            entry(
                "t1",
                Some("u1"),
                tool("a", "Read", json!({"file_path": "a.rs"})),
            ),
            entry("t2", Some("t1"), tool("b", "Grep", json!({"pattern": "x"}))),
            entry("r1", Some("t1"), result("a", "1")),
            entry("r2", Some("t2"), result("b", "2")),
            entry(
                "c1",
                Some("r2"),
                ChatBody::Command {
                    name: "/model".into(),
                    args: String::new(),
                },
            ),
            entry("o1", Some("c1"), ChatBody::Output { text: "ok".into() }),
            entry("b1", Some("o1"), compact("")),
            entry("s1", Some("b1"), compact("摘要")),
            entry(
                "e1",
                Some("s1"),
                tool("c", "Edit", json!({"file_path": "c.rs"})),
            ),
            entry(
                "e2",
                Some("e1"),
                tool("d", "Bash", json!({"command": "ls"})),
            ),
            entry("r4", Some("e2"), result("d", "a.rs")),
            entry("x1", Some("r4"), text("好了")),
            // 回退：从 u1 另起一支
            entry("u2", Some("u1"), user("换个说法")),
            entry("x2", Some("u2"), text("好")),
            // 旧分支上那次调用的结果后来才到
            entry("r3", Some("e1"), result("c", "ok")),
            entry(
                "t3",
                Some("x2"),
                tool("e", "Read", json!({"file_path": "b.rs"})),
            ),
            entry("r5", Some("t3"), result("e", "2")),
        ];
        let mut chat = Chat::default();
        chat.apply(ChatPush {
            loaded: true,
            ..ChatPush::default()
        });
        for entry in all {
            let uuid = entry.uuid.clone();
            chat.apply(push(vec![entry]));
            chat.relayout();
            assert_eq!(chat.shown(), chat.items().as_slice(), "收到 {uuid} 以后");
        }
        // 回退后的那一支：u1 → u2 → x2 → t3
        assert_eq!(kinds(&chat), ["user", "user", "text", "reads"]);
    }

    #[test]
    fn 只画当前这一支() {
        let mut chat = Chat::default();
        chat.apply(push(vec![
            entry("u1", None, user("第一条")),
            entry("x1", Some("u1"), text("回复一")),
            entry("u2", Some("x1"), user("第二条")),
            entry("x2", Some("u2"), text("回复二")),
            // 回退到第一条回复后面重新写
            entry("u3", Some("x1"), user("改过的第二条")),
        ]));
        let texts: Vec<String> = chat
            .items()
            .into_iter()
            .map(|item| match item.row {
                Row::User { text, .. } | Row::Text { text } => text,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(texts, ["第一条", "回复一", "改过的第二条"]);
    }

    #[test]
    fn 换会话从头来_模式只取最新的() {
        let mut chat = Chat::default();
        chat.apply(push(vec![
            entry(
                "",
                None,
                ChatBody::Mode {
                    mode: "default".into(),
                },
            ),
            entry("u1", None, user("你好")),
            entry(
                "",
                None,
                ChatBody::Mode {
                    mode: "acceptEdits".into(),
                },
            ),
        ]));
        assert_eq!(chat.mode, "acceptEdits");
        assert_eq!(chat.items().len(), 1);
        let applied = chat.apply(ChatPush {
            reset: true,
            status: Some("idle".into()),
            ..ChatPush::default()
        });
        assert!(applied.reset && !applied.entries);
        assert!(chat.items().is_empty());
        assert_eq!(chat.status, "idle");
        assert_eq!(chat.mode, "");
    }

    #[test]
    fn 命令的输出接在命令后面_贴的图去掉占位() {
        let mut chat = Chat::default();
        chat.apply(push(vec![
            entry(
                "c1",
                None,
                ChatBody::Command {
                    name: "/cost".into(),
                    args: String::new(),
                },
            ),
            entry(
                "o1",
                Some("c1"),
                ChatBody::Output {
                    text: "共 0.1 美元".into(),
                },
            ),
            entry(
                "u1",
                Some("o1"),
                ChatBody::User {
                    text: "[Image #1] 这张图里是什么？[Image #x]".into(),
                    images: vec![ChatImage {
                        media: "image/png".into(),
                        at: 10,
                        index: 0,
                        size: 100,
                    }],
                },
            ),
        ]));
        let items = chat.items();
        assert_eq!(kinds(&chat), ["command", "user"]);
        assert_eq!(
            items[0].row,
            Row::Command {
                name: "/cost".into(),
                args: String::new(),
                output: vec!["共 0.1 美元".into()],
            }
        );
        let Row::User { text, images } = &items[1].row else {
            panic!("不是用户消息");
        };
        assert_eq!(text, "这张图里是什么？[Image #x]");
        assert_eq!(images.len(), 1);
    }

    #[test]
    fn 改文件的对比和批准方式() {
        // 等确认时用参数
        let waiting = Call {
            uuid: "t".into(),
            id: "a".into(),
            name: "Edit".into(),
            input: json!({"file_path": "a.rs", "old_string": "x\ny", "new_string": "z"}),
            result: None,
        };
        let hunks = edit_hunks(&waiting).unwrap();
        assert_eq!(hunks[0].lines, ["-x", "-y", "+z"]);
        assert_eq!(counts(&hunks), (1, 2));
        // 做完了用记下的 structuredPatch
        let done = Call {
            result: Some(Outcome {
                uuid: "r".into(),
                error: false,
                text: "ok".into(),
                images: Vec::new(),
                detail: json!({"structuredPatch": [
                    {"oldStart": 3, "oldLines": 2, "newStart": 3, "newLines": 1,
                     "lines": [" a", "-x", "+z"]}
                ]}),
                decision: Some(Decision {
                    decision: "accept".into(),
                    source: "user_temporary".into(),
                    reason: String::new(),
                    scope: "once".into(),
                }),
            }),
            ..waiting.clone()
        };
        let hunks = edit_hunks(&done).unwrap();
        assert_eq!(hunks[0].old_start, 3);
        assert_eq!(hunks[0].lines, [" a", "-x", "+z"]);
        assert_eq!(
            done.result.as_ref().unwrap().approval(),
            Some(Approval::Once)
        );
        // 新建文件
        let create = Call {
            name: "Write".into(),
            input: json!({"file_path": "n.txt", "content": "hello\nworld"}),
            ..waiting.clone()
        };
        assert_eq!(edit_hunks(&create).unwrap()[0].lines, ["+hello", "+world"]);
        // 按 Esc 拒绝的：没有 permissionDecision，只有那句话
        let rejected = Outcome {
            uuid: "r".into(),
            error: true,
            text: "The user doesn't want to proceed with this tool use. The tool use was rejected"
                .into(),
            images: Vec::new(),
            detail: Value::Null,
            decision: None,
        };
        assert_eq!(rejected.approval(), Some(Approval::Rejected));
        // 不是改文件的
        let bash = Call {
            name: "Bash".into(),
            ..waiting
        };
        assert!(edit_hunks(&bash).is_none());
    }

    #[test]
    fn 命令输出_模型名_用时() {
        let call = Call {
            uuid: "t".into(),
            id: "a".into(),
            name: "Bash".into(),
            input: json!({"command": "ls"}),
            result: Some(Outcome {
                uuid: "r".into(),
                error: false,
                text: "a.rs".into(),
                images: Vec::new(),
                detail: json!({"stdout": "a.rs\n", "stderr": "", "interrupted": false}),
                decision: None,
            }),
        };
        assert_eq!(command_output(&call), "a.rs");
        assert_eq!(model_label("claude-haiku-5-5"), "Haiku 5.5");
        assert_eq!(model_label("claude-opus-5-5-20261101"), "Opus 5.5");
        assert_eq!(model_label("claude-fable-5-2"), "Fable 5.2");
        assert_eq!(model_label("gpt-6"), "gpt-6");
        assert_eq!(duration_label(6201), "6.2 秒");
        assert_eq!(duration_label(42_000), "42 秒");
        assert_eq!(duration_label(65_000), "1 分 05 秒");
    }
}
