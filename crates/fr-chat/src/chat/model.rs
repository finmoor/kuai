//! 对话页的排法（照 T3 Code 的 `MessagesTimeline.logic.ts`）：会话的条目（[`Item`]）分成一轮轮。
//!
//! - 用户的一句话带起一轮；干活时插的话也另起一轮，前一段按结束了的画。
//! - 结束了的一轮：过程（工具、中间的话、思考）折成一行「用时 …」，下面是计划、最后的回答和这一轮
//!   改了的文件。进行中的一轮：过程照常列出，连着的几次工具调用只露最新的一步。
//! - 连着的几次读取、搜索合成一行，连着的几次改文件合成一行。
//! - 一轮外的提示、出错单独一行。

use std::hash::{DefaultHasher, Hash, Hasher};

use fr_core::agent::{Body, EditOp, Hunk, Item, ItemStatus, ToolClass, TurnEnd};
use fr_core::i18n::tr;
use fr_core::tf;

/// 过程里的一行：一条，或者连着的几条读取、改文件合成一行（值是条目在 `items` 里的位置）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    One(usize),
    Reads(Vec<usize>),
    Edits(Vec<usize>),
}

impl Step {
    pub(crate) fn items(&self) -> &[usize] {
        match self {
            Step::One(at) => std::slice::from_ref(at),
            Step::Reads(list) | Step::Edits(list) => list,
        }
    }

    pub(crate) fn first(&self) -> usize {
        self.items()[0]
    }

    /// 是工具调用：进行中的一轮里连着的几行合成一段。
    pub(crate) fn is_tool(&self, items: &[Item]) -> bool {
        match self {
            Step::One(at) => is_tool(&items[*at]),
            Step::Reads(_) | Step::Edits(_) => true,
        }
    }
}

/// 一轮怎么结束的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum End {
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
pub(crate) struct Turn {
    /// 带起它的那句话
    pub(crate) head: Option<usize>,
    pub(crate) steps: Vec<Step>,
    /// 结束了的一轮里提出的计划：不折起来
    pub(crate) plans: Vec<usize>,
    /// 最后的回答、出错（结束了的一轮才分）
    pub(crate) answer: Vec<usize>,
    pub(crate) end: End,
}

impl Turn {
    /// 这一轮的第一条（折叠行、改动这些现算的行的 key 从它来）。
    pub(crate) fn first(&self) -> Option<usize> {
        self.head
            .or_else(|| self.steps.first().map(Step::first))
            .or_else(|| self.plans.first().copied())
            .or_else(|| self.answer.first().copied())
    }

    /// 过程里调用了几次工具。
    pub(crate) fn tools(&self, items: &[Item]) -> usize {
        self.steps
            .iter()
            .flat_map(Step::items)
            .filter(|&&at| is_tool(&items[at]))
            .count()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Block {
    /// 一轮外的一条：提示、出错
    Plain(usize),
    Turn(Turn),
}

/// 工具调用：命令、改文件、读取搜索、别的工具、待办。
pub(crate) fn is_tool(item: &Item) -> bool {
    matches!(
        item.body,
        Body::Command { .. } | Body::Edit { .. } | Body::Tool { .. } | Body::Todo { .. }
    )
}

/// 读取、搜索这类：连着的合成一行。
pub(crate) fn is_read(item: &Item) -> bool {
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
pub(crate) fn blocks(items: &[Item], live: bool) -> Vec<Block> {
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
pub(crate) fn group(items: &[Item], body: &[usize]) -> Vec<Step> {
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
pub(crate) enum Live {
    One(usize),
    Run(Vec<usize>),
}

pub(crate) fn live(items: &[Item], steps: &[Step]) -> Vec<Live> {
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
pub(crate) struct FileChange {
    pub(crate) path: String,
    pub(crate) op: EditOp,
    pub(crate) hunks: Vec<Hunk>,
    pub(crate) added: u32,
    pub(crate) removed: u32,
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
pub(crate) fn has_changes(items: &[Item], steps: &[Step]) -> bool {
    done_edits(items, steps)
        .any(|item| matches!(&item.body, Body::Edit { files, .. } if !files.is_empty()))
}

/// 这一轮改了的文件，按头一次改它的先后。
pub(crate) fn changes(items: &[Item], steps: &[Step]) -> Vec<FileChange> {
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
pub(crate) fn sig(item: &Item) -> u64 {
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
        Body::Plan { text } | Body::Error { text } => (6u8, text.len()).hash(&mut h),
        Body::Notice { text, warn } => (7u8, text.len(), warn).hash(&mut h),
        Body::Turn { ms, outcome } => (8u8, ms, outcome).hash(&mut h),
        Body::Unknown => 9u8.hash(&mut h),
    }
    h.finish()
}

/// 结束了的一轮折起来的那一行：「用时 1 分 12 秒」「已停止」「失败」；没写怎么结束的写几步。
pub(crate) fn fold_label(end: End, tools: usize) -> String {
    match end {
        End::Done(ms) => tf!("用时 {time}", time = duration_label(ms)),
        End::Stopped(_) => tr("已停止").to_string(),
        End::Failed(_) => tr("失败").to_string(),
        End::Running | End::Open => match tools {
            0 => String::new(),
            n => tf!("{n} 步", n = n.to_string()),
        },
    }
}

/// 用时：「6.2 秒」「42 秒」「1 分 05 秒」（十秒以上和任务页的写法一样）。
pub(crate) fn duration_label(ms: u64) -> String {
    match ms / 1000 {
        secs @ 0..10 => tf!("{s} 秒", s = format!("{}.{}", secs, ms % 1000 / 100)),
        secs => fr_core::task_text::duration(secs),
    }
}

/// 路径在工作目录下面的只写相对的。
pub(crate) fn short_path(path: &str, cwd: &str) -> String {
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
pub(crate) fn model_label(model: &str) -> String {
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
pub(crate) fn tokens_label(n: u64) -> String {
    match n {
        0..1000 => n.to_string(),
        1000..1_000_000 => format!("{}k", (n + 500) / 1000),
        _ => format!("{:.1}M", n as f64 / 1_000_000.),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::agent::{FileEdit, Todo};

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
}
