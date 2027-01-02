//! 对话页的排法（照 T3 Code 的 `MessagesTimeline.logic.ts`），电脑版、手机版共用：会话的条目（[`Item`]）
//! 分成一轮轮，过程里每一步怎么写（[`Line`]）。
//!
//! - 用户的一句话带起一轮；干活时插的话也另起一轮，前一段按结束了的画。
//! - 结束了的一轮：过程（工具、中间的话、思考）折成一行「用时 …」，下面是计划、最后的回答和这一轮
//!   改了的文件。进行中的一轮：过程照常列出，连着的几次工具调用只露最新的一步。
//! - 思考和中间的话一样，直接写出来；只有小标题的、写给模型自己看的（[`folded`]）收成一行，和工具调用合在一起。
//! - 连着的几次读取、搜索合成一行，连着的几次改文件合成一行。
//! - 一轮外的提示、出错单独一行。

use std::hash::{DefaultHasher, Hash, Hasher};

use crate::agent::{
    Ask, AskKind, Body, Choice, ChoiceKind, EditOp, Fail, Hunk, Item, ItemStatus, Model, SentFile,
    Sub, TIER_STANDARD, Tier, Todo, TodoState, ToolClass, TurnEnd,
};
use crate::i18n::{tr, tr_key, trc};
use crate::program::Program;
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

    /// 是工具调用，或者收成一行的思考：进行中的一轮里连着的几行合成一段。
    pub fn is_tool(&self, items: &[Item]) -> bool {
        match self {
            Step::One(at) => is_tool(&items[*at]) || folded(&items[*at]),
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
    /// 过程一条条画出来，不折成一行：进行中的，和没写怎么结束的（插话以前说的、做的都还在这一轮里，
    /// 收起来就像前面的对话没了）。
    pub fn spread(self) -> bool {
        matches!(self, End::Running | End::Open)
    }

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
    /// 结束了的一轮里不折起来的：提出的计划、发给人的文件
    pub kept: Vec<usize>,
    /// 最后的回答、出错（结束了的一轮才分）
    pub answer: Vec<usize>,
    /// 改了文件的条目，列在末尾的「改动」里。中途插过话的，前几段改的都算在最后一段上；进行中的没有
    pub edits: Vec<usize>,
    pub end: End,
    /// 几点结束的（1970 年以来的毫秒）；还没结束、不知道的是 0
    pub at: u64,
    /// 人最近那句话以后的，连同它自己接着干的（后台任务叫醒）：做完了过程也先展开着，说了下一句才折成一行
    pub fresh: bool,
}

impl Turn {
    /// 过程一条条画出来，不折成一行：[`End::spread`] 的，和做完了却没有回答的（人自己跑的一条命令：
    /// 折起来就什么都看不到了）。
    pub fn spread(&self) -> bool {
        let bare = self.answer.is_empty() && self.kept.is_empty() && !self.steps.is_empty();
        self.end.spread() || (bare && matches!(self.end, End::Done(_)))
    }

    /// 这一轮的第一条（折叠行、改动这些现算的行的 key 从它来）。
    pub fn first(&self) -> Option<usize> {
        self.head
            .or_else(|| self.steps.first().map(Step::first))
            .or_else(|| self.kept.first().copied())
            .or_else(|| self.answer.first().copied())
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

/// 只有小标题、没有正文的思考（Codex 给的都是这样，一轮里能有几十条）：写成一行小字，和工具调用合在一起。
pub fn titled(item: &Item) -> bool {
    let Body::Reasoning { text, .. } = &item.body else {
        return false;
    };
    let mut lines = (text.lines().map(str::trim)).filter(|line| !line.is_empty());
    !text.trim().is_empty() && lines.all(|line| title(line).is_some())
}

/// 收成一行的思考：只有小标题的，或者写给模型自己看的（[`Body::Reasoning`] 的 `folded`；只写「思考」，点开看全文）。
pub fn folded(item: &Item) -> bool {
    titled(item) || matches!(item.body, Body::Reasoning { folded: true, .. })
}

/// 思考里的一行小标题：整行加粗的，或者 `#` 开头的。
fn title(line: &str) -> Option<&str> {
    let bold = (line.strip_prefix("**")).and_then(|rest| rest.strip_suffix("**"));
    let title = bold.or_else(|| line.trim_start_matches('#').strip_prefix(' '))?;
    (!title.contains("**")).then(|| title.trim())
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

/// 工具结果里的图。
pub fn shots(item: &Item) -> &[crate::agent::Image] {
    match &item.body {
        Body::Tool { images, .. } => images,
        _ => &[],
    }
}

/// 发来的文件里直接摆出来的图。
pub fn sent_images(files: &[SentFile]) -> Vec<crate::agent::Image> {
    files.iter().filter_map(|file| file.image.clone()).collect()
}

/// 发来的文件里列成卡片的一个。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentCard {
    pub name: String,
    /// `HTML · 12 KB`
    pub note: String,
    /// 点了打开它的链接（同回复里的，见 [`crate::md_link::dest`]）
    pub link: String,
}

fn name_of(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or_default()
}

/// 发来的文件里要列成卡片的。
pub fn sent_cards(files: &[SentFile]) -> Vec<SentCard> {
    (files.iter().filter(|file| file.image.is_none()))
        .map(|file| {
            let name = name_of(&file.path);
            let kind = (name.rsplit_once('.'))
                .filter(|(stem, kind)| !stem.is_empty() && (1..=8).contains(&kind.len()))
                .map(|(_, kind)| kind.to_uppercase());
            let size = (file.size > 0).then(|| crate::files::human_size(file.size));
            SentCard {
                name: name.to_string(),
                note: (kind.into_iter().chain(size).collect::<Vec<_>>()).join(" · "),
                link: crate::md_link::dest(&crate::term_link::Target::Path {
                    path: file.path.clone(),
                    line: None,
                    col: None,
                }),
            }
        })
        .collect()
}

/// 这几步的结果里的图，照先后。
pub fn step_shots<'a>(
    items: &[Item],
    steps: impl IntoIterator<Item = &'a Step>,
) -> Vec<crate::agent::Image> {
    (steps.into_iter().flat_map(Step::items))
        .flat_map(|&at| shots(&items[at]).iter().cloned())
        .collect()
}

fn is_edit(item: &Item) -> bool {
    matches!(item.body, Body::Edit { .. })
}

/// 一轮结束以后不收起来的：计划、发来的文件、写了的记忆。
pub fn is_kept(item: &Item) -> bool {
    matches!(
        item.body,
        Body::Plan { .. } | Body::Sent { .. } | Body::Noted { .. }
    )
}

/// 结束了的一轮里，排在最后的这些算回答。
fn answer_like(item: &Item) -> bool {
    matches!(
        item.body,
        Body::Assistant { .. } | Body::Sent { .. } | Body::Error { .. }
    )
}

/// 不画的：还没有字的回复、思考（逐字输出刚开始，或者程序不给思考的内容），不认得的。
fn hidden(item: &Item) -> bool {
    match &item.body {
        Body::Assistant { text } | Body::Reasoning { text, .. } => text.trim().is_empty(),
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
    // 这一轮改了文件的条目：中途插过话的跨着几段
    let mut edits: Vec<usize> = Vec::new();
    let close =
        |open: Option<Open>, (end, at): (End, u64), edits: Vec<usize>, out: &mut Vec<Block>| {
            let Some(open) = open else {
                return;
            };
            if end.spread() {
                out.push(Block::Turn(Turn {
                    head: open.head,
                    steps: group(items, &open.body),
                    kept: Vec::new(),
                    answer: Vec::new(),
                    edits,
                    end,
                    at,
                    fresh: false,
                }));
                return;
            }
            let split = open
                .body
                .iter()
                .rposition(|&at| !answer_like(&items[at]))
                .map_or(0, |at| at + 1);
            let (process, answer) = open.body.split_at(split);
            let (kept, process): (Vec<usize>, Vec<usize>) =
                process.iter().partition(|&&at| is_kept(&items[at]));
            out.push(Block::Turn(Turn {
                head: open.head,
                steps: group(items, &process),
                kept,
                answer: answer.to_vec(),
                edits,
                end,
                at,
                fresh: false,
            }));
        };
    let mut out = Vec::new();
    let mut open: Option<Open> = None;
    for (at, item) in items.iter().enumerate() {
        if is_edit(item) {
            edits.push(at);
        }
        match &item.body {
            Body::User { .. } => {
                close(open.take(), (End::Open, 0), Vec::new(), &mut out);
                open = Some(Open {
                    head: Some(at),
                    ..Open::default()
                });
            }
            Body::Turn { ms, outcome } => {
                let edits = std::mem::take(&mut edits);
                // 没记时刻的照这一轮最后一条的
                let last = (open.as_ref())
                    .and_then(|turn| turn.body.last())
                    .map_or(0, |&at| ended_at(&items[at]));
                let done = Some(ended_at(item)).filter(|at| *at > 0).unwrap_or(last);
                let end = End::of(*outcome, *ms);
                close(open.take(), (end, done), edits, &mut out);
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
    let (end, edits) = match live {
        true => (End::Running, Vec::new()),
        false => (End::Open, edits),
    };
    close(open.take(), (end, 0), edits, &mut out);
    freshen(&mut out);
    out
}

/// 标上 [`Turn::fresh`]：从最后往前，到人闲着时说的那句话为止（干活时插的话还是同一轮）。
fn freshen(blocks: &mut [Block]) {
    let turns = blocks.iter_mut().rev().filter_map(|block| match block {
        Block::Turn(turn) => Some(turn),
        Block::Plain(_) => None,
    });
    let mut asked = false;
    for turn in turns {
        if asked && turn.end != End::Open {
            break;
        }
        turn.fresh = true;
        asked = turn.head.is_some();
    }
}

/// 过程里的条目合成一行行：连着的读取、搜索一行，连着的改文件一行。
pub fn group(items: &[Item], body: &[usize]) -> Vec<Step> {
    let mut out: Vec<Step> = Vec::new();
    // 结果带图的读取自己一行（点开看图）
    let mut alone = false;
    for &at in body {
        let item = &items[at];
        let pictured = !shots(item).is_empty();
        let joins = !pictured && !alone;
        alone = pictured;
        match out.last_mut() {
            Some(Step::Reads(list)) if joins && is_read(item) => list.push(at),
            Some(Step::Edits(list)) if is_edit(item) => list.push(at),
            _ if is_read(item) => out.push(Step::Reads(vec![at])),
            _ if is_edit(item) => out.push(Step::Edits(vec![at])),
            _ => out.push(Step::One(at)),
        }
    }
    out
}

/// 一条条画出来的一轮（[`End::spread`]）里的一行：照常一行，或者连着的几次工具调用合成一段（值是 `steps`
/// 里的位置）。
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

/// 折起来的过程展开以后有哪几行：连着的几次工具调用照样合成一段。整个过程就是一段的摊开，不用再点一次。
pub fn unfolded(items: &[Item], steps: &[Step]) -> Vec<Live> {
    let lines = live(items, steps);
    match lines.as_slice() {
        [Live::Run(run)] => run.iter().map(|&at| Live::One(at)).collect(),
        _ => lines,
    }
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
fn done_edits<'a>(items: &'a [Item], edits: &'a [usize]) -> impl Iterator<Item = &'a Item> {
    (edits.iter())
        .map(|&at| &items[at])
        .filter(|item| is_edit(item) && item.status == ItemStatus::Done)
}

/// 这一轮（[`Turn::edits`]）有没有改成了的文件（排列表时每次都要问，不拼对比）。
pub fn has_changes(items: &[Item], edits: &[usize]) -> bool {
    done_edits(items, edits)
        .any(|item| matches!(&item.body, Body::Edit { files, .. } if !files.is_empty()))
}

/// 这一轮改了的文件，按头一次改它的先后。
pub fn changes(items: &[Item], edits: &[usize]) -> Vec<FileChange> {
    let mut out: Vec<FileChange> = Vec::new();
    for item in done_edits(items, edits) {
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
        Body::Assistant { text } | Body::Reasoning { text, .. } => (1u8, text.len()).hash(&mut h),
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
        Body::Noted {
            name,
            about,
            project,
        } => (13u8, name, about, project).hash(&mut h),
        Body::Sent { text, files } => {
            (12u8, text.len()).hash(&mut h);
            for file in files {
                (&file.path, file.size, file.image.is_some()).hash(&mut h);
            }
        }
        Body::Error {
            text,
            text_en,
            fail,
            retries,
            limit,
            resets,
        } => {
            let words = (text.len(), text_en.len());
            (10u8, words, fail, retries, limit, resets).hash(&mut h)
        }
        Body::Notice {
            text,
            text_en,
            warn,
        } => (7u8, text.len(), text_en.len(), warn).hash(&mut h),
        Body::Turn { ms, outcome } => (8u8, ms, outcome).hash(&mut h),
        Body::Unknown => 9u8.hash(&mut h),
    }
    h.finish()
}

/// 结束了的一轮折起来的那一行：「用时 1 分 12 秒」「已完成」「已停止」「失败 · 12 秒」（不到一秒的只写「失败」）。
pub fn fold_label(end: End) -> String {
    match end {
        // 不知道用了多久的写 0
        End::Done(0..100) => tr("已完成").to_string(),
        End::Done(ms) => tf!("用时 {time}", time = duration_label(ms)),
        End::Stopped(_) => tr("已停止").to_string(),
        End::Failed(0..1000) => tr("失败").to_string(),
        End::Failed(ms) => tf!("失败 · {time}", time = duration_label(ms)),
        End::Running | End::Open => String::new(),
    }
}

/// 一条做完的时刻，没记的照开始的。
fn ended_at(item: &Item) -> u64 {
    item.end.unwrap_or(item.at)
}

/// 一轮最下面那一行：「14:32 完成」「昨天 21:09 停止」。没结束的、不知道几点的是空的；`now` 是 1970 年以来的秒数。
pub fn end_label(turn: &Turn, now: i64) -> String {
    if turn.at == 0 {
        return String::new();
    }
    let time = crate::task_text::said_when((turn.at / 1000) as i64, now);
    match turn.end {
        End::Done(_) => tf!("{time} 完成", time),
        End::Stopped(_) => tf!("{time} 停止", time),
        End::Failed(_) => tf!("{time} 失败", time),
        End::Running | End::Open => String::new(),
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
fn login_command(program: Program) -> Option<(&'static str, &'static str)> {
    Some((program.name, program.setup.login?))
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
/// `program` 是界面上的程序名（[`Program::label`]）。
pub fn error_title(body: &Body, agent: Program, program: &str) -> Option<String> {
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
        fail @ (Fail::Overloaded | Fail::RateLimited | Fail::Server | Fail::Network) => {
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

/// 到了哪一项用量上限：「已达到 5 小时用量上限」。`limit` 是 `5h`、`7d` 这样的编号。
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

/// 用量上限那一行：哪一项，什么时候重置（`resets`，秒）。`time` 把秒写成「19:00」。
pub fn limit_line(limit: &str, resets: Option<u64>, time: impl Fn(u64) -> String) -> String {
    let head = limit_reached(limit);
    match resets {
        Some(at) => tf!("{head} · {time} 重置", head, time = time(at)),
        None => head.to_string(),
    }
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
    /// 后面的小字：读了几行、子任务做了几步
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
        // 各家自带的，叫法不同
        None => match name {
            "image_gen.generation" | "generate_image" => tr("生成图片"),
            "AskUserQuestion" | "ask_question" | "request_user_input" | "question" => tr("提问"),
            "BashOutput" | "TaskOutput" | "manage_task.status" | "manage_task.list" => {
                tr("查看后台命令")
            }
            "KillShell" | "TaskStop" | "manage_task.kill" => tr("停止后台命令"),
            name => name,
        }
        .to_string(),
    }
}

/// 步骤清单做到哪了。跳过的不算在总数里，和程序在终端里写的一样。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Progress {
    /// `4/11`
    pub count: String,
    /// 正在做的一步；没有在做的是空的
    pub now: String,
    /// 「1 项已跳过，1 项失败」；都没有是空的
    pub note: String,
    /// 还有没做的
    pub going: bool,
}

pub fn progress(todos: &[Todo]) -> Progress {
    let count = |state: TodoState| todos.iter().filter(|todo| todo.state == state).count();
    let (skipped, failed) = (count(TodoState::Skipped), count(TodoState::Failed));
    let mut note: Vec<String> = Vec::new();
    if skipped > 0 {
        note.push(tf!("{n} 项已跳过", n = skipped.to_string()));
    }
    if failed > 0 {
        note.push(tf!("{n} 项失败", n = failed.to_string()));
    }
    let now = todos.iter().find(|todo| todo.state == TodoState::Active);
    Progress {
        count: format!("{}/{}", count(TodoState::Done), todos.len() - skipped),
        now: now.map_or(String::new(), |todo| todo.text.clone()),
        note: note.join(tr("，")),
        going: todos.len() > count(TodoState::Done) + skipped + failed,
    }
}

/// 一段思考写成一行：开头的标题（整行加粗的），没有就是第一行；全是标题的连成一行。
fn gist(text: &str) -> String {
    let lines: Vec<&str> = (text.lines().map(str::trim))
        .filter(|line| !line.is_empty())
        .collect();
    if let Some(titles) = (lines.iter().map(|line| title(line))).collect::<Option<Vec<_>>>() {
        return titles.join(" · ");
    }
    match title(lines[0]) {
        Some(title) => title.to_string(),
        None => {
            let first: String = lines[0].chars().take(GIST_MAX).collect();
            first.replace("**", "").replace('`', "")
        }
    }
}

/// 最多这么多个字
const GIST_MAX: usize = 300;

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

/// 一次工具调用的用时，写在点开的详情里；一眨眼的不写。
pub fn took_note(item: &Item) -> String {
    match (item.status, item.took()) {
        (ItemStatus::Done, Some(ms @ 100..)) => tf!("用时 {time}", time = duration_label(ms)),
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

/// 一段里做了什么：「读取 2 个文件，修改 1 个文件，运行 2 条命令」。步骤清单不算。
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
            .filter(|item| matches!(item.body, Body::Edit { .. } | Body::Todo { .. }))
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

/// 子任务里的各步各一行（连着的读取、改文件合成一行）。
pub fn sub_lines(sub: &Sub, cwd: &str) -> Vec<Line> {
    let ctx = Ctx {
        items: &sub.steps,
        cwd,
        asked: "",
    };
    let all: Vec<usize> = (0..sub.steps.len()).collect();
    (group(&sub.steps, &all).iter())
        .map(|step| ctx.step_line(step))
        .collect()
}

/// 子任务前面没给的步数怎么说；都给了是空的。
pub fn sub_note(sub: &Sub) -> String {
    match (sub.total as usize).saturating_sub(sub.steps.len()) {
        0 => String::new(),
        more => tf!("前面 {n} 步未显示", n = more.to_string()),
    }
}

/// 要运行的命令。Codex 把读、搜文件的命令记成工具 `command`（过程里写成读取、搜索），确认时照样当命令说。
pub fn command_of(body: &Body) -> Option<&str> {
    match body {
        Body::Command { command, .. } => Some(command),
        Body::Tool { name, input, .. } if name == "command" && !input.is_empty() => Some(input),
        _ => None,
    }
}

/// 确认框里写的原文：命令，或者工具的参数。`true` 是命令。改文件的画改动，不在这里。
pub fn wanted_text(body: &Body) -> Option<(&str, bool)> {
    if let Some(command) = command_of(body) {
        return Some((command, true));
    }
    match body {
        // 通用的工具挑不出主要的参数：全部写上
        Body::Tool {
            class: ToolClass::Mcp | ToolClass::Other,
            input,
            ..
        } if !input.is_empty() => Some((input, false)),
        Body::Tool { target, .. } if !target.is_empty() => Some((target, false)),
        _ => None,
    }
}

/// 问的不是做不做那一条，是另一件事（程序只给了个名字，范围写在说明里）：这句话怎么问。
pub fn aside(ask: &Ask) -> Option<&'static str> {
    let AskKind::Approve { title, .. } = &ask.kind else {
        return None;
    };
    match title.as_str() {
        "permissions" => Some(tr("允许授予额外权限？")),
        "external_directory" => Some(tr("允许访问项目外的目录？")),
        // 同一个调用接连做了几次
        "doom_loop" => Some(tr("允许继续重复相同的操作？")),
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

    /// 一条的那一行（命令、别的工具、待办，子任务里的、收成一行的思考）：进行中的一段露出最新一步时也用它。
    pub fn item_line(&self, at: usize) -> Line {
        if self.waiting_in(&[at]).is_some() {
            return self.waiting_line(at);
        }
        let item = &self.items[at];
        let busy = item.running();
        let chip = chip_of(item);
        match &item.body {
            // 程序写了说明的写说明，命令点开看
            Body::Command {
                command,
                detail,
                background,
                ..
            } => {
                let named = detail.trim().lines().next();
                let verb = match (busy, background) {
                    (_, true) => tr("后台运行"),
                    (true, false) => tr("正在运行"),
                    (false, false) if named.is_some() => "",
                    (false, false) => tr("运行"),
                };
                let target = named.or_else(|| command.lines().next());
                Line {
                    busy,
                    chip,
                    mono: named.is_none(),
                    ..Line::new(Glyph::Terminal, verb, target.unwrap_or_default())
                }
            }
            Body::Todo { todos } => {
                let Progress {
                    count, now, note, ..
                } = progress(todos);
                let target = match now.is_empty() {
                    true => count,
                    false => format!("{count} · {now}"),
                };
                Line {
                    mono: false,
                    note,
                    ..Line::new(Glyph::ListTodo, tr("步骤"), target)
                }
            }
            Body::Reasoning { text, folded } => Line {
                mono: false,
                busy,
                ..Line::new(
                    Glyph::Brain,
                    match busy {
                        true => tr("正在思考"),
                        false => tr("思考"),
                    },
                    match *folded && !titled(item) {
                        true => String::new(),
                        false => gist(text),
                    },
                )
            },
            Body::Tool {
                class,
                name,
                target,
                sub,
                ..
            } => {
                let (icon, verb) = match class {
                    ToolClass::Agent => (Glyph::Bot, tr("子任务").to_string()),
                    ToolClass::Mcp => (Glyph::Plug, tool_name(name)),
                    _ => (Glyph::Wrench, tool_name(name)),
                };
                // 子任务：右边写做了几步（起在后台的，调用本身一下就回来了，用时没意义）
                let note = match sub {
                    Some(sub) if sub.total > 0 => tf!("{n} 步", n = sub.total.to_string()),
                    _ => String::new(),
                };
                Line {
                    mono: false,
                    busy,
                    chip,
                    note,
                    ..Line::new(icon, verb, target.lines().next().unwrap_or_default())
                }
            }
            Body::Edit { .. } => self.edits_line(&[at]),
            Body::Sent { files, .. } => {
                let names = files.iter().map(|file| name_of(&file.path));
                let names = names.collect::<Vec<_>>().join(tr("、"));
                Line::new(Glyph::FileText, tr("发送文件"), names)
            }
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
    /// 最后一段（`active`）里正在做的、刚想到的露出那一步；都做完了的写一句摘要，只有一步的照写那一步，只有思考的
    /// 写各个小标题。别的都做了什么时，不提步骤清单；只有清单的写最后那份。
    pub fn run_line(&self, steps: &[Step], run: &[usize], active: bool) -> Line {
        let all: Vec<usize> = (run.iter())
            .flat_map(|&at| steps[at].items().to_vec())
            .collect();
        if let Some(at) = self.waiting_in(&all) {
            return self.waiting_line(at);
        }
        let doing = (run.iter().rev().filter(|_| active))
            .map(|&at| self.step_line(&steps[at]))
            .find(|line| line.busy);
        let latest = (all.last()).filter(|&&at| active && titled(&self.items[at]));
        if let Some(line) = doing.or_else(|| latest.map(|&at| self.item_line(at))) {
            return line;
        }
        let body = |at: usize| &self.items[steps[at].first()].body;
        let lists = (run.iter().rev()).find(|&&at| matches!(body(at), Body::Todo { .. }));
        let did: Vec<usize> = (run.iter().copied())
            .filter(|&at| !matches!(body(at), Body::Todo { .. } | Body::Reasoning { .. }))
            .collect();
        match did.as_slice() {
            [] if let Some(list) = lists => self.step_line(&steps[*list]),
            [] => Line {
                target: (all.iter().map(|&at| self.item_line(at).target))
                    .filter(|title| !title.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · "),
                ..self.item_line(all[0])
            },
            [only] => self.step_line(&steps[*only]),
            _ => {
                let items: Vec<&Item> = (did.iter().flat_map(|&at| steps[at].items()))
                    .map(|&at| &self.items[at])
                    .collect();
                Line {
                    mono: false,
                    ..Line::new(Glyph::Search, "", run_summary(&items))
                }
            }
        }
    }
}

/// 确认框里一个选项怎么说（`plan`：批准计划的）。放开的范围写全，极长的才截：省略了中间，看不出放开的是哪几样。
pub fn choice_label(kind: ChoiceKind, label: &str, plan: bool) -> String {
    let scope = middle_cut(label.trim(), 160);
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
        (ChoiceKind::Cancel, _) => tr("取消").to_string(),
        (ChoiceKind::Other, _) if scope.is_empty() => tr("其他").to_string(),
        (ChoiceKind::Other, _) => scope,
    }
}

/// 主按钮写什么：「批准」；没有单独的批准、拿程序照自己的名字列的第一项顶上时写它的名字，不然看不出点下去选的是哪个。
pub fn main_label(choice: &Choice) -> String {
    match (choice.kind, choice.label.trim()) {
        (ChoiceKind::Other, label) if !label.is_empty() => middle_cut(label, 48),
        _ => tr("批准").to_string(),
    }
}

/// 确认框的说明：要到终端操作的（[`AskKind::Approve`] 的 `terminal`）程序没给说明时写一句。
pub fn terminal_note(detail: String, terminal: bool) -> String {
    match terminal && detail.trim().is_empty() {
        true => tr("只能在终端中操作").to_string(),
        false => detail,
    }
}

/// 让人选一样的卡片（[`AskKind::Approve`] 的 `custom`）里选项怎么摆。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickShape {
    /// 输入框旁边的按钮：选项少、没有说明
    Buttons,
    /// 卡片里一行一项
    List,
    /// 卡片里排成一行的几档
    Row,
}

/// 选项怎么摆。列表、一行里不放「取消」（[`dismisses`]），它是输入框旁边的按钮。
pub fn pick_shape(kind: &AskKind) -> PickShape {
    const BUTTONS: usize = 3;
    let AskKind::Approve {
        choices,
        custom: true,
        terminal: false,
        row,
        ..
    } = kind
    else {
        return PickShape::Buttons;
    };
    let mut options = choices.iter().filter(|choice| !dismisses(choice));
    match *row {
        true => PickShape::Row,
        false if options.clone().count() > BUTTONS || options.any(|one| !one.detail.is_empty()) => {
            PickShape::List
        }
        false => PickShape::Buttons,
    }
}

/// 选它是什么都不选（取消、拒绝）。
pub fn dismisses(choice: &Choice) -> bool {
    matches!(choice.kind, ChoiceKind::Deny | ChoiceKind::Cancel)
}

/// 让人选一样的卡片里一个选项的说法：写它自己的，空着的按类别写；要到终端操作的，不选是「关闭」。
pub fn pick_label(choice: &Choice, terminal: bool) -> String {
    match choice.label.trim() {
        "" if terminal && dismisses(choice) => tr("关闭").to_string(),
        "" => choice_label(choice.kind, "", false),
        label => label.to_string(),
    }
}

/// 照画面按的键（[`crate::agent::Glimpse::keys`]）写在按钮上的字。
pub fn key_label(key: &str) -> String {
    match key {
        "up" => "↑".to_string(),
        "down" => "↓".to_string(),
        "left" => "←".to_string(),
        "right" => "→".to_string(),
        "enter" => tr("回车").to_string(),
        "esc" => "Esc".to_string(),
        "tab" => "Tab".to_string(),
        "space" => tr("空格").to_string(),
        key => key.to_uppercase(),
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

    /// 在等批准的是什么：记录里的那一条，没有的照提问里带的。
    pub fn wanted<'b>(&'b self, ask: &'b Ask) -> Option<&'b Body> {
        match self.item(&ask.item) {
            Some(item) => Some(&item.body),
            None => ask.what.as_deref(),
        }
    }

    /// 在等确认的事，写在「等待确认 · 」后面：运行什么、改哪个文件。
    pub fn ask_doing(&self, ask: &Ask) -> Option<String> {
        if aside(ask).is_some() {
            return None;
        }
        match self.wanted(ask)? {
            body if let Some(command) = command_of(body) => Some(tf!(
                "运行 {command}",
                command = command.lines().next().unwrap_or_default()
            )),
            Body::Edit { files, .. } => files
                .first()
                .map(|file| tf!("修改 {path}", path = short_path(&file.path, self.cwd))),
            Body::Tool {
                class: ToolClass::Fetch,
                target,
                ..
            } => Some(tf!("访问 {url}", url = target)),
            Body::Tool { name, .. } => Some(tf!("调用 {name}", name = tool_name(name))),
            _ => None,
        }
    }

    /// 确认框的标题：按要做的事说。让人选一样的（[`AskKind::Approve`] 的 `custom`）照原样写。
    pub fn ask_title(&self, ask: &Ask) -> String {
        match &ask.kind {
            AskKind::Approve {
                title,
                custom: true,
                terminal,
                ..
            } => {
                return match *terminal && title.is_empty() {
                    true => tr("终端正在等待操作").to_string(),
                    false => title.clone(),
                };
            }
            _ => {}
        }
        if let Some(said) = aside(ask) {
            return said.to_string();
        }
        match self.wanted(ask) {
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
                // 程序问的是整句话
                AskKind::Approve { title, .. } if title.ends_with(['?', '？']) => title.clone(),
                AskKind::Approve { title, .. } if !title.is_empty() => {
                    tf!("允许 {title}？", title = tool_name(title))
                }
                _ => tr("是否允许？").to_string(),
            },
        }
    }

    /// 程序给的说明，去掉只是重复要确认的路径、命令的（不用再写一遍）；命令不在会话的目录里运行的，先写在哪。
    pub fn told(&self, ask: &Ask, detail: &str) -> String {
        let mut kept: Vec<&str> = Vec::new();
        if !self.repeats(ask, detail) {
            let lines = detail.trim().lines();
            kept.extend(lines.filter(|line| line.trim().is_empty() || !self.repeats(ask, line)));
        }
        let (place, kept) = (self.elsewhere(ask).unwrap_or_default(), kept.join("\n"));
        [place.as_str(), kept.trim()].join("\n").trim().to_string()
    }

    /// 命令不在会话的目录里运行的，一句话写明在哪。
    fn elsewhere(&self, ask: &Ask) -> Option<String> {
        let Some(Body::Command { cwd, .. }) = self.wanted(ask) else {
            return None;
        };
        let plain = |path: &str| {
            let path = crate::dir::forward_slashes(path);
            match crate::dir::is_windows_path(&path) {
                true => path.trim_end_matches('/').to_lowercase(),
                false => path.trim_end_matches('/').to_string(),
            }
        };
        let here = matches!(cwd.as_str(), "" | "." | "./") || plain(cwd) == plain(self.cwd);
        (!here).then(|| tf!("在 {dir} 中运行", dir = short_path(cwd, self.cwd)))
    }

    fn repeats(&self, ask: &Ask, detail: &str) -> bool {
        let norm = |text: &str| text.trim().replace('\\', "/").to_lowercase();
        let detail = norm(detail);
        if detail.is_empty() {
            return true;
        }
        match self.wanted(ask) {
            Some(Body::Edit { files, .. }) => files.iter().any(|file| {
                let path = norm(&file.path);
                path == detail
                    || norm(&short_path(&file.path, self.cwd)) == detail
                    // 目录外面的文件，程序从会话的目录写起：`../../notes/a.txt`
                    || detail.starts_with("../") && climbed(&norm(self.cwd), &detail) == path
            }),
            Some(Body::Command { command, .. }) => norm(command) == detail,
            Some(Body::Tool { target, input, .. }) => {
                norm(target) == detail || norm(input) == detail
            }
            _ => false,
        }
    }
}

/// `../` 开头的路径从 `dir` 起往上走以后是哪儿。
fn climbed(dir: &str, path: &str) -> String {
    let mut parts: Vec<&str> = dir.trim_end_matches('/').split('/').collect();
    for part in path.split('/') {
        match part {
            ".." => drop(parts.pop()),
            part => parts.push(part),
        }
    }
    parts.join("/")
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

/// 模式的说明，照各家自己的客户端（程序表的 [`crate::program::Chat::mode_notes`]）；没写的用 [`MODES`]
/// 里的。返回的是译文的键（用 [`tr`] 写出来）。
pub fn mode_about(program: Program, id: &str) -> &'static str {
    (program.mode_note(id))
        .or_else(|| mode_text(id).map(|mode| mode.about))
        .unwrap_or("")
}

/// 「规划」拦不住的会话（[`crate::agent::Caps::loose`]）里它的说明。
pub const LOOSE_PLAN: &str = tr_key("先制定计划。规划时仍可能不经询问修改文件、运行命令。");

/// 会话里能选的模式（能力 `caps`）的说明。
pub fn mode_note(caps: &crate::agent::Caps, program: Program, id: &str) -> &'static str {
    match caps.loose && id == "plan" {
        true => LOOSE_PLAN,
        false => mode_about(program, id),
    }
}

/// 速度档的说明：程序给了就用程序的（Codex 的是英文），Claude 的快速模式没给，照它的说法写。`live`：在对话里换，
/// 程序会存成新会话的默认。
pub fn tier_detail(tier: &Tier, live: bool) -> String {
    let own = match (tier.detail.is_empty(), tier.id.as_str()) {
        (false, _) => tier.detail.as_str(),
        (true, "fast") => tr("输出更快，按额外用量计费。"),
        _ => "",
    };
    match (live, own.is_empty()) {
        (false, _) => own.to_string(),
        (true, true) => tr("同时改为新会话的默认速度").to_string(),
        (true, false) => format!("{own}\n{}", tr("同时改为新会话的默认速度")),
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
    use crate::agent::FileEdit;

    #[test]
    fn 发来的文件_不收进过程_在最后的算回答() {
        let file = |path: &str, size: u64, image: bool| SentFile {
            path: path.into(),
            size,
            image: image.then(crate::agent::Image::default),
        };
        let sent = |id: &str| {
            let files = vec![file("/w/a.html", 12_288, false), file("/w/b.png", 9, true)];
            item(
                id,
                Body::Sent {
                    text: "看".into(),
                    files,
                },
            )
        };
        let say = |id: &str| item(id, Body::Assistant { text: "好".into() });
        let user = item(
            "u",
            Body::User {
                text: "做".into(),
                images: Vec::new(),
            },
        );
        let end = item(
            "t",
            Body::Turn {
                ms: 1,
                outcome: TurnEnd::Done,
            },
        );
        let run = item(
            "c",
            Body::Command {
                command: "ls".into(),
                cwd: String::new(),
                detail: String::new(),
                output: String::new(),
                exit: Some(0),
                background: false,
            },
        );
        let turn = |items: &[Item]| match &blocks(items, false)[0] {
            Block::Turn(turn) => (turn.steps.len(), turn.kept.clone(), turn.answer.clone()),
            other => panic!("{other:?}"),
        };
        let items = [user.clone(), sent("s"), run.clone(), say("a"), end.clone()];
        assert_eq!(turn(&items), (1, vec![1], vec![3]));
        let items = [user, run, say("a"), sent("s"), end];
        assert_eq!(turn(&items), (1, vec![], vec![2, 3]));
        let Body::Sent { files, .. } = &items[3].body else {
            panic!()
        };
        let cards = sent_cards(files);
        assert_eq!((cards.len(), sent_images(files).len()), (1, 1));
        assert_eq!(
            (&*cards[0].name, &*cards[0].note),
            ("a.html", "HTML · 12 KB")
        );
        assert_eq!(cards[0].link, "kuai:p:0:0:/w/a.html");
    }

    fn think(id: &str, text: &str, folded: bool) -> Item {
        let text = text.into();
        item(id, Body::Reasoning { text, folded })
    }

    fn run(id: &str, command: &str) -> Item {
        item(
            id,
            Body::Command {
                command: command.into(),
                cwd: String::new(),
                detail: String::new(),
                output: String::new(),
                exit: Some(0),
                background: false,
            },
        )
    }

    fn todo(id: &str, states: &[TodoState]) -> Item {
        let one = |(nth, state): (usize, &TodoState)| Todo {
            text: format!("第 {} 步", nth + 1),
            state: *state,
        };
        let todos = states.iter().enumerate().map(one).collect();
        item(id, Body::Todo { todos })
    }

    /// 一条条画出来的各行写着什么；`active`：还在进行。
    fn said(items: &[Item], active: bool) -> Vec<(String, String)> {
        let body: Vec<usize> = (0..items.len()).collect();
        let steps = group(items, &body);
        let ctx = Ctx {
            items,
            cwd: "",
            asked: "",
        };
        let lines = live(items, &steps);
        let last = lines.len() - 1;
        (lines.iter().enumerate())
            .map(|(at, line)| match line {
                Live::One(at) => ctx.step_line(&steps[*at]),
                Live::Run(run) => ctx.run_line(&steps, run, active && at == last),
            })
            .map(|line| (line.verb, line.target))
            .collect()
    }

    fn pair(verb: &str, target: &str) -> (String, String) {
        (verb.to_string(), target.to_string())
    }

    #[test]
    fn 写给模型自己看的思考_只写两个字_和连着的工具合成一行() {
        let (a, b) = (think("a", "First, look.", true), think("b", "Then.", true));
        assert!(folded(&a) && !titled(&a) && !folded(&think("c", "先看。", false)));
        assert_eq!(said(std::slice::from_ref(&a), true), [pair("思考", "")]);
        assert_eq!(said(&[a.clone(), b.clone()], false), [pair("思考", "")]);
        // 和工具连着的不算做了什么
        let items = [a.clone(), run("c", "npm test"), b.clone()];
        assert_eq!(said(&items, true), [pair("运行", "npm test")]);
        let items = [a, run("c", "npm test"), b, run("d", "ls")];
        assert_eq!(said(&items, false), [pair("", "运行 2 条命令")]);
    }

    #[test]
    fn 步骤清单_跳过的不算总数_和别的工具连着时不提它() {
        use TodoState::{Active, Done, Failed, Pending, Skipped};
        let all = [Done, Skipped, Failed, Active, Pending];
        let list = todo("a", &all);
        let Body::Todo { todos } = &list.body else {
            panic!()
        };
        assert_eq!(
            progress(todos),
            Progress {
                count: "1/4".into(),
                now: "第 4 步".into(),
                note: "1 项已跳过，1 项失败".into(),
                going: true,
            }
        );
        let Body::Todo { todos } = todo("b", &[Done, Failed, Skipped]).body else {
            panic!()
        };
        assert!(!progress(&todos).going, "没有还没做的了");

        let (one, two) = (todo("a", &[Active, Pending]), todo("b", &[Done, Active]));
        let lists = [one.clone(), two.clone()];
        assert_eq!(said(&lists, false), [pair("步骤", "1/2 · 第 2 步")]);
        let items = [one.clone(), run("c", "npm test"), two.clone()];
        assert_eq!(said(&items, false), [pair("运行", "npm test")]);
        let items = [one, run("c", "npm test"), two, run("d", "ls")];
        assert_eq!(said(&items, false), [pair("", "运行 2 条命令")]);
    }

    #[test]
    fn 只有小标题的思考_和连着的工具合成一行() {
        let think = |id: &str, text: &str| think(id, text, false);
        let (a, b) = (think("a", "**先看配置**"), think("b", "**再改端口**"));
        // 只有思考的：正在想的写最新的一句，过去了的连着写
        let items = [a.clone(), b.clone()];
        assert_eq!(said(&items, true), [pair("思考", "再改端口")]);
        assert_eq!(said(&items, false), [pair("思考", "先看配置 · 再改端口")]);
        // 夹着一次工具调用的写它；几次的写摘要，思考不算进去
        let items = [a.clone(), run("c", "npm test"), b.clone()];
        assert_eq!(said(&items, true), [pair("思考", "再改端口")]);
        assert_eq!(said(&items, false), [pair("运行", "npm test")]);
        let items = [run("c", "npm test"), b.clone(), run("d", "npm run build")];
        assert_eq!(said(&items, false), [pair("", "运行 2 条命令")]);
        // 有正文的思考照样自己一段
        let whole = think("e", "**先看配置**\n\n端口写在两处。");
        assert!(titled(&a) && !titled(&whole) && !titled(&run("c", "ls")));
        let items = [run("c", "npm test"), whole, run("d", "ls")];
        assert_eq!(said(&items, false).len(), 3);
    }

    #[test]
    fn 思考写成一行_标题连着写() {
        assert_eq!(gist("**Checking DHCP**"), "Checking DHCP");
        let titles = "**Defining extraction**\n\n**Verifying text**\n";
        assert_eq!(gist(titles), "Defining extraction · Verifying text");
        assert_eq!(gist("**先看配置**\n\n再改。"), "先看配置");
        assert_eq!(gist("## 核对\n\n正文"), "核对");
        assert_eq!(
            gist("The `run` helper is **odd**; reading it again."),
            "The run helper is odd; reading it again."
        );
        assert_eq!(gist("**a** 和 **b**"), "a 和 b");
        assert_eq!(gist("  "), "");
    }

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
                images: Vec::new(),
                sub: None,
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
        assert_eq!(turn.edits, vec![4, 5]);
        let changes = changes(&items, &turn.edits);
        assert_eq!(changes.len(), 2);
        assert_eq!((changes[0].added, changes[0].removed), (1, 1));
    }

    #[test]
    fn 没有回答的一轮_做完了也不折() {
        let spread = |items: &[Item]| match blocks(items, false).as_slice() {
            [Block::Turn(turn)] => turn.spread(),
            other => panic!("{other:?}"),
        };
        assert!(spread(&[user("u1"), read("r1"), turn("k1", 300)]));
        assert!(!spread(&[
            user("u1"),
            read("r1"),
            text("t1", "好"),
            turn("k1", 300)
        ]));
        // 什么都没做、停下来的照旧写一行「用时」「已停止」
        assert!(!spread(&[user("u1"), turn("k1", 300)]));
        let stopped = Body::Turn {
            ms: 300,
            outcome: TurnEnd::Stopped,
        };
        assert!(!spread(&[user("u1"), read("r1"), item("k1", stopped)]));
    }

    #[test]
    fn 展开的过程里连着的几步也并成一行_整个过程就是一段的摊开() {
        let run = |id: &str| {
            let body = Body::Command {
                command: "ls".into(),
                cwd: String::new(),
                output: String::new(),
                exit: Some(0),
                detail: String::new(),
                background: false,
            };
            item(id, body)
        };
        let say = |id: &str| item(id, Body::Assistant { text: "好".into() });
        let items = vec![say("a"), run("b"), run("c"), say("d"), run("e")];
        let steps = |to: usize| (0..to).map(Step::One).collect::<Vec<_>>();
        assert_eq!(
            unfolded(&items, &steps(5)),
            [
                Live::One(0),
                Live::Run(vec![1, 2]),
                Live::One(3),
                Live::One(4)
            ]
        );
        assert_eq!(
            unfolded(&items[1..3], &steps(2)),
            [Live::One(0), Live::One(1)]
        );
    }

    #[test]
    fn 命令写说明_没有说明的写命令_一段里正在做的露出来() {
        let run = |id: &str, detail: &str, status: ItemStatus| Item {
            status,
            ..item(
                id,
                Body::Command {
                    command: "cargo test".into(),
                    cwd: String::new(),
                    detail: detail.into(),
                    output: String::new(),
                    exit: None,
                    background: false,
                },
            )
        };
        let mut items = vec![
            run("c1", "跑测试", ItemStatus::Done),
            run("c2", "", ItemStatus::Done),
            run("c3", "看结果", ItemStatus::Running),
        ];
        let steps = [Step::One(0), Step::One(1), Step::One(2)];
        let look = |items: &[Item], run: Option<bool>, at: usize| {
            let ctx = Ctx {
                items,
                cwd: "",
                asked: "",
            };
            let line = match run {
                Some(active) => ctx.run_line(&steps, &[0, 1, 2], active),
                None => ctx.item_line(at),
            };
            (line.verb, line.target, line.mono)
        };
        let want = |verb: &str, target: &str, mono: bool| (verb.into(), target.into(), mono);
        assert_eq!(look(&items, None, 0), want("", "跑测试", false));
        assert_eq!(look(&items, None, 1), want("运行", "cargo test", true));
        assert_eq!(
            look(&items, Some(true), 0),
            want("正在运行", "看结果", false)
        );
        // 不是最后一段的、都做完了的写摘要，不再写几步
        assert_eq!(
            look(&items, Some(false), 0),
            want("", "运行 3 条命令", false)
        );
        items[2].status = ItemStatus::Done;
        assert_eq!(
            look(&items, Some(true), 0),
            want("", "运行 3 条命令", false)
        );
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
        assert!(turn.answer.is_empty() && turn.edits.is_empty());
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
            item("n1", Body::notice("已换模型", false)),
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
        // 插话以前的那一段还在这一轮里：不分回答，不折起来
        assert_eq!(
            (first.end, first.steps.clone()),
            (End::Open, vec![Step::One(1)])
        );
        assert!(first.end.spread() && first.answer.is_empty());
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
    fn 最近一句话以后的过程先展开着_说了下一句才折() {
        let fresh = |items: &[Item]| -> Vec<bool> {
            (blocks(items, false).iter())
                .filter_map(|block| match block {
                    Block::Turn(turn) => Some(turn.fresh),
                    Block::Plain(_) => None,
                })
                .collect()
        };
        let mut items = vec![
            user("u1"),
            read("r1"),
            text("t1", "等它跑完"),
            turn("k1", 900),
        ];
        assert_eq!(fresh(&items), [true]);
        // 后台任务叫醒，自己接着干：前面的不折
        items.extend([
            item("n1", Body::notice("后台任务有了结果", false)),
            read("r2"),
            text("t2", "好了"),
            turn("k2", 300),
        ]);
        assert_eq!(fresh(&items), [true, true]);
        // 闲着时说了下一句：前面的都折；干活时插的话不算
        items.extend([user("u2"), read("r3")]);
        assert_eq!(fresh(&items), [false, false, true]);
        items.extend([user("u3"), read("r4"), text("t3", "好"), turn("k3", 300)]);
        assert_eq!(fresh(&items), [false, false, true, true]);
        items.push(user("u4"));
        assert_eq!(fresh(&items), [false, false, false, false, true]);
    }

    #[test]
    fn 插过话的一轮_几段改的文件都列在最后() {
        let mut items = vec![
            user("u1"),
            edit("e1", "/w/a.rs"),
            user("u2"),
            edit("e2", "/w/a.rs"),
            edit("e3", "/w/b.rs"),
        ];
        let edits = |items: &[Item], live: bool| -> Vec<Vec<usize>> {
            (blocks(items, live).into_iter())
                .filter_map(|block| match block {
                    Block::Turn(turn) => Some(turn.edits),
                    Block::Plain(_) => None,
                })
                .collect()
        };
        // 还在进行：不列
        assert_eq!(edits(&items, true), [Vec::<usize>::new(), vec![]]);
        // 程序退出了：照样列
        assert_eq!(edits(&items, false), [vec![], vec![1, 3, 4]]);
        items.extend([turn("k1", 900), user("u3"), text("t1", "好"), turn("k2", 9)]);
        assert_eq!(edits(&items, false), [vec![], vec![1, 3, 4], vec![]]);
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
                images: Vec::new(),
                sub: None,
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
    fn 结果带图的读取自己一行() {
        let mut shot = read("r2");
        if let Body::Tool { images, .. } = &mut shot.body {
            images.push(crate::agent::Image {
                id: "u1:0".into(),
                mime: "image/png".into(),
                name: String::new(),
            });
        }
        let items = [read("r1"), shot, read("r3"), read("r4")];
        assert_eq!(
            group(&items, &[0, 1, 2, 3]),
            vec![
                Step::Reads(vec![0]),
                Step::Reads(vec![1]),
                Step::Reads(vec![2, 3])
            ]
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
                images: Vec::new(),
                sub: None,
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
            what: None,
            later: false,
            screen: None,
            kind: AskKind::Approve {
                title: "commandExecution".into(),
                detail: "cat README.md".into(),
                choices: Vec::new(),
                custom: false,
                terminal: false,
                code: false,
                row: false,
            },
        };
        assert_eq!(ctx.ask_title(&ask), "允许运行命令？");
        assert_eq!(ctx.ask_doing(&ask).as_deref(), Some("运行 cat README.md"));
        assert_eq!(ctx.told(&ask, "cat README.md"), "");
        // 只去掉重复的那一行，提醒留着
        assert_eq!(
            ctx.told(&ask, "cat README.md\nRuns in ~/work"),
            "Runs in ~/work"
        );
        assert_eq!(ctx.waiting_line(0).target, "cat README.md");
        assert_eq!(command_of(&items[0].body), Some("cat README.md"));
        // 不在会话的目录里运行的写明在哪
        let there = |cwd: &str, detail: &str| {
            let command = Body::Command {
                command: "cat README.md".into(),
                cwd: cwd.into(),
                detail: String::new(),
                output: String::new(),
                exit: None,
                background: false,
            };
            let ask = Ask {
                item: String::new(),
                what: Some(Box::new(command)),
                ..ask.clone()
            };
            ctx.told(&ask, detail)
        };
        assert_eq!(there("/w/", "cat README.md"), "");
        assert_eq!(there(".", "cat README.md"), "");
        assert_eq!(there("/w/web", "cat README.md"), "在 web 中运行");
        assert_eq!(there("/other", "看一下"), "在 /other 中运行\n看一下");
        // 让人选一样的（登录、打开链接）：标题照原样写，不套「允许…？」
        let login = Ask {
            id: "login-1".into(),
            item: String::new(),
            what: None,
            later: false,
            screen: None,
            kind: AskKind::Approve {
                title: "Qwen Code 需要登录".into(),
                detail: String::new(),
                choices: Vec::new(),
                custom: true,
                terminal: false,
                code: false,
                row: false,
            },
        };
        assert_eq!(ctx.ask_title(&login), "Qwen Code 需要登录");
    }

    #[test]
    fn 要批准的事记录里没有_照提问里带的写() {
        let ctx = Ctx {
            items: &[],
            cwd: "/w",
            asked: "",
        };
        let ask = |title: &str, what: Option<Body>| Ask {
            id: "a1".into(),
            item: String::new(),
            what: what.map(Box::new),
            later: false,
            screen: None,
            kind: AskKind::Approve {
                title: title.into(),
                detail: "npm publish".into(),
                choices: Vec::new(),
                custom: false,
                terminal: false,
                code: false,
                row: false,
            },
        };
        let text = |ask: &Ask| {
            let (text, command) = wanted_text(ctx.wanted(ask)?)?;
            Some((text.to_string(), command))
        };

        let command = Body::Command {
            command: "npm publish".into(),
            cwd: String::new(),
            detail: String::new(),
            output: String::new(),
            exit: None,
            background: false,
        };
        let run = ask(
            "Would you like to run the following command?",
            Some(command),
        );
        assert_eq!(ctx.ask_title(&run), "允许运行命令？");
        assert_eq!(ctx.ask_doing(&run).as_deref(), Some("运行 npm publish"));
        assert_eq!(text(&run), Some(("npm publish".into(), true)));
        assert_eq!(ctx.told(&run, "npm publish"), "");

        let tool = Body::Tool {
            class: ToolClass::Mcp,
            name: "mcp__fake__Delete Rows".into(),
            target: String::new(),
            detail: String::new(),
            input: "table: users".into(),
            output: String::new(),
            images: Vec::new(),
            sub: None,
        };
        let call = ask("mcp__fake__Delete Rows", Some(tool));
        assert_eq!(ctx.ask_title(&call), "允许调用 fake · Delete Rows？");
        let doing = ctx.ask_doing(&call);
        assert_eq!(doing.as_deref(), Some("调用 fake · Delete Rows"));
        assert_eq!(text(&call), Some(("table: users".into(), false)));

        let files = vec![FileEdit::new("/w/new.md", EditOp::Add, Vec::new())];
        let output = String::new();
        let edit = ask("", Some(Body::Edit { files, output }));
        assert_eq!(ctx.ask_title(&edit), "允许新建 new.md？");
        assert_eq!(text(&edit), None);
        // 说明里只有要改的那个文件：不再写一遍，写法不一样也认得
        let away = Ctx {
            items: &[],
            cwd: "C:\\Work\\repo\\web",
            asked: "",
        };
        let files = vec![FileEdit::new(
            "c:/work/notes/a.txt",
            EditOp::Add,
            Vec::new(),
        )];
        let output = String::new();
        let outside = ask("", Some(Body::Edit { files, output }));
        assert_eq!(away.told(&outside, "..\\..\\notes\\a.txt"), "");
        assert_eq!(
            away.told(&outside, "..\\..\\notes\\a.txt\nOutside the project"),
            "Outside the project"
        );
        assert_eq!(away.told(&outside, "..\\notes\\a.txt"), "..\\notes\\a.txt");

        // 说不准是什么的：程序问的整句话照原样，别的套上「允许…？」
        let other = ask("Do you want to approve network access?", None);
        assert_eq!(
            ctx.ask_title(&other),
            "Do you want to approve network access?"
        );
        assert_eq!(ctx.ask_title(&ask("Tool use", None)), "允许 Tool use？");
        assert_eq!(ctx.ask_doing(&other), None);
    }

    #[test]
    fn 出错先写原因_能处理的给按钮() {
        let failure = |fail: Fail, retries: u32| Body::Error {
            text: "API Error: 529 overloaded_error".into(),
            text_en: String::new(),
            fail,
            retries,
            limit: String::new(),
            resets: None,
        };
        let title = |body: &Body| error_title(body, Program::CLAUDE, "Claude");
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
        assert_eq!(fold_label(End::Failed(12_000)), "失败 · 12 秒");
        assert_eq!(fold_label(End::Failed(40)), "失败");
        assert_eq!(fold_label(End::Done(0)), "已完成");
        // 最下面一行：结束那条记着几点；没记的照最后一条
        let _mine = crate::zone::scoped("Asia/Shanghai");
        let label = |end: Option<u64>, last: u64| {
            let marker = Item {
                end,
                ..turn("t", 900)
            };
            let said = Item {
                id: "a".into(),
                at: last,
                body: Body::Assistant { text: "好".into() },
                ..Default::default()
            };
            let blocks = blocks(&[said, marker], false);
            let [Block::Turn(turn)] = &blocks[..] else {
                panic!("{blocks:?}");
            };
            // 2027-01-01 00:10 上海
            end_label(turn, 1_798_733_400)
        };
        assert_eq!(label(Some(1_798_733_340_000), 0), "00:09 完成");
        assert_eq!(label(Some(0), 1_798_732_800_000), "00:00 完成");
        assert_eq!(label(None, 0), "", "不知道几点的不写");
        assert_eq!(
            error_title(&failure(Fail::Auth, 0), Program::OTHER, "Qwen Code").as_deref(),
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
    }

    #[test]
    fn 压缩_用量上限的说法() {
        assert_eq!(
            compacted_note(Some(412_000), Some(19_000)),
            "对话已压缩 · 上下文 412k → 19k"
        );
        assert_eq!(compacted_note(None, Some(19_000)), "对话已压缩");
        let time = |at: u64| format!("t{at}");
        assert_eq!(
            limit_line("7d", Some(100), time),
            "已达到本周用量上限 · t100 重置"
        );
        assert_eq!(limit_line("", None, time), "已达到用量上限");
    }

    #[test]
    fn 选项的说法() {
        assert_eq!(choice_label(ChoiceKind::Allow, "", false), "批准");
        assert_eq!(choice_label(ChoiceKind::Cancel, "", false), "取消");
        // 要到终端操作的：程序没给说明时写一句
        assert_eq!(terminal_note(String::new(), true), "只能在终端中操作");
        assert_eq!(terminal_note("说明".into(), true), "说明");
        assert_eq!(terminal_note(String::new(), false), "");
        assert!(choice_label(ChoiceKind::Always, "npm test", false).contains("npm test"));
        let two = "kubectl set * and kubectl rollout * commands in /home/dev/projects/infra";
        assert!(choice_label(ChoiceKind::Always, two, false).ends_with(two));
        let long = choice_label(ChoiceKind::Session, &"a".repeat(400), false);
        assert!(long.chars().count() < 200);
        // 程序照自己的话列的，菜单里写全，主按钮上短一些
        let own = "No, and always deny commands that start with 'echo hi' in this conversation";
        assert_eq!(choice_label(ChoiceKind::Other, own, false), own);
        let main = |kind, label: &str| main_label(&Choice::new("", kind, label));
        assert_eq!(main(ChoiceKind::Allow, own), "批准");
        assert_eq!(main(ChoiceKind::Other, ""), "批准");
        let short = main(ChoiceKind::Other, own);
        assert_eq!(short, "No, and always d… 'echo hi' in this conversation");
    }
}
