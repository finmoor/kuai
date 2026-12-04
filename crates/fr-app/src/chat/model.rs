//! 对话视图的数据：收 kuaid 推来的条目（[`fr_core::chat`]），排成要画的一行行（[`Item`]）。不碰界面，
//! 单独测。
//!
//! - 条目按记录里的先后收着。要画的是当前这一支：从最后一条不是工具结果的顺着 `parent` 往回走（回退、
//!   改写过的旧分支不画）。一条回复里并行的几次工具调用串成一串，结果却各自接在自己那次调用后面：
//!   最后一条是结果时它多半在旁支上，所以不从它起。
//! - 工具调用和它的结果合成一行（按工具调用的 `id` 在收到的全部条目里找，结果不一定在这一支上）；
//!   连着的几次读取、搜索合成一行，连着的几次改文件也合成一行；压缩的边界和摘要合成一行。
//! - 每一行有个 `key`（组成它的第一条的 uuid）和 `sig`（组成它的所有条目的 uuid 算出来的数）：记录里
//!   的条目写下就不变，组成一样内容就一样。界面按它们只换变了的那几行（`ListState::splice`）。
//! - 排好的一行行再按「轮」分（[`blocks`]，照 T3 Code）：用户的一句话带起的回复是一轮，结束了的一轮
//!   分成过程（工具调用、中间说的话）和最后的回答。

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use fr_core::chat::{ChatBody, ChatEntry, ChatImage, ChatPush, ChatSession, Decision};
use fr_core::term_text::Prompt;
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

/// 改文件的工具：连着的几次也合成一行（「修改 3 个文件」）
pub const EDITS: [&str; 4] = ["Edit", "MultiEdit", "Write", "NotebookEdit"];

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
    /// 最近一段回复是哪个模型写的；之后用 `/model` 换了的是换成的（显示名，如 `Sonnet 5.5`）
    pub model: String,
    /// 打开时只读了最近一段：前面没读的条数（kuaid 推来的 `older`）
    pub older: u32,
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
        if push.older > 0 {
            self.older = push.older;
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
                ChatBody::Output { text } => {
                    if let Some(name) = switched_model(text)
                        && name != self.model
                    {
                        self.model = name;
                        applied.status = true;
                    }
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
        // 压缩后 Claude Code 把压缩前的几条原样重写一遍（kuaid 另起编号 `<uuid>~2`）：正文一样的
        // 重写只用来接链，不再显示第二遍
        let mut kept: Vec<usize> = Vec::with_capacity(out.len());
        for index in out {
            let entry = &self.entries[index];
            let copy = entry.uuid.rsplit_once('~').is_some_and(|(base, n)| {
                n.parse::<u32>().is_ok()
                    && kept.iter().any(|&earlier| {
                        let other = &self.entries[earlier];
                        other.body == entry.body
                            && other
                                .uuid
                                .rsplit_once('~')
                                .map_or(other.uuid.as_str(), |(b, _)| b)
                                == base
                    })
            });
            if !copy {
                kept.push(index);
            }
        }
        kept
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
                    at: entry.at.clone(),
                    result: result.and_then(outcome),
                };
                let parts = [Some(entry), result];
                let read = READS.contains(&name.as_str());
                let edit = EDITS.contains(&name.as_str());
                if (read || edit)
                    && let Some(last) = items.last_mut()
                    && let Some(calls) = match &mut last.row {
                        Row::Reads { calls } if read => Some(calls),
                        Row::Edits { calls } if edit => Some(calls),
                        _ => None,
                    }
                {
                    calls.push(call);
                    last.mix(parts.iter().flatten().copied());
                } else {
                    let row = if read {
                        Row::Reads { calls: vec![call] }
                    } else if edit {
                        Row::Edits { calls: vec![call] }
                    } else {
                        Row::Tool {
                            call: Box::new(call),
                        }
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
    /// 结果了，就是这一轮里最后一次还没有结果的；这一轮里也没有就是 `None`：问的那次还没写进记录
    /// （一条回复里几次调用时，2.1.334 问第一次时整条回复都还没写），以前的轮里没结果的（被打断的）不算。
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
            .or_else(|| {
                branch
                    .iter()
                    .rev()
                    // 上一轮结束（Turn、打断）也要停：闲着时到的后台任务通知带起新的一轮，不能越过它
                    .take_while(|entry| match &entry.body {
                        ChatBody::User { .. }
                        | ChatBody::Command { .. }
                        | ChatBody::Turn { .. } => false,
                        ChatBody::Note { tag, .. } => tag != "interrupt",
                        _ => true,
                    })
                    .find(open)
            })?;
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
            at: entry.at.clone(),
            result: None,
        })
    }
}

/// 记录里的这次调用是不是屏幕上确认框问的那一次：命令、文件名、网址对得上才算。对不上（子任务里
/// 的调用、并发里已放行还在跑的那个）或看不出来时是 false，卡片照屏幕画。
pub fn call_matches(call: &Call, prompt: &Prompt) -> bool {
    let squash = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let screen = squash(&format!(
        "{} {} {}",
        prompt.question,
        prompt.head.join(" "),
        prompt.body.join(" ")
    ));
    match call.name.as_str() {
        "Bash" | "PowerShell" => {
            let shown = squash(&prompt.body.join(" "));
            let command = squash(call.arg("command"));
            if shown.is_empty() || command.is_empty() {
                return false;
            }
            // 屏幕上的命令可能折行、截断：比开头一截
            let n = shown.chars().count().min(command.chars().count()).min(30);
            let cut = |text: &str| text.chars().take(n).collect::<String>();
            cut(&shown) == cut(&command)
        }
        name if EDITS.contains(&name) => {
            let path = call.path().replace('\\', "/");
            let file = path.rsplit('/').next().unwrap_or_default();
            !file.is_empty() && screen.contains(file)
        }
        "WebFetch" => {
            let url = call.arg("url");
            let host = url
                .split_once("://")
                .map_or(url, |(_, rest)| rest)
                .split(['/', '?', '#'])
                .next()
                .unwrap_or_default();
            !host.is_empty() && screen.contains(host)
        }
        "ExitPlanMode" => prompt.question.to_lowercase().contains("proceed"),
        _ => false,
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
            at: entry.at.clone(),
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
    /// 组成它的第一条、最晚一条的时间（记录里的原样，ISO 8601）
    pub at: String,
    pub last: String,
    pub row: Row,
}

impl Item {
    fn new(entry: &ChatEntry, row: Row) -> Self {
        let mut item = Item {
            key: entry.uuid.clone(),
            sig: 0,
            at: entry.at.clone(),
            last: String::new(),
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
            // 时间是同一种写法（UTC，带毫秒），按字比就是按先后比
            if entry.at > self.last {
                self.last = entry.at.clone();
            }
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
    /// 连着的几次改文件（`Edit`、`Write`……）
    Edits { calls: Vec<Call> },
    /// 一次别的工具调用：运行命令、子任务、计划……（比别的行大得多，放到堆上）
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
    /// 这一行画的几次工具调用。
    pub fn calls(&self) -> &[Call] {
        match self {
            Row::Reads { calls } | Row::Edits { calls } => calls,
            Row::Tool { call } => std::slice::from_ref(&**call),
            _ => &[],
        }
    }

    /// 计划（`ExitPlanMode`）：是回答一样的内容，不折进过程。
    pub fn is_plan(&self) -> bool {
        matches!(self, Row::Tool { call } if call.name == "ExitPlanMode")
    }

    /// 过程里的一步：工具调用（计划除外）。
    pub fn is_step(&self) -> bool {
        matches!(
            self,
            Row::Reads { .. } | Row::Edits { .. } | Row::Tool { .. }
        ) && !self.is_plan()
    }
}

/// 一次工具调用和它的结果。
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub uuid: String,
    pub id: String,
    pub name: String,
    pub input: Value,
    /// 调用的时间（记录里的原样）
    pub at: String,
    pub result: Option<Outcome>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub uuid: String,
    /// 结果写下的时间
    pub at: String,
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

    /// 改的哪个文件（改文件的工具；别的是空的）。
    pub fn path(&self) -> &str {
        match self.arg("file_path") {
            "" => self.arg("notebook_path"),
            path => path,
        }
    }

    /// 从调用到结果用了多久（毫秒）：两个时间都是主机上 Claude Code 记的，不受两台电脑钟差的影响。
    pub fn took(&self) -> Option<u64> {
        let result = self.result.as_ref()?;
        let ms = parse_at(&result.at)? - parse_at(&self.at)?;
        u64::try_from(ms).ok()
    }

    /// 被拒绝了。
    pub fn rejected(&self) -> bool {
        self.result.as_ref().and_then(Outcome::approval) == Some(Approval::Rejected)
    }
}

/// 记录里的时间（`2026-11-29T13:47:00.123Z`，也认 `+08:00` 这样的时区）换成毫秒数，只用来相减。
/// 认不出是 None。
pub fn parse_at(at: &str) -> Option<i64> {
    let num = |range: std::ops::Range<usize>| -> Option<i64> {
        let part = at.get(range)?;
        part.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let bytes = at.as_bytes();
    if bytes.len() < 19 || bytes[4] != b'-' || bytes[7] != b'-' || bytes[10] != b'T' {
        return None;
    }
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hour, minute, second) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let mut rest = &at[19..];
    let mut ms = 0;
    if let Some(fraction) = rest.strip_prefix('.') {
        let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
        // 只要前三位（毫秒）
        let head = &fraction[..digits.min(3)];
        ms = format!("{head:0<3}").parse().ok()?;
        rest = &fraction[digits..];
    }
    let offset = match rest {
        "" | "Z" | "z" => 0,
        zone => {
            let sign = match zone.as_bytes()[0] {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let zone = zone[1..].replace(':', "");
            let hours: i64 = zone.get(0..2)?.parse().ok()?;
            let minutes: i64 = zone.get(2..4).unwrap_or("0").parse().ok()?;
            sign * (hours * 60 + minutes)
        }
    };
    // 公历日期换成天数（Howard Hinnant 的算法）
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset * 60;
    Some(seconds * 1000 + ms)
}

// ---------- 按「轮」分 ----------

/// 列表里的一块：单独的一行，或者一轮。
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    /// 不属于哪一轮的：压缩的分隔、回顾……
    Plain(usize),
    Turn(Turn),
}

/// 一轮：用户的一句话（或者斜杠命令、后台任务的通知）带起的回复。下标都是 [`Chat::shown`] 里第几行。
#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    /// 带起这一轮的那一行；接在压缩后面、没有带头的是 None
    pub head: Option<usize>,
    /// 过程：工具调用、中间说的话、出过的错
    pub steps: Vec<usize>,
    /// 最后的回答：结束了才分出来（过程最后连着的几段文字、错误）
    pub answer: Vec<usize>,
    pub end: End,
}

/// 一轮怎么结束的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum End {
    /// 还在进行
    Running,
    /// 结束了，用了多久（毫秒）：记录里记的一轮用时；没记的按时间算，算不出是 None
    Done(Option<u64>),
    /// 用户打断了
    Interrupted,
    /// 用户拒绝了一次工具调用，这一轮就停在那里
    Rejected,
}

impl Turn {
    /// 这一轮的第一行（折叠行、改动这些现算的行，key 从它来）。
    pub fn first(&self) -> Option<usize> {
        self.head
            .or_else(|| self.steps.first().copied())
            .or_else(|| self.answer.first().copied())
    }
}

/// 把排好的一行行分成一块块（照 T3 Code）。`live` 是 Claude Code 正在干活（`busy`、`waiting`）：最后
/// 一轮还没结束就是进行中，不分回答。
///
/// - 用户的消息、斜杠命令带起一轮；干活时发的、中途吸收的消息也另起一轮（T3 Code 的 steer），前一段
///   按结束了的画。后台任务的通知在一轮中间到就是过程里的一步，闲着时到的才带起一轮。
/// - 一轮的用时（`turn_duration`）、打断了，这一轮就结束。
/// - 压缩、回顾单独一行，不折进哪一轮（自动压缩发生在一轮中间时，前后分成两段）。
pub fn blocks(items: &[Item], live: bool) -> Vec<Block> {
    #[derive(Default)]
    struct Open {
        head: Option<usize>,
        body: Vec<usize>,
        ms: Option<u64>,
        interrupted: bool,
    }
    let close = |open: Option<Open>, running: bool, out: &mut Vec<Block>| {
        let Some(open) = open else {
            return;
        };
        if running {
            out.push(Block::Turn(Turn {
                head: open.head,
                steps: open.body,
                answer: Vec::new(),
                end: End::Running,
            }));
            return;
        }
        let answer_like = |at: &usize| match &items[*at].row {
            Row::Text { .. } => true,
            Row::Note { tag, .. } => tag == "error",
            _ => false,
        };
        let split = open
            .body
            .iter()
            .rposition(|at| !answer_like(at))
            .map_or(0, |at| at + 1);
        let (steps, answer) = (open.body[..split].to_vec(), open.body[split..].to_vec());
        let end = if open.interrupted {
            // 最后一次工具调用被拒绝了：是拒绝停下的
            let last = steps
                .iter()
                .rev()
                .map(|&at| items[at].row.calls())
                .find(|calls| !calls.is_empty());
            match last.is_some_and(|calls| calls.iter().any(Call::rejected)) {
                true => End::Rejected,
                false => End::Interrupted,
            }
        } else {
            End::Done(open.ms.or_else(|| span(items, open.head, &open.body)))
        };
        out.push(Block::Turn(Turn {
            head: open.head,
            steps,
            answer,
            end,
        }));
    };
    let mut out = Vec::new();
    let mut open: Option<Open> = None;
    for (at, item) in items.iter().enumerate() {
        let tag = match &item.row {
            Row::Note { tag, .. } => tag.as_str(),
            _ => "",
        };
        match &item.row {
            Row::User { .. } | Row::Command { .. } => {
                close(open.take(), false, &mut out);
                open = Some(Open {
                    head: Some(at),
                    ..Open::default()
                });
            }
            // 后台任务的通知、别的会话发来的消息：多半在一轮中间到，那是这一轮过程里的一步，不另起
            // 一轮（不然一轮被切成好几段）；闲着时到的，Claude Code 接着处理它，带起一轮
            Row::Note { .. } if tag == "task" || tag == "peer" => match open.as_mut() {
                Some(turn) => turn.body.push(at),
                None => {
                    open = Some(Open {
                        head: Some(at),
                        ..Open::default()
                    })
                }
            },
            Row::Turn { ms } => {
                if let Some(mut turn) = open.take() {
                    turn.ms = Some(*ms);
                    close(Some(turn), false, &mut out);
                }
            }
            Row::Note { .. } if tag == "interrupt" => {
                if let Some(mut turn) = open.take() {
                    turn.interrupted = true;
                    close(Some(turn), false, &mut out);
                }
            }
            Row::Note { .. } if tag == "compact" || tag == "recap" => {
                close(open.take(), false, &mut out);
                out.push(Block::Plain(at));
            }
            // 别的提示、没有命令的输出：在一轮里就算过程，不在就单独一行
            Row::Note { .. } if tag != "error" => match open.as_mut() {
                Some(turn) => turn.body.push(at),
                None => out.push(Block::Plain(at)),
            },
            _ => open.get_or_insert_with(Open::default).body.push(at),
        }
    }
    close(open.take(), live, &mut out);
    out
}

/// 没记用时的一轮：从带起它的那一行到最后一条的时间差。
fn span(items: &[Item], head: Option<usize>, body: &[usize]) -> Option<u64> {
    let start = head.or_else(|| body.first().copied())?;
    let from = parse_at(&items[start].at)?;
    let to = body
        .iter()
        .filter_map(|&at| parse_at(&items[at].last))
        .max()?;
    u64::try_from(to - from).ok()
}

/// 结束了的一轮里过程有几步（工具调用的行数，计划不算）。
pub fn step_count(items: &[Item], steps: &[usize]) -> usize {
    steps.iter().filter(|&&at| items[at].row.is_step()).count()
}

/// 进行中的一轮的过程怎么摆：连着的几次工具调用只露最新的一步（照 T3 Code），点开才看这一段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Live {
    /// 照常一行：中间说的话、计划、单独一次工具调用
    One(usize),
    /// 连着的几次工具调用
    Run(Vec<usize>),
}

pub fn live_steps(items: &[Item], steps: &[usize]) -> Vec<Live> {
    fn flush(run: &mut Vec<usize>, out: &mut Vec<Live>) {
        match run.len() {
            0 => {}
            1 => out.push(Live::One(run[0])),
            _ => out.push(Live::Run(std::mem::take(run))),
        }
        run.clear();
    }
    let mut out = Vec::new();
    let mut run = Vec::new();
    for &at in steps {
        if items[at].row.is_step() {
            run.push(at);
        } else {
            flush(&mut run, &mut out);
            out.push(Live::One(at));
        }
    }
    flush(&mut run, &mut out);
    out
}

/// 一轮里改了的一个文件：这一轮里改它的几次的对比连在一起。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    pub hunks: Vec<Hunk>,
    pub added: usize,
    pub removed: usize,
}

/// 这一轮有没有改成了的文件（不算对比：排列表时每次都要问）。
pub fn has_changes(items: &[Item], steps: &[usize]) -> bool {
    steps
        .iter()
        .flat_map(|&at| items[at].row.calls())
        .any(|call| {
            EDITS.contains(&call.name.as_str())
                && call.result.as_ref().is_some_and(|result| !result.error)
        })
}

/// 这一轮改了的文件（改成了的，出错、拒绝的不算），按头一次改它的先后。
pub fn changes(items: &[Item], steps: &[usize]) -> Vec<FileChange> {
    let mut out: Vec<FileChange> = Vec::new();
    let edits = steps
        .iter()
        .flat_map(|&at| items[at].row.calls())
        .filter(|call| EDITS.contains(&call.name.as_str()))
        .filter(|call| call.result.as_ref().is_some_and(|result| !result.error));
    for call in edits {
        let Some(hunks) = edit_hunks(call).filter(|hunks| !hunks.is_empty()) else {
            continue;
        };
        match out.iter_mut().find(|change| change.path == call.path()) {
            Some(change) => change.hunks.extend(hunks),
            None => out.push(FileChange {
                path: call.path().to_string(),
                hunks,
                added: 0,
                removed: 0,
            }),
        }
    }
    for change in &mut out {
        (change.added, change.removed) = counts(&change.hunks);
    }
    out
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
/// `/model` 的输出里换成的模型（「Set model to `Sonnet 5.5` and saved as your default …」）：换完、
/// 还没有新的回复时，最近一段回复的模型还是换之前的。认不出是 None。
fn switched_model(text: &str) -> Option<String> {
    let rest = text.trim().strip_prefix("Set model to ")?;
    let name = match rest.strip_prefix('`') {
        Some(quoted) => quoted.split('`').next()?,
        None => {
            let end = [
                " and ", " (", "
",
            ]
            .iter()
            .filter_map(|sep| rest.find(sep))
            .min()
            .unwrap_or(rest.len());
            &rest[..end]
        }
    };
    let name = name.trim().trim_end_matches('.');
    (!name.is_empty()).then(|| name.to_string())
}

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
            Row::Edits { .. } => "edits",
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
    fn 用_model_换了模型_还没有新回复时显示换成的() {
        let mut chat = Chat::default();
        let output = |text: &str| ChatBody::Output { text: text.into() };
        chat.apply(push(vec![
            entry("u1", None, user("你好")),
            entry("x1", Some("u1"), text("你好")),
            entry(
                "o1",
                Some("x1"),
                output("Set model to `Sonnet 5.5` and saved as your default for new sessions"),
            ),
        ]));
        assert_eq!(model_label(&chat.model), "Sonnet 5.5");
        chat.apply(push(vec![entry(
            "o2",
            Some("o1"),
            output("Set model to Opus 5.5 (1M context)"),
        )]));
        assert_eq!(chat.model, "Opus 5.5");
        // 别的输出不算；之后的回复照旧按它的模型
        chat.apply(push(vec![
            entry("o3", Some("o2"), output("Set effort level to medium")),
            entry("x2", Some("o3"), text("好")),
        ]));
        assert_eq!(chat.model, "claude-haiku-5-5");
        assert_eq!(switched_model("Set model to Haiku"), Some("Haiku".into()));
        assert_eq!(switched_model("Model unchanged"), None);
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
        // 最后一条是旁支上的结果，还是从 t3 往回走：三次调用都在（连着的改文件合成一行）
        assert_eq!(kinds(&chat), ["user", "edits"]);
        assert_eq!(chat.items()[1].row.calls().len(), 3);
        assert_eq!(chat.waiting_call().unwrap().id, "b");
        chat.apply(push(vec![
            entry("r2", Some("t2"), result("b", "ok")),
            entry("r3", Some("t3"), result("c", "ok")),
            entry("x1", Some("r3"), text("改好了")),
        ]));
        assert_eq!(kinds(&chat), ["user", "edits", "text"]);
        for call in chat.items()[1].row.calls() {
            assert!(call.result.is_some(), "{} 没配上结果", call.id);
        }
        assert!(chat.waiting_call().is_none());
    }

    /// 2.1.334：一条回复里有几次调用时，问第一次时整条回复还没写进记录。以前的轮里被打断、没有结果的
    /// 调用不能当成在等确认的（确认框会显示成那次的命令）。
    #[test]
    fn 等确认的那次还没写进记录_不拿以前的轮里没结果的() {
        let mut chat = Chat::default();
        chat.apply(push(vec![
            entry("u1", None, user("跑测试")),
            entry(
                "t1",
                Some("u1"),
                tool("a", "Bash", json!({"command": "cargo test"})),
            ),
            entry(
                "n1",
                Some("t1"),
                ChatBody::Note {
                    tag: "interrupt".into(),
                    text: String::new(),
                },
            ),
            entry("u2", Some("n1"), user("修好 add")),
            entry(
                "t2",
                Some("u2"),
                tool("b", "Read", json!({"file_path": "calc.py"})),
            ),
            entry("r2", Some("t2"), result("b", "def add")),
        ]));
        assert!(chat.waiting_call().is_none());
        // 回复写进来了：这一组里第一个没结果的
        chat.apply(push(vec![
            entry(
                "t3",
                Some("r2"),
                tool("c", "Edit", json!({"file_path": "calc.py"})),
            ),
            entry(
                "t4",
                Some("t3"),
                tool("d", "Bash", json!({"command": "python calc.py"})),
            ),
        ]));
        assert_eq!(chat.waiting_call().unwrap().id, "c");
    }

    /// 闲着时到的后台任务通知带起新的一轮：确认的调用还没写进记录时，不拿上一轮里没结果的。
    #[test]
    fn 等确认的调用_不越过后台任务通知拿上一轮的() {
        let mut chat = Chat::default();
        chat.apply(push(vec![
            entry("u1", None, user("跑测试")),
            entry(
                "t1",
                Some("u1"),
                tool("a", "Bash", json!({"command": "cargo test"})),
            ),
            entry("d1", Some("t1"), ChatBody::Turn { ms: 10 }),
            entry(
                "n1",
                Some("d1"),
                ChatBody::Note {
                    tag: "task".into(),
                    text: "完成".into(),
                },
            ),
        ]));
        assert!(chat.waiting_call().is_none());
    }

    #[test]
    fn 确认框和记录里的调用对得上才按记录画() {
        let prompt = |head: &[&str], body: &[&str], question: &str| Prompt {
            question: question.into(),
            options: Vec::new(),
            amend: false,
            head: head.iter().map(|s| s.to_string()).collect(),
            body: body.iter().map(|s| s.to_string()).collect(),
        };
        let call = |name: &str, input: Value| Call {
            uuid: String::new(),
            id: "x".into(),
            name: name.into(),
            input,
            at: String::new(),
            result: None,
        };
        let bash = prompt(
            &["Bash command"],
            &["rm -rf 中文目录"],
            "Do you want to proceed?",
        );
        assert!(call_matches(
            &call("Bash", json!({"command": "rm -rf 中文目录"})),
            &bash
        ));
        assert!(!call_matches(
            &call("Bash", json!({"command": "ls"})),
            &bash
        ));
        // 子任务里要权限：记录里没结果的是 Agent 调用
        assert!(!call_matches(
            &call("Agent", json!({"description": "查"})),
            &bash
        ));
        let edit = prompt(
            &["Edit file"],
            &[],
            "Do you want to make this edit to a.rs?",
        );
        assert!(call_matches(
            &call("Edit", json!({"file_path": "C:\\w\\a.rs"})),
            &edit
        ));
        assert!(!call_matches(
            &call("Edit", json!({"file_path": "b.rs"})),
            &edit
        ));
    }

    #[test]
    fn 压缩后重写的回复只显示一次() {
        let mut chat = Chat::default();
        chat.apply(push(vec![
            entry("u1", None, user("开始")),
            entry("a2", Some("u1"), text("二")),
            entry("a2~2", Some("a2"), text("二")),
            entry("a4", Some("a2~2"), text("四")),
        ]));
        assert_eq!(kinds(&chat), ["user", "text", "text"]);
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
            at: String::new(),
            result: None,
        };
        let hunks = edit_hunks(&waiting).unwrap();
        assert_eq!(hunks[0].lines, ["-x", "-y", "+z"]);
        assert_eq!(counts(&hunks), (1, 2));
        // 做完了用记下的 structuredPatch
        let done = Call {
            result: Some(Outcome {
                uuid: "r".into(),
                at: String::new(),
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
            at: String::new(),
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
            at: "2026-11-29T13:47:00.000Z".into(),
            result: Some(Outcome {
                uuid: "r".into(),
                at: "2026-11-29T13:47:02.450Z".into(),
                error: false,
                text: "a.rs".into(),
                images: Vec::new(),
                detail: json!({"stdout": "a.rs\n", "stderr": "", "interrupted": false}),
                decision: None,
            }),
        };
        assert_eq!(command_output(&call), "a.rs");
        assert_eq!(call.took(), Some(2450));
        assert_eq!(model_label("claude-haiku-5-5"), "Haiku 5.5");
        assert_eq!(model_label("claude-opus-5-5-20261101"), "Opus 5.5");
        assert_eq!(model_label("claude-fable-5-2"), "Fable 5.2");
        assert_eq!(model_label("gpt-6"), "gpt-6");
        assert_eq!(duration_label(6201), "6.2 秒");
        assert_eq!(duration_label(42_000), "42 秒");
        assert_eq!(duration_label(65_000), "1 分 05 秒");
    }

    fn stamped(entry: ChatEntry, at: &str) -> ChatEntry {
        ChatEntry {
            at: at.into(),
            ..entry
        }
    }

    fn turns(chat: &Chat, live: bool) -> Vec<Turn> {
        blocks(&chat.items(), live)
            .into_iter()
            .filter_map(|block| match block {
                Block::Turn(turn) => Some(turn),
                Block::Plain(_) => None,
            })
            .collect()
    }

    #[test]
    fn 一轮分成过程和回答_进行中的不分() {
        let all = vec![
            entry("u1", None, user("看看")),
            entry(
                "t1",
                Some("u1"),
                tool("a", "Read", json!({"file_path": "a.rs"})),
            ),
            entry("r1", Some("t1"), result("a", "1")),
            entry("x1", Some("r1"), text("先跑一下测试")),
            entry(
                "t2",
                Some("x1"),
                tool("b", "Bash", json!({"command": "cargo test"})),
            ),
            entry("r2", Some("t2"), result("b", "ok")),
            entry("x2", Some("r2"), text("都过了")),
            entry("d1", Some("x2"), ChatBody::Turn { ms: 72_000 }),
        ];
        let mut chat = Chat::default();
        chat.apply(push(all.clone()));
        let items = chat.items();
        // 行：用户、读取、文字、命令、文字、用时
        assert_eq!(
            blocks(&items, false),
            [Block::Turn(Turn {
                head: Some(0),
                steps: vec![1, 2, 3],
                answer: vec![4],
                end: End::Done(Some(72_000)),
            })]
        );
        assert_eq!(step_count(&items, &[1, 2, 3]), 2);
        // 还在干活（用时还没写下）：过程摊开，最后那段话还不是回答
        let mut running = Chat::default();
        running.apply(push(all[..7].to_vec()));
        let turns = turns(&running, true);
        assert_eq!(turns[0].end, End::Running);
        assert_eq!(turns[0].steps, [1, 2, 3, 4]);
        assert!(turns[0].answer.is_empty());
    }

    #[test]
    fn 拒绝_打断_没记用时的按时间算() {
        let rejected = ChatBody::Result {
            id: "b".into(),
            error: true,
            text: "The user doesn't want to proceed with this tool use.".into(),
            images: Vec::new(),
            detail: Value::Null,
            decision: None,
        };
        let interrupt = || ChatBody::Note {
            tag: "interrupt".into(),
            text: String::new(),
        };
        let mut chat = Chat::default();
        chat.apply(push(vec![
            stamped(
                entry("u1", None, user("推上去")),
                "2026-11-29T13:47:00.000Z",
            ),
            stamped(
                entry(
                    "t1",
                    Some("u1"),
                    tool("b", "Bash", json!({"command": "git push"})),
                ),
                "2026-11-29T13:47:05.000Z",
            ),
            stamped(
                entry("r1", Some("t1"), rejected),
                "2026-11-29T13:47:09.000Z",
            ),
            entry("i1", Some("r1"), interrupt()),
            stamped(
                entry("u2", Some("i1"), user("先别推")),
                "2026-11-29T13:48:00.000Z",
            ),
            stamped(
                entry("x1", Some("u2"), text("好")),
                "2026-11-29T13:48:03.500Z",
            ),
            entry("i2", Some("x1"), interrupt()),
            stamped(
                entry("u3", Some("i2"), user("看看日志")),
                "2026-11-29T13:49:00.000Z",
            ),
            stamped(
                entry("x2", Some("u3"), text("我先看一下")),
                "2026-11-29T13:49:02.000Z",
            ),
            // 干活时又发了一句（中途吸收的消息）：前一段按结束了的画，用时按时间算
            stamped(
                entry("u4", Some("x2"), user("顺便看下配置")),
                "2026-11-29T13:49:10.000Z",
            ),
            stamped(
                entry("x3", Some("u4"), text("好的")),
                "2026-11-29T13:49:12.000Z",
            ),
        ]));
        let turns = turns(&chat, true);
        let ends: Vec<End> = turns.iter().map(|turn| turn.end).collect();
        assert_eq!(
            ends,
            [
                End::Rejected,
                End::Interrupted,
                End::Done(Some(2_000)),
                End::Running
            ]
        );
        // 打断以前说的话是回答
        assert!(turns[1].steps.is_empty());
        assert_eq!(turns[1].answer.len(), 1);
    }

    #[test]
    fn 命令_压缩_回顾不折进过程() {
        let note = |tag: &str, text: &str| ChatBody::Note {
            tag: tag.into(),
            text: text.into(),
        };
        let mut chat = Chat::default();
        chat.apply(push(vec![
            entry(
                "c1",
                None,
                ChatBody::Command {
                    name: "/compact".into(),
                    args: String::new(),
                },
            ),
            entry("b1", Some("c1"), note("compact", "")),
            entry("s1", Some("b1"), note("compact", "摘要")),
            entry("u1", Some("s1"), user("接着做")),
            entry(
                "t1",
                Some("u1"),
                tool("a", "Bash", json!({"command": "ls"})),
            ),
            // 一轮中间自动压缩了：前后分成两段
            entry("b2", Some("t1"), note("compact", "")),
            entry("x1", Some("b2"), text("做完了")),
            entry("d1", Some("x1"), ChatBody::Turn { ms: 5_000 }),
            entry("p1", Some("d1"), note("recap", "回顾")),
        ]));
        let items = chat.items();
        let shape: Vec<String> = blocks(&items, false)
            .iter()
            .map(|block| match block {
                Block::Plain(at) => format!("plain:{}", items[*at].row.kind()),
                Block::Turn(turn) => format!(
                    "turn:{:?}:{}+{}",
                    turn.head.map(|head| items[head].row.kind()),
                    turn.steps.len(),
                    turn.answer.len()
                ),
            })
            .collect();
        assert_eq!(
            shape,
            [
                "turn:Some(\"command\"):0+0",
                "plain:note",
                "turn:Some(\"user\"):1+0",
                "plain:note",
                "turn:None:0+1",
                "plain:note"
            ]
        );
    }

    #[test]
    fn 后台任务的通知在一轮中间是过程里的一步() {
        let task = |text: &str| ChatBody::Note {
            tag: "task".into(),
            text: text.into(),
        };
        let mut chat = Chat::default();
        chat.apply(push(vec![
            entry("u1", None, user("跑一下测试")),
            entry(
                "t1",
                Some("u1"),
                tool("a", "Bash", json!({"command": "cargo test"})),
            ),
            entry("n1", Some("t1"), task("构建完成")),
            entry("x1", Some("n1"), text("测试过了")),
            entry("d1", Some("x1"), ChatBody::Turn { ms: 9_000 }),
            // 闲着时到的通知：带起一轮
            entry("n2", Some("d1"), task("测试完成")),
            entry("x2", Some("n2"), text("看了结果")),
            entry("d2", Some("x2"), ChatBody::Turn { ms: 2_000 }),
        ]));
        // 行：用户、命令、通知、文字、用时、通知、文字、用时
        let turns = turns(&chat, false);
        assert_eq!(turns.len(), 2);
        assert_eq!((turns[0].head, &turns[0].steps[..]), (Some(0), &[1, 2][..]));
        assert_eq!(turns[0].answer, [3]);
        assert_eq!(turns[1].head, Some(5));
    }

    #[test]
    fn 进行中只露最新一步_一轮的改动按文件合起来() {
        let patched = |id: &str, lines: &[&str]| ChatBody::Result {
            id: id.into(),
            error: false,
            text: "ok".into(),
            images: Vec::new(),
            detail: json!({"structuredPatch": [{"oldStart": 1, "newStart": 1, "lines": lines}]}),
            decision: None,
        };
        let edit = |id: &str, file: &str| tool(id, "Edit", json!({"file_path": file}));
        let mut chat = Chat::default();
        chat.apply(push(vec![
            entry("u1", None, user("改一下")),
            entry(
                "t1",
                Some("u1"),
                tool("a", "Read", json!({"file_path": "a.rs"})),
            ),
            entry("r1", Some("t1"), result("a", "1")),
            entry("e1", Some("r1"), edit("b", "a.rs")),
            entry("r2", Some("e1"), patched("b", &["-x", "+y"])),
            entry("e2", Some("r2"), edit("c", "b.rs")),
            entry("r3", Some("e2"), patched("c", &["+z"])),
            entry("x1", Some("r3"), text("再改一处")),
            entry("e3", Some("x1"), edit("d", "a.rs")),
            entry("r4", Some("e3"), patched("d", &[" k", "+w"])),
            entry(
                "t2",
                Some("r4"),
                tool("e", "Bash", json!({"command": "cargo test"})),
            ),
        ]));
        let items = chat.items();
        assert_eq!(
            kinds(&chat),
            ["user", "reads", "edits", "text", "edits", "tool"]
        );
        let Block::Turn(turn) = &blocks(&items, true)[0] else {
            panic!("不是一轮");
        };
        assert_eq!(
            live_steps(&items, &turn.steps),
            [Live::Run(vec![1, 2]), Live::One(3), Live::Run(vec![4, 5])]
        );
        let summary: Vec<(String, usize, usize, usize)> = changes(&items, &turn.steps)
            .into_iter()
            .map(|change| {
                (
                    change.path,
                    change.hunks.len(),
                    change.added,
                    change.removed,
                )
            })
            .collect();
        assert_eq!(
            summary,
            [("a.rs".to_string(), 2, 2, 1), ("b.rs".to_string(), 1, 1, 0)]
        );
    }

    #[test]
    fn 记录里的时间() {
        let a = parse_at("2026-11-29T13:47:00.000Z").unwrap();
        assert_eq!(parse_at("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_at("2026-11-29T13:48:12.5Z").unwrap() - a, 72_500);
        assert_eq!(parse_at("2026-11-29T21:47:00+08:00"), Some(a));
        assert_eq!(
            parse_at("2026-12-01T00:00:00Z").unwrap()
                - parse_at("2026-11-30T23:59:59.999Z").unwrap(),
            1
        );
        assert_eq!(
            parse_at("2024-03-01T00:00:00Z").unwrap() - parse_at("2024-02-28T00:00:00Z").unwrap(),
            2 * 86_400_000
        );
        assert!(parse_at("").is_none());
        assert!(parse_at("yesterday").is_none());
    }
}
