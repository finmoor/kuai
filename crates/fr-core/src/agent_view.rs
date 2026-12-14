//! 对话页的排法（照 T3 Code 的 `MessagesTimeline.logic.ts`），电脑版、手机版共用：会话的条目（[`Item`]）
//! 分成一轮轮，过程里每一步怎么写（[`Line`]）。
//!
//! - 用户的一句话带起一轮；干活时插的话也另起一轮，前一段按结束了的画。
//! - 结束了的一轮：过程（工具、中间的话、思考）折成一行「用时 …」，下面是计划、最后的回答和这一轮
//!   改了的文件。进行中的一轮：过程照常列出，连着的几次工具调用只露最新的一步。
//! - 连着的几次读取、搜索合成一行，连着的几次改文件合成一行。
//! - 一轮外的提示、出错单独一行。

use std::hash::{DefaultHasher, Hash, Hasher};

use crate::agent::{
    Agent, Ask, AskKind, Body, ChoiceKind, EditOp, Fail, Hunk, Item, ItemStatus, Model, Retry,
    SILENT_AFTER, TIER_STANDARD, Tier, TodoState, ToolClass, TurnEnd,
};
use crate::i18n::{tr, tr_key, trc};
use crate::tf;

/// 过程里的一行：一条，或者连着的几条读取、改文件合成一行（值是条目在 `items` 里的位置）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    One(usize),
    Reads(Vec<usize>),
    Edits(Vec<usize>),
}

impl Step {
    pub fn items(&self) -> &[usize] {
        match self {
            Step::One(at) => std::slice::from_ref(at),
            Step::Reads(list) | Step::Edits(list) => list,
        }
    }

    pub fn first(&self) -> usize {
        self.items()[0]
    }

    /// 是工具调用：进行中的一轮里连着的几行合成一段。
    pub fn is_tool(&self, items: &[Item]) -> bool {
        match self {
            Step::One(at) => is_tool(&items[*at]),
            Step::Reads(_) | Step::Edits(_) => true,
        }
    }
}

/// 一轮怎么结束的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum End {
    Running,
    /// 做完了，用了多久（毫秒）
    Done(u64),
    Stopped(u64),
    Failed(u64),
    /// 没写怎么结束的：后面又说了话（干活时插话），或者程序退出了
    Open,
}

impl End {
    fn of(outcome: TurnEnd, ms: u64) -> End {
        match outcome {
            TurnEnd::Done | TurnEnd::Other => End::Done(ms),
            TurnEnd::Stopped => End::Stopped(ms),
            TurnEnd::Failed => End::Failed(ms),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    /// 带起它的那句话
    pub head: Option<usize>,
    pub steps: Vec<Step>,
    /// 结束了的一轮里提出的计划：不折起来
    pub plans: Vec<usize>,
    /// 最后的回答、出错（结束了的一轮才分）
    pub answer: Vec<usize>,
    pub end: End,
}

impl Turn {
    /// 这一轮的第一条（折叠行、改动这些现算的行的 key 从它来）。
    pub fn first(&self) -> Option<usize> {
        self.head
            .or_else(|| self.steps.first().map(Step::first))
            .or_else(|| self.plans.first().copied())
            .or_else(|| self.answer.first().copied())
    }

    /// 过程里调用了几次工具。
    pub fn tools(&self, items: &[Item]) -> usize {
        self.steps
            .iter()
            .flat_map(Step::items)
            .filter(|&&at| is_tool(&items[at]))
            .count()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    /// 一轮外的一条：提示、出错
    Plain(usize),
    Turn(Turn),
}

/// 工具调用：命令、改文件、读取搜索、别的工具、待办。
pub fn is_tool(item: &Item) -> bool {
    matches!(
        item.body,
        Body::Command { .. } | Body::Edit { .. } | Body::Tool { .. } | Body::Todo { .. }
    )
}

/// 读取、搜索这类：连着的合成一行。
pub fn is_read(item: &Item) -> bool {
    matches!(
        &item.body,
        Body::Tool { class, .. } if matches!(
            class,
            ToolClass::Read | ToolClass::List | ToolClass::Search | ToolClass::Web | ToolClass::Fetch
        )
    )
}

fn is_edit(item: &Item) -> bool {
    matches!(item.body, Body::Edit { .. })
}

/// 结束了的一轮里，排在最后的这些算回答。
fn answer_like(item: &Item) -> bool {
    matches!(item.body, Body::Assistant { .. } | Body::Error { .. })
}

/// 不画的：还没有字的回复、思考（逐字输出刚开始，或者程序不给思考的内容），不认得的。
fn hidden(item: &Item) -> bool {
    match &item.body {
        Body::Assistant { text } | Body::Reasoning { text } => text.trim().is_empty(),
        Body::Notice { text, .. } => text.trim().is_empty(),
        Body::Unknown => true,
        _ => false,
    }
}

/// 把条目分成一块块。`live`：程序正在干活（最后一轮还没结束，不分回答）。
pub fn blocks(items: &[Item], live: bool) -> Vec<Block> {
    #[derive(Default)]
    struct Open {
        head: Option<usize>,
        body: Vec<usize>,
    }
    let close = |open: Option<Open>, end: End, out: &mut Vec<Block>| {
        let Some(open) = open else {
            return;
        };
        if end == End::Running {
            out.push(Block::Turn(Turn {
                head: open.head,
                steps: group(items, &open.body),
                plans: Vec::new(),
                answer: Vec::new(),
                end,
            }));
            return;
        }
        let split = open
            .body
            .iter()
            .rposition(|&at| !answer_like(&items[at]))
            .map_or(0, |at| at + 1);
        let (process, answer) = open.body.split_at(split);
        let (plans, process): (Vec<usize>, Vec<usize>) = process
            .iter()
            .partition(|&&at| matches!(items[at].body, Body::Plan { .. }));
        out.push(Block::Turn(Turn {
            head: open.head,
            steps: group(items, &process),
            plans,
            answer: answer.to_vec(),
            end,
        }));
    };
    let mut out = Vec::new();
    let mut open: Option<Open> = None;
    for (at, item) in items.iter().enumerate() {
        match &item.body {
            Body::User { .. } => {
                close(open.take(), End::Open, &mut out);
                open = Some(Open {
                    head: Some(at),
                    ..Open::default()
                });
            }
            Body::Turn { ms, outcome } => {
                close(open.take(), End::of(*outcome, *ms), &mut out);
            }
            _ if hidden(item) => {}
            // 提示、出错：在一轮里就算这一轮的，不在就单独一行
            Body::Notice { .. } | Body::Error { .. } => match open.as_mut() {
                Some(turn) => turn.body.push(at),
                None => out.push(Block::Plain(at)),
            },
            _ => open.get_or_insert_with(Open::default).body.push(at),
        }
    }
    let end = match live {
        true => End::Running,
        false => End::Open,
    };
    close(open.take(), end, &mut out);
    out
}

/// 过程里的条目合成一行行：连着的读取、搜索一行，连着的改文件一行。
pub fn group(items: &[Item], body: &[usize]) -> Vec<Step> {
    let mut out: Vec<Step> = Vec::new();
    for &at in body {
        let item = &items[at];
        match out.last_mut() {
            Some(Step::Reads(list)) if is_read(item) => list.push(at),
            Some(Step::Edits(list)) if is_edit(item) => list.push(at),
            _ if is_read(item) => out.push(Step::Reads(vec![at])),
            _ if is_edit(item) => out.push(Step::Edits(vec![at])),
            _ => out.push(Step::One(at)),
        }
    }
    out
}

/// 进行中的一轮里的一行：照常一行，或者连着的几次工具调用合成一段（值是 `steps` 里的位置）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Live {
    One(usize),
    Run(Vec<usize>),
}

pub fn live(items: &[Item], steps: &[Step]) -> Vec<Live> {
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
    for (at, step) in steps.iter().enumerate() {
        match step.is_tool(items) {
            true => run.push(at),
            false => {
                flush(&mut run, &mut out);
                out.push(Live::One(at));
            }
        }
    }
    flush(&mut run, &mut out);
    out
}

/// 一轮里改了的一个文件：这一轮里改它的几次的对比连在一起。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    pub op: EditOp,
    pub hunks: Vec<Hunk>,
    pub added: u32,
    pub removed: u32,
}

/// 改成了的改文件条目（出错、拒绝的不算）。
fn done_edits<'a>(items: &'a [Item], steps: &'a [Step]) -> impl Iterator<Item = &'a Item> {
    steps
        .iter()
        .flat_map(Step::items)
        .map(|&at| &items[at])
        .filter(|item| is_edit(item) && item.status == ItemStatus::Done)
}

/// 这一轮有没有改成了的文件（排列表时每次都要问，不拼对比）。
pub fn has_changes(items: &[Item], steps: &[Step]) -> bool {
    done_edits(items, steps)
        .any(|item| matches!(&item.body, Body::Edit { files, .. } if !files.is_empty()))
}

/// 这一轮改了的文件，按头一次改它的先后。
pub fn changes(items: &[Item], steps: &[Step]) -> Vec<FileChange> {
    let mut out: Vec<FileChange> = Vec::new();
    for item in done_edits(items, steps) {
        let Body::Edit { files, .. } = &item.body else {
            continue;
        };
        for file in files {
            match out.iter_mut().find(|change| change.path == file.path) {
                Some(change) => {
                    change.hunks.extend(file.hunks.iter().cloned());
                    change.added += file.added;
                    change.removed += file.removed;
                }
                None => out.push(FileChange {
                    path: file.path.clone(),
                    op: file.op,
                    hunks: file.hunks.clone(),
                    added: file.added,
                    removed: file.removed,
                }),
            }
        }
    }
    out
}

/// 一条的指纹：内容变了、高度可能跟着变的才算进来（列表按它决定要不要重新量这一行）。
pub fn sig(item: &Item) -> u64 {
    let mut h = DefaultHasher::new();
    (&item.id, item.status, item.end.is_some()).hash(&mut h);
    match &item.body {
        Body::User { text, images } => (0u8, text.len(), images.len()).hash(&mut h),
        Body::Assistant { text } | Body::Reasoning { text } => (1u8, text.len()).hash(&mut h),
        Body::Command {
            command,
            detail,
            output,
            exit,
            ..
        } => (2u8, command.len(), detail.len(), output.len(), exit).hash(&mut h),
        Body::Edit { files, output } => {
            (3u8, files.len(), output.len()).hash(&mut h);
            for file in files {
                (&file.path, file.added, file.removed, file.hunks.len()).hash(&mut h);
            }
        }
        Body::Tool {
            target,
            detail,
            input,
            output,
            ..
        } => (4u8, target.len(), detail.len(), input.len(), output.len()).hash(&mut h),
        Body::Todo { todos } => {
            5u8.hash(&mut h);
            for todo in todos {
                (todo.text.len(), todo.state).hash(&mut h);
            }
        }
        Body::Plan { text } => (6u8, text.len()).hash(&mut h),
        Body::Error {
            text,
            fail,
            retries,
            limit,
            resets,
        } => (10u8, text.len(), fail, retries, limit, resets).hash(&mut h),
        Body::Notice { text, warn } => (7u8, text.len(), warn).hash(&mut h),
        Body::Turn { ms, outcome } => (8u8, ms, outcome).hash(&mut h),
        Body::Unknown => 9u8.hash(&mut h),
    }
    h.finish()
}

/// 结束了的一轮折起来的那一行：「用时 1 分 12 秒」「已停止」「失败 · 12 秒」（不到一秒的只写「失败」）；
/// 没写怎么结束的写几步。
pub fn fold_label(end: End, tools: usize) -> String {
    match end {
        End::Done(ms) => tf!("用时 {time}", time = duration_label(ms)),
        End::Stopped(_) => tr("已停止").to_string(),
        End::Failed(0..1000) => tr("失败").to_string(),
        End::Failed(ms) => tf!("失败 · {time}", time = duration_label(ms)),
        End::Running | End::Open => match tools {
            0 => String::new(),
            n => tf!("{n} 步", n = n.to_string()),
        },
    }
}

/// 用时：「6.2 秒」「42 秒」「1 分 05 秒」（十秒以上和任务页的写法一样）。
pub fn duration_label(ms: u64) -> String {
    match ms / 1000 {
        secs @ 0..10 => tf!("{s} 秒", s = format!("{}.{}", secs, ms % 1000 / 100)),
        secs => crate::task_text::duration(secs),
    }
}

/// 路径在工作目录下面的只写相对的。
pub fn short_path(path: &str, cwd: &str) -> String {
    let cwd = cwd.trim_end_matches(['/', '\\']);
    // 两种斜杠算一样（程序报 `C:\a\b`，仓库写成 `C:/a/b`），不分大小写
    let norm = |byte: u8| match byte {
        b'\\' => b'/',
        byte => byte.to_ascii_lowercase(),
    };
    let same = |a: &str, b: &str| a.bytes().map(norm).eq(b.bytes().map(norm));
    // get 按字符边界取，路径里有多字节字符时不 panic
    if !cwd.is_empty()
        && let (Some(head), Some(rest)) = (path.get(..cwd.len()), path.get(cwd.len()..))
        && same(head, cwd)
        && rest.starts_with(['/', '\\'])
    {
        return rest[1..].to_string();
    }
    path.to_string()
}

/// 模型的名字：「claude-opus-5-5」→「Opus 5.5」；认不出的原样（能力里有名字的先用那个）。
pub fn model_label(model: &str) -> String {
    // 后面带的上下文档位（`[1m]`）不写
    let base = match model.split_once('[') {
        Some((base, _)) if model.ends_with(']') => base,
        _ => model,
    };
    let Some(rest) = base.strip_prefix("claude-") else {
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

/// token 数写短：「980」「43k」「1.2M」。
pub fn tokens_label(n: u64) -> String {
    match n {
        0..1000 => n.to_string(),
        1000..1_000_000 => format!("{}k", (n + 500) / 1000),
        _ => format!("{:.1}M", n as f64 / 1_000_000.),
    }
}

// ---------- 出错、重试、压缩、未响应、用量上限的说法（电脑版、手机版共用） ----------

/// 出错原因的说法：「服务器过载」；认不出的是空的。
pub fn fail_label(fail: Fail) -> &'static str {
    match fail {
        Fail::Overloaded => tr("服务器过载"),
        Fail::RateLimited => tr("请求过于频繁"),
        Fail::Server => tr("服务器出错"),
        Fail::Network => tr("网络连接中断"),
        Fail::Auth => tr("登录已失效"),
        Fail::ContextFull => tr("上下文已满"),
        Fail::Limit => tr("已达到用量上限"),
        Fail::Compaction => tr("压缩对话失败"),
        Fail::Refused => tr("请求被拒绝"),
        Fail::Execution => tr("执行失败"),
        Fail::Other => "",
    }
}

/// 在终端里重新登录：命令行程序的名字、命令；没有（经 ACP 登录的）是 None。
fn login_command(agent: Agent) -> Option<(&'static str, &'static str)> {
    match agent {
        Agent::Claude => Some(("Claude Code", "claude auth login")),
        Agent::Codex => Some(("Codex", "codex login")),
        Agent::OpenCode => Some(("OpenCode", "opencode auth login")),
        Agent::Agy | Agent::Acp => None,
    }
}

/// 出错那一条第二行的原话：`API Error: 529 {"type":"error","error":{…,"message":"Overloaded"}}`
/// 只写状态码和说明（「API Error: 529 Overloaded」），别的照原话。
pub fn error_detail(text: &str) -> String {
    let short = || {
        let rest = text.trim().strip_prefix("API Error: ")?;
        let (status, json) = rest.split_once(' ')?;
        let json = json.trim_start();
        if status.len() != 3
            || !status.bytes().all(|b| b.is_ascii_digit())
            || !json.starts_with('{')
        {
            return None;
        }
        // 后面可能还跟着别的字：只读第一个 JSON
        let value = serde_json::Deserializer::from_str(json)
            .into_iter::<serde_json::Value>()
            .next()?
            .ok()?;
        let error = value.get("error").unwrap_or(&value);
        let said = |key: &str| error.get(key).and_then(|v| v.as_str()).map(str::trim);
        let what = said("message")
            .filter(|s| !s.is_empty())
            .or_else(|| said("type").filter(|s| !s.is_empty()))?;
        Some(format!("API Error: {status} {what}"))
    };
    short().unwrap_or_else(|| text.to_string())
}

/// 出错那一条的第一行（原因）；没归类的、用量上限（见 [`limit_reached`]）是 None：照原话显示。
/// `program` 是界面上的程序名（[`crate::agent::Info::label`]）。
pub fn error_title(body: &Body, agent: Agent, program: &str) -> Option<String> {
    let Body::Error {
        text,
        fail,
        retries,
        ..
    } = body
    else {
        return None;
    };
    Some(match *fail {
        Fail::Other | Fail::Limit => return None,
        fail if fail.transient() => {
            let head = tf!("请求失败：{reason}", reason = fail_label(fail));
            match retries {
                0 => head,
                n => tf!("{head} · 已重试 {n} 次", head, n = n.to_string()),
            }
        }
        Fail::ContextFull => tf!("请求失败：{reason}", reason = fail_label(Fail::ContextFull)),
        Fail::Auth => match login_command(agent) {
            Some((program, command)) => tf!(
                "{program} 登录已失效。请在终端中运行 {command}。",
                program,
                command
            ),
            None => tf!("{program} 登录已失效，请重新登录。", program),
        },
        Fail::Compaction if text.to_lowercase().contains("too long") => {
            tr("压缩对话失败：对话过长").to_string()
        }
        fail => fail_label(fail).to_string(),
    })
}

/// 出错那一条能做的（按钮）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remedy {
    /// 重新发送这一轮的话（`chat.retry`）
    Retry,
    /// 压缩对话（`chat.compact`）
    Compact,
}

/// 出错那一条给什么按钮：请求失败、执行失败的重试，上下文满了的压缩（程序能压缩的才给）。
pub fn remedy(body: &Body, agent: Agent) -> Option<Remedy> {
    let Body::Error { fail, .. } = body else {
        return None;
    };
    match fail {
        fail if fail.transient() => Some(Remedy::Retry),
        Fail::Execution => Some(Remedy::Retry),
        Fail::ContextFull if can_compact(agent) => Some(Remedy::Compact),
        _ => None,
    }
}

/// 程序能不能由 Kuai 叫它压缩对话（ACP 没有通用的压缩命令）。
pub fn can_compact(agent: Agent) -> bool {
    matches!(agent, Agent::Claude | Agent::Codex | Agent::OpenCode)
}

/// 到了哪一项用量上限：「已达到 5 小时用量上限」。`limit` 是 [`crate::agent::Limit::name`] 的编号。
pub fn limit_reached(limit: &str) -> &'static str {
    match limit {
        "5h" => tr("已达到 5 小时用量上限"),
        "7d" => tr("已达到本周用量上限"),
        "7d_opus" => tr("已达到 Opus 本周用量上限"),
        "7d_sonnet" => tr("已达到 Sonnet 本周用量上限"),
        "overage" => tr("已达到额外用量上限"),
        _ => tr("已达到用量上限"),
    }
}

/// 用量上限那一行：哪一项，什么时候自动继续或重置。`resume`：到这个时刻（秒）自动继续（在等）；
/// `resets`：那一项什么时候重置；`auto`：设置里开着自动继续。`time` 把秒写成「19:00」。
pub fn limit_line(
    limit: &str,
    resets: Option<u64>,
    resume: Option<u64>,
    auto: bool,
    time: impl Fn(u64) -> String,
) -> String {
    let head = limit_reached(limit);
    match (resume, resets) {
        (Some(at), _) => tf!("{head} · {time} 自动继续", head, time = time(at)),
        (None, Some(at)) => tf!("{head} · {time} 重置", head, time = time(at)),
        (None, None) if auto => tf!("{head} · 重置时间未知，不自动继续", head),
        (None, None) => head.to_string(),
    }
}

/// 在重试的那一行：「服务器过载，8 秒后重试（2/10）」「网络连接中断，正在重试（3/5）」。`now` 是
/// 主机上现在的时刻（毫秒）。
pub fn retry_line(retry: &Retry, now: u64) -> String {
    let reason = match fail_label(retry.fail) {
        "" => tr("请求失败"),
        reason => reason,
    };
    let count = match retry.max {
        0 => tf!("第 {n} 次", n = retry.attempt.to_string()),
        max => format!("{}/{max}", retry.attempt),
    };
    match retry.at.map(|at| at.saturating_sub(now).div_ceil(1000)) {
        Some(secs) if secs > 0 => tf!(
            "{reason}，{n} 秒后重试（{count}）",
            reason,
            n = secs.to_string(),
            count
        ),
        _ => tf!("{reason}，正在重试（{count}）", reason, count),
    }
}

/// 重试成功以后留在过程里的一行：「服务器过载，重试 2 次」。
pub fn retried_note(fail: Fail, times: u32) -> String {
    let reason = match fail_label(fail) {
        "" => tr("请求失败"),
        reason => reason,
    };
    tf!("{reason}，重试 {n} 次", reason, n = times.to_string())
}

/// 压缩完了的提示：「对话已压缩 · 上下文 412k → 19k」；不知道大小的只写前一半。
pub fn compacted_note(before: Option<u64>, after: Option<u64>) -> String {
    match (before, after) {
        (Some(before), Some(after)) => tf!(
            "对话已压缩 · 上下文 {before} → {after}",
            before = tokens_label(before),
            after = tokens_label(after)
        ),
        _ => tr("对话已压缩").to_string(),
    }
}

/// 未响应了几分钟：「3 分钟未响应」。`since` 是最后一次输出的时刻（毫秒）。
pub fn silent_line(since: u64, now: u64) -> String {
    let minutes = (now.saturating_sub(since) / 60_000).max(SILENT_AFTER / 60_000);
    tf!("{n} 分钟未响应", n = minutes.to_string())
}

/// 闲置了多久：「45 分钟」「3 小时 12 分」「2 天 3 小时」。
pub fn idle_label(minutes: u64) -> String {
    let (days, hours, mins) = (minutes / 1440, minutes % 1440 / 60, minutes % 60);
    match (days, hours, mins) {
        (0, 0, m) => tf!("{m} 分钟", m = m.to_string()),
        (0, h, 0) => tf!("{h} 小时", h = h.to_string()),
        (0, h, m) => tf!("{h} 小时 {m} 分", h = h.to_string(), m = m.to_string()),
        (d, 0, _) => tf!("{d} 天", d = d.to_string()),
        (d, h, _) => tf!("{d} 天 {h} 小时", d = d.to_string(), h = h.to_string()),
    }
}

/// 恢复长对话前问压不压缩的那张卡片的第二行：「已闲置 3 小时 12 分 · 上下文 412k」。
pub fn compact_ask_detail(idle: u64, tokens: u64) -> String {
    let span = idle_label(idle);
    match tokens {
        0 => tf!("已闲置 {span}", span),
        n => tf!(
            "已闲置 {span} · 上下文 {tokens}",
            span,
            tokens = tokens_label(n)
        ),
    }
}

/// 一步前面的图标（各端换成自己的图标）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    FileText,
    Search,
    FolderSearch,
    Globe,
    Wrench,
    FilePlus,
    FileMinus,
    ArrowRightLeft,
    Pencil,
    Terminal,
    ListTodo,
    Brain,
    Bot,
    Plug,
    ShieldAlert,
    Circle,
}

/// 过程里一步的一行：图标、做的事、对着什么，右边是加减了几行、小字、牌子。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub icon: Glyph,
    /// 正在跑：图标换成转圈
    pub busy: bool,
    /// 在等确认：图标和字用提醒的颜色
    pub waiting: bool,
    pub verb: String,
    pub target: String,
    /// 对着的是路径、命令：等宽字
    pub mono: bool,
    /// 对着的是路径：放不下时省略开头，露出文件名
    pub path: bool,
    pub added: u32,
    pub removed: u32,
    /// 右边的小字：读了几行、用时、几步
    pub note: String,
    /// 拒绝了、出错了
    pub chip: Option<String>,
}

impl Line {
    pub fn new(icon: Glyph, verb: impl Into<String>, target: impl Into<String>) -> Self {
        Line {
            icon,
            busy: false,
            waiting: false,
            verb: verb.into(),
            target: target.into(),
            mono: true,
            path: false,
            added: 0,
            removed: 0,
            note: String::new(),
            chip: None,
        }
    }
}

/// `mcp__server__tool` 写成 `server · tool`。
pub fn tool_name(name: &str) -> String {
    match name.strip_prefix("mcp__") {
        Some(rest) => rest.replacen("__", " · ", 1),
        None => name.to_string(),
    }
}

/// 读取、搜索这类工具：图标、做的事。
pub fn read_verb(class: ToolClass, name: &str) -> (Glyph, &'static str) {
    match class {
        ToolClass::Read => (Glyph::FileText, tr("读取")),
        ToolClass::List if matches!(name, "Glob" | "glob") => (Glyph::Search, tr("查找文件")),
        ToolClass::List => (Glyph::FolderSearch, tr("列出")),
        ToolClass::Search => (Glyph::Search, tr("搜索")),
        ToolClass::Web => (Glyph::Globe, tr("搜索网页")),
        ToolClass::Fetch => (Glyph::Globe, tr("打开网页")),
        _ => (Glyph::Wrench, tr("调用")),
    }
}

/// 改文件的一个：图标、做的事。
pub fn edit_verb(op: EditOp) -> (Glyph, &'static str) {
    match op {
        EditOp::Add => (Glyph::FilePlus, tr("新建")),
        EditOp::Delete => (Glyph::FileMinus, tr("删除")),
        EditOp::Move => (Glyph::ArrowRightLeft, tr("移动")),
        EditOp::Update | EditOp::Other => (Glyph::Pencil, tr("修改")),
    }
}

/// 行尾的牌子：拒绝了、出错了、命令的退出码。
pub fn chip_of(item: &Item) -> Option<String> {
    match (item.status, &item.body) {
        (ItemStatus::Declined, _) => Some(tr("已拒绝").to_string()),
        (
            ItemStatus::Failed,
            Body::Command {
                exit: Some(code), ..
            },
        ) => Some(tf!("退出码 {code}", code = code.to_string())),
        (ItemStatus::Failed, _) => Some(tr("失败").to_string()),
        _ => None,
    }
}

/// 一次工具调用的用时（命令行尾）。
pub fn took_note(item: &Item) -> String {
    match item.status {
        ItemStatus::Done => item.took().map(duration_label).unwrap_or_default(),
        _ => String::new(),
    }
}

/// 几次读取、搜索合起来怎么说。
pub fn reads_summary<'a>(items: impl IntoIterator<Item = &'a Item>) -> String {
    let (mut files, mut lists, mut searches, mut web) = (0, 0, 0, 0);
    for item in items {
        match &item.body {
            Body::Tool {
                class: ToolClass::Read,
                ..
            } => files += 1,
            // 按名字找文件（Glob）算搜索，列目录单算
            Body::Tool {
                class: ToolClass::List,
                name,
                ..
            } if !matches!(name.as_str(), "Glob" | "glob") => lists += 1,
            Body::Tool {
                class: ToolClass::Web | ToolClass::Fetch,
                ..
            } => web += 1,
            _ => searches += 1,
        }
    }
    let mut parts: Vec<String> = Vec::new();
    if files > 0 {
        parts.push(tf!("读取 {n} 个文件", n = files.to_string()));
    }
    if lists > 0 {
        parts.push(tf!("列出 {n} 个目录", n = lists.to_string()));
    }
    if searches > 0 {
        parts.push(tf!("搜索 {n} 次", n = searches.to_string()));
    }
    if web > 0 {
        parts.push(tf!("访问网页 {n} 次", n = web.to_string()));
    }
    parts.join(tr("，"))
}

/// 改了的文件：(路径, 新建/修改……, +, −)，同一个文件几次的合起来。
pub fn edited_files(items: &[&Item]) -> Vec<(String, EditOp, u32, u32)> {
    let mut out: Vec<(String, EditOp, u32, u32)> = Vec::new();
    for item in items {
        let Body::Edit { files, .. } = &item.body else {
            continue;
        };
        for file in files {
            match out.iter_mut().find(|(path, ..)| *path == file.path) {
                Some(found) => {
                    found.2 += file.added;
                    found.3 += file.removed;
                }
                None => out.push((file.path.clone(), file.op, file.added, file.removed)),
            }
        }
    }
    out
}

/// 一段里做了什么：「读取 2 个文件，修改 1 个文件，运行 2 条命令」。
pub fn run_summary(items: &[&Item]) -> String {
    let reads: Vec<&Item> = items.iter().copied().filter(|item| is_read(item)).collect();
    let edited = edited_files(items).len();
    let commands = items
        .iter()
        .filter(|item| matches!(item.body, Body::Command { .. }))
        .count();
    let others = items.len()
        - reads.len()
        - commands
        - items
            .iter()
            .filter(|item| matches!(item.body, Body::Edit { .. }))
            .count();
    let mut parts: Vec<String> = Vec::new();
    if !reads.is_empty() {
        parts.push(reads_summary(reads));
    }
    if edited > 0 {
        parts.push(tf!("修改 {n} 个文件", n = edited.to_string()));
    }
    if commands > 0 {
        parts.push(tf!("运行 {n} 条命令", n = commands.to_string()));
    }
    if others > 0 {
        parts.push(tf!("调用工具 {n} 次", n = others.to_string()));
    }
    parts.join(tr("，"))
}

/// 要运行的命令。Codex 把读、搜文件的命令记成工具 `command`（过程里写成读取、搜索），确认时照样当命令说。
pub fn command_of(body: &Body) -> Option<&str> {
    match body {
        Body::Command { command, .. } => Some(command),
        Body::Tool { name, input, .. } if name == "command" && !input.is_empty() => Some(input),
        _ => None,
    }
}

/// 一步的几行写法要的：所有条目、工作目录（路径写成相对的）、在等确认的那一条的编号（没有是空的）。
#[derive(Clone, Copy)]
pub struct Ctx<'a> {
    pub items: &'a [Item],
    pub cwd: &'a str,
    pub asked: &'a str,
}

impl Ctx<'_> {
    /// `list` 里在等确认的那一条。
    pub fn waiting_in(&self, list: &[usize]) -> Option<usize> {
        if self.asked.is_empty() {
            return None;
        }
        list.iter()
            .copied()
            .find(|&at| self.items[at].id == self.asked)
    }

    /// 在等确认的一行：图标和字用提醒的颜色。
    pub fn waiting_line(&self, at: usize) -> Line {
        let item = &self.items[at];
        let target = match &item.body {
            body if let Some(command) = command_of(body) => {
                command.lines().next().unwrap_or_default().to_string()
            }
            Body::Edit { files, .. } => files
                .first()
                .map(|file| short_path(&file.path, self.cwd))
                .unwrap_or_default(),
            Body::Tool { target, .. } => target.clone(),
            _ => String::new(),
        };
        Line {
            waiting: true,
            path: matches!(item.body, Body::Edit { .. }),
            ..Line::new(Glyph::ShieldAlert, tr("等待确认"), target)
        }
    }

    /// 连着的几次读取、搜索：只有一次的写它读了什么，几次的写一句摘要。
    pub fn reads_line(&self, list: &[usize]) -> Line {
        if let Some(at) = self.waiting_in(list) {
            return self.waiting_line(at);
        }
        let items = self.items;
        let busy = list.iter().any(|&at| items[at].running());
        if let [one] = list {
            let item = &items[*one];
            if let Body::Tool {
                class,
                name,
                target,
                detail,
                ..
            } = &item.body
            {
                let (icon, verb) = read_verb(*class, name);
                let path = matches!(class, ToolClass::Read | ToolClass::List);
                let target = match path {
                    true => short_path(target, self.cwd),
                    false => target.clone(),
                };
                return Line {
                    path,
                    busy,
                    chip: chip_of(item),
                    note: detail.clone(),
                    ..Line::new(icon, verb, target)
                };
            }
        }
        Line {
            mono: false,
            busy,
            ..Line::new(
                Glyph::Search,
                "",
                reads_summary(list.iter().map(|&at| &items[at])),
            )
        }
    }

    /// 连着的几次改文件：一个文件的写它，几个的写「修改 N 个文件」。
    pub fn edits_line(&self, list: &[usize]) -> Line {
        if let Some(at) = self.waiting_in(list) {
            return self.waiting_line(at);
        }
        let items: Vec<&Item> = list.iter().map(|&at| &self.items[at]).collect();
        let files = edited_files(&items);
        let (added, removed) = files
            .iter()
            .fold((0, 0), |(a, r), file| (a + file.2, r + file.3));
        let busy = items.iter().any(|item| item.running());
        let chip = items.iter().find_map(|item| chip_of(item));
        match files.as_slice() {
            [(path, op, ..)] => {
                let (icon, verb) = edit_verb(*op);
                Line {
                    added,
                    removed,
                    busy,
                    chip,
                    path: true,
                    ..Line::new(icon, verb, short_path(path, self.cwd))
                }
            }
            _ => Line {
                added,
                removed,
                busy,
                chip,
                mono: false,
                ..Line::new(
                    Glyph::Pencil,
                    "",
                    tf!("修改 {n} 个文件", n = files.len().to_string()),
                )
            },
        }
    }

    /// 一条的那一行（命令、别的工具、待办、思考）：进行中的一段露出最新一步时也用它。
    pub fn item_line(&self, at: usize) -> Line {
        if self.waiting_in(&[at]).is_some() {
            return self.waiting_line(at);
        }
        let item = &self.items[at];
        let busy = item.running();
        let chip = chip_of(item);
        match &item.body {
            Body::Command {
                command,
                background,
                ..
            } => {
                let first = command.lines().next().unwrap_or_default();
                let verb = match (busy, background) {
                    (_, true) => tr("后台运行"),
                    (true, false) => tr("正在运行"),
                    (false, false) => tr("运行"),
                };
                Line {
                    busy,
                    note: took_note(item),
                    chip,
                    ..Line::new(Glyph::Terminal, verb, first)
                }
            }
            Body::Todo { todos } => {
                let done = todos
                    .iter()
                    .filter(|todo| todo.state == TodoState::Done)
                    .count();
                let mut target = format!("{done}/{}", todos.len());
                if let Some(current) = todos.iter().find(|todo| todo.state == TodoState::Active) {
                    target.push_str(" · ");
                    target.push_str(&current.text);
                }
                Line {
                    mono: false,
                    ..Line::new(Glyph::ListTodo, tr("待办"), target)
                }
            }
            Body::Reasoning { .. } => Line {
                mono: false,
                busy,
                ..Line::new(
                    Glyph::Brain,
                    match busy {
                        true => tr("正在思考"),
                        false => tr("思考"),
                    },
                    "",
                )
            },
            Body::Tool {
                class,
                name,
                target,
                ..
            } => {
                let (icon, verb) = match class {
                    ToolClass::Agent => (Glyph::Bot, tr("子任务").to_string()),
                    ToolClass::Mcp => (Glyph::Plug, tool_name(name)),
                    _ => (Glyph::Wrench, tool_name(name)),
                };
                Line {
                    mono: false,
                    busy,
                    chip,
                    note: took_note(item),
                    ..Line::new(icon, verb, target.lines().next().unwrap_or_default())
                }
            }
            Body::Edit { .. } => self.edits_line(&[at]),
            _ => Line::new(Glyph::Circle, "", ""),
        }
    }

    /// 过程里的一步（一条，或者连着的读取、改文件）。
    pub fn step_line(&self, step: &Step) -> Line {
        match step {
            Step::Reads(list) => self.reads_line(list),
            Step::Edits(list) => self.edits_line(list),
            Step::One(at) => self.item_line(*at),
        }
    }

    /// 进行中的一轮里连着的几次工具调用（`steps` 里的位置是 `run`）合成的一行：在等确认的写它；
    /// 正在进行的（`active`）露出最新一步；做完了的写一句摘要。右边加「N 步」。
    pub fn run_line(&self, steps: &[Step], run: &[usize], active: bool) -> Line {
        let picked: Vec<&Step> = run.iter().map(|&at| &steps[at]).collect();
        let all: Vec<usize> = picked
            .iter()
            .flat_map(|step| step.items().to_vec())
            .collect();
        let mut line = match (self.waiting_in(&all), active, picked.last()) {
            (Some(at), ..) => self.waiting_line(at),
            (None, true, Some(step)) => self.step_line(step),
            (None, ..) => {
                let items: Vec<&Item> = all.iter().map(|&at| &self.items[at]).collect();
                Line {
                    mono: false,
                    ..Line::new(Glyph::Search, "", run_summary(&items))
                }
            }
        };
        let count = tf!("{n} 步", n = all.len().to_string());
        line.note = match line.note.is_empty() {
            true => count,
            false => format!("{} · {count}", line.note),
        };
        line
    }
}

/// 确认框里一个选项怎么说（`plan`：批准计划的）。
pub fn choice_label(kind: ChoiceKind, label: &str, plan: bool) -> String {
    let scope = middle_cut(label.trim(), 48);
    match (kind, plan) {
        (ChoiceKind::Session, true) => tr("批准，并自动接受修改").to_string(),
        (ChoiceKind::Allow, _) => tr("批准").to_string(),
        (ChoiceKind::Session, false) if scope.is_empty() => {
            tr("批准，本次会话不再询问").to_string()
        }
        (ChoiceKind::Session, false) => tf!("批准，本次会话不再询问：{scope}", scope),
        (ChoiceKind::Always, _) if scope.is_empty() => tr("批准，以后不再询问").to_string(),
        (ChoiceKind::Always, _) => tf!("批准，以后不再询问：{scope}", scope),
        (ChoiceKind::Deny, _) => tr("拒绝").to_string(),
        (ChoiceKind::Abort, _) => tr("拒绝并停止").to_string(),
        (ChoiceKind::Other, _) if scope.is_empty() => tr("其他").to_string(),
        (ChoiceKind::Other, _) => scope,
    }
}

/// 太长的把中间换成「…」，留下开头和结尾。
pub fn middle_cut(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let head = max / 3;
    let tail = max - head - 1;
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(count - tail).collect();
    format!("{start}…{end}")
}

impl Ctx<'_> {
    /// 编号是 `id` 的条。
    pub fn item(&self, id: &str) -> Option<&Item> {
        self.items.iter().rev().find(|item| item.id == id)
    }

    /// 在等确认的事，写在「等待确认 · 」后面：运行什么、改哪个文件。
    pub fn ask_doing(&self, ask: &Ask) -> Option<String> {
        match &self.item(&ask.item)?.body {
            body if let Some(command) = command_of(body) => Some(tf!(
                "运行 {command}",
                command = command.lines().next().unwrap_or_default()
            )),
            Body::Edit { files, .. } => files
                .first()
                .map(|file| tf!("修改 {path}", path = short_path(&file.path, self.cwd))),
            _ => None,
        }
    }

    /// 确认框的标题：按要做的事说。让人选一样的（[`AskKind::Approve`] 的 `custom`）照原样写。
    pub fn ask_title(&self, ask: &Ask) -> String {
        match &ask.kind {
            AskKind::Approve {
                title,
                custom: true,
                ..
            } => return title.clone(),
            AskKind::Compact { .. } => return tr("压缩对话？").to_string(),
            _ => {}
        }
        match self.item(&ask.item).map(|item| &item.body) {
            Some(body) if command_of(body).is_some() => tr("允许运行命令？").to_string(),
            Some(Body::Edit { files, .. }) => match files.as_slice() {
                [file] => {
                    let path = short_path(&file.path, self.cwd);
                    match file.op {
                        EditOp::Add => tf!("允许新建 {path}？", path),
                        EditOp::Delete => tf!("允许删除 {path}？", path),
                        _ => tf!("允许修改 {path}？", path),
                    }
                }
                [] => tr("允许修改文件？").to_string(),
                files => tf!("允许修改 {n} 个文件？", n = files.len().to_string()),
            },
            Some(Body::Tool {
                class: ToolClass::Fetch | ToolClass::Web,
                ..
            }) => tr("允许访问网页？").to_string(),
            Some(Body::Tool { name, .. }) => tf!("允许调用 {name}？", name = tool_name(name)),
            _ => match &ask.kind {
                // Codex 要额外的权限（范围写在说明里）
                AskKind::Approve { title, .. } if title == "permissions" => {
                    tr("允许授予额外权限？").to_string()
                }
                AskKind::Approve { title, .. } if !title.is_empty() => {
                    tf!("允许 {title}？", title = tool_name(title))
                }
                _ => tr("是否允许？").to_string(),
            },
        }
    }

    /// 程序给的说明只是重复了要确认的路径、命令（不用再写一遍）。
    pub fn repeats(&self, ask: &Ask, detail: &str) -> bool {
        let norm = |text: &str| text.trim().replace('\\', "/").to_lowercase();
        let detail = norm(detail);
        if detail.is_empty() {
            return true;
        }
        match self.item(&ask.item).map(|item| &item.body) {
            Some(Body::Edit { files, .. }) => files.iter().any(|file| {
                norm(&file.path) == detail || norm(&short_path(&file.path, self.cwd)) == detail
            }),
            Some(Body::Command { command, .. }) => norm(command) == detail,
            Some(Body::Tool { target, input, .. }) => {
                norm(target) == detail || norm(input) == detail
            }
            _ => false,
        }
    }
}

// ---------- 模式、速度档的说法（电脑版对话输入框下方的选择器，手机版的同一套） ----------

/// 一种权限模式：编号（[`crate::agent::Mode`]）、名字、说明。图标各端自己配。
pub struct ModeText {
    pub id: &'static str,
    pub name: &'static str,
    pub about: &'static str,
}

/// 认得的权限模式，按这个先后排。
pub const MODES: [ModeText; 5] = [
    ModeText {
        id: "supervised",
        name: tr_key("每次询问"),
        about: tr_key("运行命令、修改文件前先询问。"),
    },
    ModeText {
        id: "edits",
        name: tr_key("自动接受修改"),
        about: tr_key("修改文件时不询问，其他操作先询问。"),
    },
    ModeText {
        id: "plan",
        name: tr_key("规划"),
        about: tr_key("只读取代码并给出方案，不修改文件。"),
    },
    ModeText {
        id: "auto",
        name: tr_key("自动"),
        about: tr_key("常规操作自行放行，其余先询问。"),
    },
    ModeText {
        id: "full",
        name: tr_key("完全访问"),
        about: tr_key("不再询问，命令和修改直接执行。"),
    },
];

pub fn mode_text(id: &str) -> Option<&'static ModeText> {
    MODES.iter().find(|mode| mode.id == id)
}

/// 模式的说明，照各家自己的客户端：Claude、Codex 照各自桌面版的模式菜单，OpenCode 照它两个主代理
/// （build、plan）的说明，Codex 的「每次询问」（`untrusted`）照它命令行的帮助，Antigravity 照它 ACP
/// 报的模式说明。其余用 [`MODES`] 里的。返回的是译文的键（用 [`tr`] 写出来）。
pub fn mode_about(agent: Agent, id: &str) -> &'static str {
    match (agent, id) {
        (Agent::Claude, "supervised") => tr_key("使用新工具、打开新网站前先询问。"),
        (Agent::Claude, "edits") => tr_key("自动接受所有文件修改。"),
        (Agent::Claude, "plan") => tr_key("先制定计划，再修改文件。"),
        (Agent::Claude, "auto") => tr_key("仅在操作可能不安全时询问。"),
        (Agent::Claude, "full") => tr_key("从不询问，包括不安全的操作。"),
        (Agent::Codex, "supervised") => tr_key("仅可信命令（如 ls、cat）直接运行，其余先询问。"),
        (Agent::Codex, "edits") => tr_key("修改工作区外的文件或联网前先询问。"),
        (Agent::Codex, "auto") => tr_key("仅在操作可能不安全时询问。"),
        (Agent::Codex, "full") => tr_key("联网及访问主机文件均不受限。"),
        (Agent::OpenCode, "edits") => tr_key("默认代理，按配置的权限执行工具。"),
        (Agent::OpenCode, "plan") => tr_key("只读代理，只规划，不修改文件。"),
        (Agent::Agy, "supervised") => tr_key("按权限设置，编辑文件和运行命令前先询问。"),
        (Agent::Agy, "edits") => tr_key("工作区内的文件修改直接接受。"),
        (Agent::Agy, "auto") => tr_key("修改和安全的命令直接执行，不可撤销的操作前先询问。"),
        (Agent::Agy, "plan") => tr_key("先制定计划，再执行。"),
        _ => mode_text(id).map_or("", |mode| mode.about),
    }
}

/// 速度档写成字：标准、快速（Codex 的 `priority`、Claude 的 `fast`）、极速（`ultrafast`）；别的照
/// 程序给的名字。
pub fn tier_label(id: &str, name: &str) -> String {
    match id {
        "" | TIER_STANDARD => trc("速度", "标准").to_string(),
        "priority" | "fast" => trc("速度", "快速").to_string(),
        "ultrafast" => trc("速度", "极速").to_string(),
        _ if !name.is_empty() => name.to_string(),
        other => other.to_string(),
    }
}

/// 模型能选的速度档，最前面是标准；不能选的是空的。
pub fn tier_choices(model: &Model) -> Vec<Tier> {
    if model.tiers.is_empty() {
        return Vec::new();
    }
    let standard = Tier {
        id: TIER_STANDARD.to_string(),
        ..Default::default()
    };
    std::iter::once(standard)
        .chain(model.tiers.iter().cloned())
        .collect()
}

/// 这个模型实际用的速度档：`wanted` 它有就是它，不然 `fallback`，都没有是标准。
pub fn tier_in(model: &Model, wanted: &str, fallback: &str) -> String {
    let has = |id: &&str| {
        !id.is_empty() && (*id == TIER_STANDARD || model.tiers.iter().any(|tier| tier.id == *id))
    };
    [wanted, fallback]
        .into_iter()
        .find(has)
        .unwrap_or(TIER_STANDARD)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{FileEdit, Todo};

    fn item(id: &str, body: Body) -> Item {
        Item {
            id: id.into(),
            body,
            ..Default::default()
        }
    }

    fn user(id: &str) -> Item {
        item(
            id,
            Body::User {
                text: "hi".into(),
                images: Vec::new(),
            },
        )
    }

    fn text(id: &str, text: &str) -> Item {
        item(id, Body::Assistant { text: text.into() })
    }

    fn read(id: &str) -> Item {
        item(
            id,
            Body::Tool {
                class: ToolClass::Read,
                name: "Read".into(),
                target: "a.rs".into(),
                detail: String::new(),
                input: String::new(),
                output: String::new(),
            },
        )
    }

    fn edit(id: &str, path: &str) -> Item {
        item(
            id,
            Body::Edit {
                files: vec![FileEdit::new(
                    path,
                    EditOp::Update,
                    vec![Hunk {
                        old_start: 1,
                        new_start: 1,
                        lines: vec!["-a".into(), "+b".into()],
                    }],
                )],
                output: String::new(),
            },
        )
    }

    fn turn(id: &str, ms: u64) -> Item {
        item(
            id,
            Body::Turn {
                ms,
                outcome: TurnEnd::Done,
            },
        )
    }

    #[test]
    fn 结束了的一轮_过程折起来_最后的话是回答() {
        let items = vec![
            user("u1"),
            read("r1"),
            read("r2"),
            text("t1", "中间说的"),
            edit("e1", "/w/a.rs"),
            edit("e2", "/w/b.rs"),
            text("t2", "改好了"),
            turn("k1", 2500),
        ];
        let blocks = blocks(&items, false);
        let [Block::Turn(turn)] = blocks.as_slice() else {
            panic!("{blocks:?}")
        };
        assert_eq!(turn.head, Some(0));
        assert_eq!(
            turn.steps,
            vec![
                Step::Reads(vec![1, 2]),
                Step::One(3),
                Step::Edits(vec![4, 5])
            ]
        );
        assert_eq!(turn.answer, vec![6]);
        assert_eq!(turn.end, End::Done(2500));
        assert_eq!(turn.tools(&items), 4);
        let changes = changes(&items, &turn.steps);
        assert_eq!(changes.len(), 2);
        assert_eq!((changes[0].added, changes[0].removed), (1, 1));
    }

    #[test]
    fn 进行中的一轮不分回答_连着的工具合成一段() {
        let items = vec![
            user("u1"),
            read("r1"),
            item(
                "c1",
                Body::Command {
                    command: "ls".into(),
                    cwd: String::new(),
                    detail: String::new(),
                    output: String::new(),
                    exit: None,
                    background: false,
                },
            ),
            text("t1", "看一下"),
            edit("e1", "/w/a.rs"),
            // 还没有字的回复不画
            text("t2", ""),
        ];
        let blocks = blocks(&items, true);
        let [Block::Turn(turn)] = blocks.as_slice() else {
            panic!()
        };
        assert_eq!(turn.end, End::Running);
        assert!(turn.answer.is_empty());
        let live = live(&items, &turn.steps);
        assert_eq!(
            live,
            vec![Live::Run(vec![0, 1]), Live::One(2), Live::One(3)]
        );
    }

    #[test]
    fn 插话另起一轮_一轮外的提示单独一行() {
        let items = vec![
            user("u1"),
            text("t1", "先做这个"),
            user("u2"),
            text("t2", "好"),
            turn("k1", 900),
            item(
                "n1",
                Body::Notice {
                    text: "已换模型".into(),
                    warn: false,
                },
            ),
            item(
                "p1",
                Body::Todo {
                    todos: vec![Todo::default()],
                },
            ),
        ];
        let blocks = blocks(&items, false);
        assert_eq!(blocks.len(), 4, "{blocks:?}");
        let Block::Turn(first) = &blocks[0] else {
            panic!()
        };
        assert_eq!((first.end, first.answer.clone()), (End::Open, vec![1]));
        let Block::Turn(second) = &blocks[1] else {
            panic!()
        };
        assert_eq!(second.end, End::Done(900));
        assert_eq!(blocks[2], Block::Plain(5));
        // 闲着时程序自己动了（没有用户的话）：照样算一轮，没写怎么结束的
        let Block::Turn(third) = &blocks[3] else {
            panic!()
        };
        assert_eq!((third.head, third.end), (None, End::Open));
    }

    #[test]
    fn 名字和用时() {
        assert_eq!(model_label("claude-opus-5-5"), "Opus 5.5");
        assert_eq!(model_label("claude-haiku-5-5-20261101"), "Haiku 5.5");
        assert_eq!(model_label("gpt-6.2-sol"), "gpt-6.2-sol");
        assert_eq!(model_label("claude-fable-5-2[1m]"), "Fable 5.2");
        assert_eq!(tokens_label(43_200), "43k");
        assert_eq!(short_path("/w/src/a.rs", "/w"), "src/a.rs");
        assert_eq!(short_path("D:\\中文\\a.rs", "C:\\a"), "D:\\中文\\a.rs");
        // 程序报反斜杠、仓库写正斜杠
        assert_eq!(
            short_path("C:\\W\\demo\\README.md", "c:/w/demo"),
            "README.md"
        );
    }

    fn tool(class: ToolClass, name: &str) -> Item {
        item(
            "",
            Body::Tool {
                class,
                name: name.into(),
                target: String::new(),
                detail: String::new(),
                input: String::new(),
                output: String::new(),
            },
        )
    }

    #[test]
    fn 连着的读取搜索写成一句() {
        let items = [
            tool(ToolClass::Read, "Read"),
            tool(ToolClass::List, "command"),
            tool(ToolClass::List, "Glob"),
            tool(ToolClass::Search, "Grep"),
        ];
        assert_eq!(
            reads_summary(&items),
            "读取 1 个文件，列出 1 个目录，搜索 2 次"
        );
    }

    #[test]
    fn 读文件的命令照命令确认() {
        // Codex 读文件的命令记成工具 `command`：确认时说运行命令，框里是命令
        let items = vec![item(
            "c1",
            Body::Tool {
                class: ToolClass::Read,
                name: "command".into(),
                target: "/w/README.md".into(),
                detail: String::new(),
                input: "cat README.md".into(),
                output: String::new(),
            },
        )];
        let ctx = Ctx {
            items: &items,
            cwd: "/w",
            asked: "c1",
        };
        let ask = Ask {
            id: "a1".into(),
            item: "c1".into(),
            kind: AskKind::Approve {
                title: "commandExecution".into(),
                detail: "cat README.md".into(),
                choices: Vec::new(),
                custom: false,
            },
        };
        assert_eq!(ctx.ask_title(&ask), "允许运行命令？");
        assert_eq!(ctx.ask_doing(&ask).as_deref(), Some("运行 cat README.md"));
        assert!(ctx.repeats(&ask, "cat README.md"));
        assert_eq!(ctx.waiting_line(0).target, "cat README.md");
        assert_eq!(command_of(&items[0].body), Some("cat README.md"));
        // 让人选一样的（登录、打开链接）：标题照原样写，不套「允许…？」
        let login = Ask {
            id: "login-1".into(),
            item: String::new(),
            kind: AskKind::Approve {
                title: "Qwen Code 需要登录".into(),
                detail: String::new(),
                choices: Vec::new(),
                custom: true,
            },
        };
        assert_eq!(ctx.ask_title(&login), "Qwen Code 需要登录");
    }

    #[test]
    fn 出错先写原因_能处理的给按钮() {
        let failure = |fail: Fail, retries: u32| Body::Error {
            text: "API Error: 529 overloaded_error".into(),
            fail,
            retries,
            limit: String::new(),
            resets: None,
        };
        let title = |body: &Body| error_title(body, Agent::Claude, "Claude");
        assert_eq!(
            title(&failure(Fail::Overloaded, 10)).as_deref(),
            Some("请求失败：服务器过载 · 已重试 10 次")
        );
        assert_eq!(
            title(&failure(Fail::ContextFull, 0)).as_deref(),
            Some("请求失败：上下文已满")
        );
        assert_eq!(
            title(&failure(Fail::Auth, 0)).as_deref(),
            Some("Claude Code 登录已失效。请在终端中运行 claude auth login。")
        );
        // 第二行只写状态码和说明
        assert_eq!(
            error_detail(
                r#"API Error: 401 {"type":"error","error":{"type":"authentication_error","message":"OAuth token has expired."},"request_id":"req_1"}"#
            ),
            "API Error: 401 OAuth token has expired."
        );
        assert_eq!(
            error_detail(
                r#"API Error: 529 {"type":"error","error":{"type":"overloaded_error"}} (retried)"#
            ),
            "API Error: 529 overloaded_error"
        );
        assert_eq!(error_detail("Prompt is too long"), "Prompt is too long");
        assert_eq!(error_detail("API Error: 500 oops"), "API Error: 500 oops");
        assert_eq!(fold_label(End::Failed(12_000), 0), "失败 · 12 秒");
        assert_eq!(fold_label(End::Failed(40), 0), "失败");
        assert_eq!(
            error_title(&failure(Fail::Auth, 0), Agent::Acp, "Qwen Code").as_deref(),
            Some("Qwen Code 登录已失效，请重新登录。")
        );
        let compaction = Body::failure(
            "Error during compaction: Conversation too long",
            Fail::Compaction,
        );
        assert_eq!(
            title(&compaction).as_deref(),
            Some("压缩对话失败：对话过长")
        );
        // 认不出的照原话，不另写一行
        assert_eq!(title(&Body::error("boom")), None);
        assert_eq!(
            remedy(&failure(Fail::Network, 3), Agent::Codex),
            Some(Remedy::Retry)
        );
        assert_eq!(
            remedy(&failure(Fail::ContextFull, 0), Agent::OpenCode),
            Some(Remedy::Compact)
        );
        assert_eq!(remedy(&failure(Fail::ContextFull, 0), Agent::Agy), None);
        assert_eq!(remedy(&failure(Fail::Auth, 0), Agent::Claude), None);
    }

    #[test]
    fn 重试_压缩_未响应_用量上限的说法() {
        let retry = Retry {
            attempt: 2,
            max: 10,
            at: Some(18_000),
            fail: Fail::Overloaded,
        };
        assert_eq!(retry_line(&retry, 10_200), "服务器过载，8 秒后重试（2/10）");
        assert_eq!(retry_line(&retry, 18_000), "服务器过载，正在重试（2/10）");
        let codex = Retry {
            attempt: 3,
            max: 0,
            at: None,
            fail: Fail::Other,
        };
        assert_eq!(retry_line(&codex, 0), "请求失败，正在重试（第 3 次）");
        assert_eq!(retried_note(Fail::Overloaded, 2), "服务器过载，重试 2 次");
        assert_eq!(
            compacted_note(Some(412_000), Some(19_000)),
            "对话已压缩 · 上下文 412k → 19k"
        );
        assert_eq!(compacted_note(None, Some(19_000)), "对话已压缩");
        assert_eq!(silent_line(0, 181_000), "3 分钟未响应");
        assert_eq!(silent_line(0, 300_000), "5 分钟未响应");
        assert_eq!(idle_label(45), "45 分钟");
        assert_eq!(idle_label(192), "3 小时 12 分");
        assert_eq!(idle_label(120), "2 小时");
        assert_eq!(idle_label(3060), "2 天 3 小时");
        assert_eq!(
            compact_ask_detail(192, 412_000),
            "已闲置 3 小时 12 分 · 上下文 412k"
        );
        let time = |at: u64| format!("t{at}");
        assert_eq!(
            limit_line("5h", Some(100), Some(130), true, time),
            "已达到 5 小时用量上限 · t130 自动继续"
        );
        assert_eq!(
            limit_line("7d", Some(100), None, false, time),
            "已达到本周用量上限 · t100 重置"
        );
        assert_eq!(
            limit_line("", None, None, true, time),
            "已达到用量上限 · 重置时间未知，不自动继续"
        );
        assert_eq!(limit_line("", None, None, false, time), "已达到用量上限");
        let ask = Ask {
            id: "d1".into(),
            item: String::new(),
            kind: AskKind::Compact {
                idle: 192,
                tokens: 412_000,
            },
        };
        let ctx = Ctx {
            items: &[],
            cwd: "",
            asked: "",
        };
        assert_eq!(ctx.ask_title(&ask), "压缩对话？");
    }

    #[test]
    fn 选项的说法() {
        assert_eq!(choice_label(ChoiceKind::Allow, "", false), "批准");
        assert!(choice_label(ChoiceKind::Always, "npm test", false).contains("npm test"));
        let long = "a".repeat(100);
        assert!(
            choice_label(ChoiceKind::Session, &long, false)
                .chars()
                .count()
                < 80
        );
    }
}
