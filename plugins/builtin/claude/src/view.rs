//! 认画面：一屏字 → 是哪种界面、在不在干活、输入框里的字、提问、状态行。纯函数；认不出就说认不出。
//!
//! 画面的规则在 `fr_core::term_text` 的 `claude_*`（确认框、转圈的那一行、输入框、状态行），这里把
//! 它们的结果拼成协议里的回答。

use fr_core::task::EFFORTS;
use fr_core::term_text::{self, Prompt, Row, cells, rejoin, width};
use fr_plugin::proto::{
    AsideView, AskChoice, AskView, Draft, DraftState, Line, Mate, Mates, Nav, Panel, PanelOption,
    Presence, Progress, Screen, ScreenKind, Status, Tri, View,
};
use sha2::{Digest, Sha256};

use crate::launch::unified_mode;

/// 压缩对话时转圈那一行写的
const COMPACTING: &str = "Compacting conversation";
/// 干活时底下写的（能打断）
const INTERRUPT: &str = "esc to interrupt";

/// 提问没画全的，程序在提示行上面写着的那一行。
struct Clipped {
    /// 在第几行
    at: usize,
    /// 顶上滚出去了几行：`↑ 44 more lines`
    lines: u16,
    /// 屏幕矮，收起来了几个选项：`+3 more options`、`↑ 2 more lines · +3 more options`；批准工具调用的不写几个，
    /// 露出来的最后一项前面是 `↓`
    folded: bool,
}

fn clipped(rows: &[Row]) -> Option<Clipped> {
    let end = rows.iter().rposition(|row| !row.text.trim().is_empty())? + 1;
    let more = |text: &str, what: &str| -> Option<u16> {
        let text = text.strip_suffix('s').unwrap_or(text);
        text.strip_suffix(what)?.parse().ok()
    };
    let (at, lines, folded) = (end.saturating_sub(4)..end).find_map(|at| {
        let (mut lines, mut folded) = (0, false);
        for part in rows[at].text.trim().split(" · ") {
            match part.strip_prefix("↑ ") {
                Some(rest) => lines = more(rest, " more line")?,
                None => folded = more(part.strip_prefix('+')?, " more option")? > 0,
            }
        }
        Some((at, lines, folded))
    })?;
    let last = rows[..at].iter().rev().take(PICK_ROWS).any(|row| {
        let rest = row.text.trim_start().strip_prefix("↓ ");
        rest.and_then(|rest| rest.split_once(". "))
            .is_some_and(|(number, _)| number.parse::<u8>().is_ok())
    });
    Some(Clipped {
        at,
        lines,
        folded: folded || last,
    })
}

/// 露出来的最后一项连同它的说明最多占几行：「不再询问」的那项写着整条命令，窄窗口里有十几行
const PICK_ROWS: usize = 24;

pub fn view(screen: &Screen) -> View {
    let to_rows = |lines: &[Line]| -> Vec<Row> {
        (lines.iter())
            .map(|line| Row {
                text: line.text.clone(),
                wraps: line.wraps,
                faint: line.faint,
            })
            .collect()
    };
    let mut rows = to_rows(&screen.lines);
    let Some(cut) = clipped(&rows) else {
        return look(rows, screen.cols);
    };
    // 这一行不是提问里的字
    rows[cut.at].text.clear();
    let mut over = to_rows(&screen.over);
    // 补上来的头一行正好是框顶上的线才对得上（别的是重画过、改过大小）。选项收起来了的补不全
    let fits = !cut.folded && (screen.kept || over.len() == usize::from(cut.lines));
    if fits && over.first().is_some_and(|row| rule(&row.text)) {
        over.append(&mut rows);
        let mut view = look(over, screen.cols);
        // 行号照屏幕上的
        let above = screen.over.len() as u16;
        view.noise = (view.noise.iter())
            .filter(|[_, to]| *to >= above)
            .map(|[from, to]| [from.saturating_sub(above), to - above])
            .collect();
        return view;
    }
    let mut view = look(rows, screen.cols);
    if screen.over.is_empty() {
        view.above = cut.lines;
    }
    view.folded |= cut.folded;
    view.noise.push([cut.at as u16; 2]);
    // 补不上：认得是在问什么，只是没读全，请人到终端答
    let part = cut.folded && view.ask.kind != "dialog";
    if view.screen == ScreenKind::Ask && (part || view.ask.state == Presence::Unknown) {
        view.screen = ScreenKind::Terminal;
        let title = match view.ask.kind == "question" {
            true => view.ask.title.clone(),
            false => view.ask.detail.clone(),
        };
        view.ask = dialog(title, true);
    }
    view
}

/// 要到终端操作的对话框：只说有这么个东西，`esc` 是按 Esc 能不能关掉。
fn dialog(title: String, esc: bool) -> AskView {
    AskView {
        state: Presence::Present,
        mark: digest(["dialog", title.as_str()].into_iter()),
        kind: "dialog".into(),
        title,
        complete: true,
        choices: match esc {
            true => vec![AskChoice {
                id: "cancel".into(),
                kind: "cancel".into(),
                key: "esc".into(),
                ..AskChoice::default()
            }],
            false => Vec::new(),
        },
        ..AskView::default()
    }
}

fn look(mut rows: Vec<Row>, cols: u16) -> View {
    // 选单画在输入框上方：照没有输入框的认，它下面的都不依据
    if let Some(foot) = overhead(&rows, cols.into()) {
        let end = rows.len();
        rows.truncate(foot + 1);
        let mut view = look(rows, cols);
        view.noise.push([foot as u16 + 1, end as u16 - 1]);
        return view;
    }
    let mut view = View::default();

    // 转圈的那一行（计时、token 数一直在变）和它下面的提示行：判断不依据它们。认出了输入框、确认框
    // 的，框以上的行都不依据（见下）
    let end = (rows.iter().rposition(|row| !row.text.trim().is_empty())).map_or(0, |last| last + 1);
    let spinner_row = (end.saturating_sub(24)..end)
        .rev()
        .find(|&at| spinner_like(&rows[at].text));
    if let Some(at) = spinner_row {
        let tip = (rows.get(at + 1)).is_some_and(|row| row.text.trim_start().starts_with('⎿'));
        view.noise.push([at as u16, (at + usize::from(tip)) as u16]);
    }
    if let Some(shown) = transcript(&rows, end) {
        return shown;
    }
    let spinner = spinner_row.and_then(|at| term_text::claude_spinner(&rows[at..=at]));
    let interruptible = (rows[end.saturating_sub(12)..end].iter())
        .any(|row| row.text.to_lowercase().contains(INTERRUPT));

    if let Some(mut shown) = aside(&rows, end) {
        if spinner.is_some() || interruptible {
            shown.busy = Tri::Yes;
        }
        return shown;
    }

    // 提问、确认计划：也是编号的选项加「esc to cancel」，先于一般的确认框认
    let cols = usize::from(cols);
    let quoted = quoted(&rows);
    let asked = || question(&rows, end, cols).or_else(|| plan(&rows, end, cols));
    if let Some((top, ask)) = (!quoted).then(asked).flatten() {
        view.screen = ScreenKind::Ask;
        view.busy = Tri::No;
        above(&mut view, top);
        view.ask = ask;
        return view;
    }
    let framed = framed(&rows, end);
    if let Some(top) = framed
        && let Some(title) = short(&rows, top, end, cols)
    {
        above(&mut view, top);
        let more = (top + 1..end).filter(|&at| more(&rows[at].text));
        view.noise.extend(more.map(|at| [at as u16; 2]));
        view.folded = true;
        view.screen = ScreenKind::Terminal;
        view.hint = OPEN.into();
        view.ask = dialog(title, true);
        view.panel = panel(&rows, end).map(|(_, panel)| panel);
        return view;
    }
    // 样子没见过的提问（带预览的）不当成批准工具调用，照对话框请人到终端
    let prompt = term_text::claude_prompt(&rows).filter(|prompt| {
        !quoted
            && !(prompt.head.first()).is_some_and(|head| head.starts_with("Ask ") && head.len() > 4)
    });
    if let Some(prompt) = prompt {
        view.screen = ScreenKind::Ask;
        view.busy = Tri::No;
        view.ask = ask(&prompt, cols);
        // 框顶的实线以上：对话、别人画的行
        // 问话可能折了行，照最后一行找
        let question = rows.iter().rposition(|row| {
            let text = row.text.trim();
            text.ends_with(['?', '？']) && prompt.question.ends_with(text)
        });
        if let Some(top) =
            question.and_then(|at| rows[..at].iter().rposition(|row| rule(&row.text)))
        {
            above(&mut view, top);
        }
        return view;
    }
    view.ask.state = Presence::None;

    match term_text::claude_input_typed(&rows) {
        Some(text) => {
            view.screen = ScreenKind::Input;
            view.can_send = true;
            // 输入框顶上的线以上：对话、转圈的那一行、用户装的 mod 画的行（各人不同，一直在变）。
            // 判断只依据输入框和它底下的状态行
            if let Some(top) = term_text::claude_input_top(&rows) {
                above(&mut view, top);
            }
            view.push = push(&rows[..end]);
            view.mates = mates(&rows[..end]);
            // 屏幕太矮没画列表：至少知道不是主对话
            if let (None, Some(name)) = (&view.mates, term_text::claude_input_mate(&rows)) {
                let mate = Mate {
                    name: name.to_string(),
                    shown: true,
                    ..Mate::default()
                };
                view.mates = Some(Mates {
                    rows: vec![mate],
                    ..Mates::default()
                });
            }
            view.draft = draft(text);
            // 框放不下：只看得见一截
            if view.draft.state == DraftState::Text && term_text::claude_input_clipped(&rows) {
                view.draft.state = DraftState::Partial;
            }
            view.busy = match spinner.is_some() || interruptible {
                true => Tri::Yes,
                false => Tri::No,
            };
            if view.busy == Tri::Yes {
                let compacting = spinner_row.is_some_and(|at| rows[at].text.contains(COMPACTING));
                view.progress = Some(Progress {
                    secs: spinner.map(|spinner| spinner.secs),
                    why: match compacting {
                        true => "compact".into(),
                        false => "work".into(),
                    },
                    what: retrying(&rows[..end]),
                });
            }
            view.status = Status {
                model: banner_model(&rows),
                effort: term_text::claude_effort(&rows).map(str::to_string),
                // 对不上统一的五个的不给
                mode: (term_text::claude_mode(&rows))
                    .and_then(unified_mode)
                    .map(str::to_string),
                tier: None,
            };
        }
        None => {
            // 程序的菜单（一列选项选一个）：和确认框一样出成提问
            let found = menu(&rows, end, cols).or_else(|| trust(&rows, end, cols));
            if let Some(menu) = found {
                view.screen = ScreenKind::Ask;
                view.busy = Tri::No;
                above(&mut view, menu.top);
                view.ask = menu_ask(&menu);
                return view;
            }
            view.ask.state = Presence::Unknown;
            // 换模型、思考深度的面板：kuaid 替人换的时候照它挪
            if let Some((top, panel)) = panel(&rows, end) {
                above(&mut view, top);
                view.panel = Some(panel);
            }
            // 从框顶上的线起看（有的提示写在标题下面，不在最底下）；线滚出去了的看最后几行
            let tail = (end.saturating_sub(BOX_ROWS)..end.saturating_sub(1))
                .rev()
                .find(|&at| rule(&rows[at].text))
                .unwrap_or(0)
                .min(end.saturating_sub(12));
            let lower: Vec<String> = (rows[tail..end].iter())
                .map(|row| row.text.to_lowercase())
                .collect();
            let menu = [
                "esc to cancel",
                "enter to confirm",
                "esc to exit",
                "esc to close",
                "esc to go back",
                "enter to select",
                "enter to save",
            ];
            if lower
                .iter()
                .any(|text| menu.iter().any(|hint| text.contains(hint)))
            {
                view.screen = ScreenKind::Terminal;
                view.hint = OPEN.into();
                // 别的样子的菜单、对话框（带预览、要打字、分页）：对话里只说有这么个东西、能不能按
                // Esc 关掉，要操作请人到终端
                let top = (end.saturating_sub(BOX_ROWS)..end)
                    .rev()
                    .find(|&at| rule(&rows[at].text));
                let title = top
                    .and_then(|top| rows.get(top + 1))
                    // 分页的把各页的名字接在标题后面
                    .and_then(|row| row.text.trim().split("  ").next())
                    .unwrap_or_default()
                    .to_string();
                if let Some(top) = top {
                    above(&mut view, top);
                }
                let esc = lower.iter().any(|text| text.contains("esc to "));
                view.ask = dialog(title, esc);
            } else if let Some(top) = framed {
                // 屏幕太矮，提示行没画出来
                above(&mut view, top);
                view.screen = ScreenKind::Terminal;
                view.hint = OPEN.into();
                view.ask = dialog(head(&rows[top + 1..end]).to_string(), true);
            } else if banner_model(&rows).is_some() {
                // 开头那几行在、输入框还没画出来
                view.screen = ScreenKind::Starting;
            }
        }
    }
    view
}

/// 状态行底下列着的 `● main` 和派出去的子任务：`●` 是正看着的，前面有 `❯` 的是指着的；名字、派它做什么、用时之间
/// 隔着两个以上的空格。
fn mates(rows: &[Row]) -> Option<Mates> {
    let from = rows.iter().rposition(|row| rule(&row.text))? + 1;
    let list = rows[from..].iter().filter_map(|row| {
        let text = row.text.trim();
        let (pointed, text) = match text.strip_prefix('❯') {
            Some(rest) => (true, rest.trim_start()),
            None => (false, text),
        };
        let (shown, text) = match text.strip_prefix('●') {
            Some(rest) => (true, rest),
            None => (false, text.strip_prefix('◯')?),
        };
        let mut parts = text.trim_start().split("  ").map(str::trim);
        let name = parts.next().filter(|name| !name.is_empty())?.to_string();
        let title = parts.find(|part| !part.is_empty()).unwrap_or_default();
        Some(Mate {
            main: name == "main" && title.is_empty(),
            name,
            title: title.to_string(),
            shown,
            pointed,
        })
    });
    let rows: Vec<Mate> = list.collect();
    (rows.len() > 1 && rows[0].main).then(|| Mates {
        rows,
        nav: Nav {
            prev: "up".into(),
            next: "down".into(),
            confirm: "enter".into(),
            ..Nav::default()
        },
    })
}

/// 完整的对话记录（`Ctrl+O`）盖着整屏：最后一行开头干活时写着 `working`，底下有框等人答时写着
/// `dialog waiting`。上面是记录里的字，都不依据。
fn transcript(rows: &[Row], end: usize) -> Option<View> {
    let foot = end.checked_sub(1)?;
    // 窗口窄的折成几行
    let top = (end.saturating_sub(5)..foot)
        .rev()
        .find(|&at| rule(&rows[at].text))?;
    let text = (rows[top + 1..end].iter()).map(|row| row.text.trim());
    let text = text.collect::<Vec<_>>().join(" ");
    let shown = "Showing detailed transcript";
    if !text.contains(shown) {
        return None;
    }
    let mut view = View {
        screen: ScreenKind::Terminal,
        busy: match text.starts_with("working") {
            true => Tri::Yes,
            false => Tri::No,
        },
        hint: "终端里开着完整的对话记录".into(),
        leave: "esc".into(),
        ..View::default()
    };
    view.ask.state = Presence::None;
    // 在问什么要关掉这一屏才看得到
    if text.starts_with("dialog waiting") {
        view.ask = dialog(shown.to_string(), true);
    }
    above(&mut view, top);
    Some(view)
}

/// 旁问（`/btw`）盖住了输入框。问过的几条列在上面，最后一条是现在这个；答案缩进四格：
///
/// ```text
/// ▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔
///   /btw 刚才用的是哪个函数？
///
///     用的是 bucket()。
///
///   c to copy · f to fork · esc to close
/// ```
fn aside(rows: &[Row], end: usize) -> Option<View> {
    let blank = |at: &usize| rows[*at].text.trim().is_empty();
    let top = (0..end).rev().find(|&at| rule(&rows[at].text))?;
    if !rows[top].text.trim_start().starts_with('▔') {
        return None;
    }
    let head = (top + 1..end).find(blank)?;
    let asked: Vec<&str> = (rows[top + 1..head].iter())
        .map(|row| row.text.trim())
        .collect();
    let last = asked.iter().rposition(|row| row.starts_with("/btw"))?;
    // 底下的提示窄了会折行
    let foot = (head..end).rev().find(blank)? + 1;
    let keys = rows[foot..end].iter().map(|row| row.text.trim());
    let keys = keys.collect::<Vec<_>>().join(" ");
    if !keys.contains("esc to close") {
        return None;
    }
    // 主对话有要人答的，关掉这一屏才出来
    let waits = |at: &usize| rows[*at].text.starts_with("  A request is waiting for");
    let waiting = (head..foot).rev().find(waits);
    // 没露全的，上下两头的行尾画着箭头
    let edge = |at: &usize| matches!(rows[*at].text.trim(), "↑" | "↓");
    let inside = head..waiting.unwrap_or(foot);
    let mut inside = inside.filter(|at| !blank(at) && !edge(at));
    let (from, to) = match (inside.next(), inside.next_back()) {
        (Some(from), to) => (from, to.unwrap_or(from)),
        (None, _) => return None,
    };
    let busy = from == to && rows[from].text.trim_end().ends_with("Answering…");
    let mut view = View {
        screen: ScreenKind::Terminal,
        busy: Tri::Unknown,
        hint: "终端里开着旁问".into(),
        leave: "esc".into(),
        aside: Some(AsideView {
            ask: asked[last..]
                .join(" ")
                .trim_start_matches("/btw")
                .trim()
                .to_string(),
            busy,
            rows: (!busy).then_some([from as u16, to as u16]),
            left: 4,
            folded: keys.contains("to scroll"),
            ..AsideView::default()
        }),
        ..View::default()
    };
    view.ask.state = Presence::None;
    if waiting.is_some() {
        view.ask = dialog("/btw".into(), true);
    }
    above(&mut view, top);
    Some(view)
}

/// 不是输入框、又不能在对话里操作时的说明
const OPEN: &str = "终端里开着菜单或对话框";

/// 屏幕上的框是对话里引用的（聊的就是命令行程序的画面）：真的框开着时没有输入框，它的「Esc to cancel」下面却还有。
fn quoted(rows: &[Row]) -> bool {
    let foot = (rows.iter()).rposition(|row| row.text.to_lowercase().contains("esc to cancel"));
    foot.is_some_and(|foot| term_text::claude_input_typed(&rows[foot + 1..]).is_some())
}

/// 画在输入框上方、等着人选的框（`Teach auto mode about your environment?`）：输入框还在，按键归它，发话进不去。
/// 对话里引用的都缩进两格，它顶上的线从第一格画满一行。返回提示行在第几行。
fn overhead(rows: &[Row], cols: usize) -> Option<usize> {
    let input = term_text::claude_input_top(rows)?;
    let foot = (0..input).rev().find(|&at| {
        let text = rows[at].text.to_lowercase();
        text.contains("esc to cancel") || text.contains("enter to confirm")
    })?;
    let top = (foot.saturating_sub(BOX_ROWS)..foot)
        .rev()
        .find(|&at| rule(&rows[at].text))?;
    // 上一次运行留在屏幕上的（没信任目录就退出了）：下面又有启动时的那几行
    if (rows[foot..input].iter()).any(|row| row.text.contains(BANNER)) {
        return None;
    }
    let line = rows[top].text.trim_end();
    // 框里的字都缩进；顶格的是对话，框已经关了
    let inside =
        (rows[top + 1..=foot].iter()).all(|row| row.text.is_empty() || row.text.starts_with(' '));
    (!line.starts_with(' ') && cells(line) + 4 >= cols && inside).then_some(foot)
}

/// 全屏模式的框：顶上一条 `▔`，占着屏幕底下那一截，没有输入框。返回顶上的线在第几行。
fn framed(rows: &[Row], end: usize) -> Option<usize> {
    let top = (0..end)
        .rev()
        .find(|&at| rule(&rows[at].text) && rows[at].text.contains('▔'))?;
    (top + 1 < end && term_text::claude_input_typed(rows).is_none()).then_some(top)
}

/// 框里头一行写着字的：标题。
fn head(inside: &[Row]) -> &str {
    (inside.iter().map(|row| edge(&row.text).trim()))
        .find(|text| !text.is_empty())
        .unwrap_or_default()
}

/// 全屏模式的框最高顶到屏幕的第几行。占满了的屏幕又矮：放不下的几项直接裁掉，没有记号
const FRAME_TOP: usize = 2;
const CRAMPED: usize = 24;

/// 框里是要人选的、屏幕矮没画全（全屏模式里框自己滚，写着 `↑`、`↓`，或把底下几行裁掉）：给它的标题。
fn short(rows: &[Row], top: usize, end: usize, cols: usize) -> Option<String> {
    let inside = &rows[top + 1..end];
    // 看得见批准的办法的已经照计划认了
    let plan = |row: &Row| {
        let text = row.text.trim();
        text.starts_with(PLAN_HEAD) || text == PLAN_ASK
    };
    if inside.iter().any(plan) {
        return Some(PLAN_ASK.to_string());
    }
    let title = head(inside);
    let option = |row: &Row| {
        entry(edge(&row.text).trim_end()).is_some_and(|one| one.numbered || one.pointed)
    };
    let picks = matches!(title, PANEL_MODEL | PANEL_EFFORT) || inside.iter().any(option);
    let hint = footer(inside, inside.len())
        .is_some_and(|(_, hint)| hint.contains("esc to") || hint.contains("enter to"));
    let scrolls = (inside.iter()).any(|row| {
        let text = row.text.trim_end();
        more(text) || edge(text).len() < text.len() && cells(text) + 4 >= cols
    });
    let full = rows.len() < CRAMPED && top <= FRAME_TOP;
    let cut = match hint {
        true => picks && (scrolls || full),
        false => picks || scrolls,
    };
    cut.then(|| title.to_string())
}

/// 去掉行尾那个还能往上、往下滚的箭头。
fn edge(text: &str) -> &str {
    let end = text.trim_end();
    match end.strip_suffix(['↑', '↓']) {
        Some(rest) if rest.is_empty() || rest.ends_with(' ') => rest,
        _ => text,
    }
}

/// 列表滚出去了几项的那一行：`↑ 3 more`。
fn more(text: &str) -> bool {
    let rest = text.trim().strip_prefix(['↑', '↓']).map(str::trim_start);
    rest.and_then(|rest| rest.strip_suffix(" more"))
        .is_some_and(|count| count.parse::<u32>().is_ok())
}

/// 菜单、面板里的一行选项：`  ❯ 1. Yes, switch` `    Save to file   Save the conversation…`。
struct Entry {
    label: String,
    /// 两格以上的空白后面写的说明
    hint: String,
    pointed: bool,
    numbered: bool,
    /// `❯` 在第几列
    column: usize,
}

fn entry(text: &str) -> Option<Entry> {
    let column = text.len() - text.trim_start_matches(' ').len();
    let rest = &text[column..];
    let (pointed, column, rest) = match rest.strip_prefix("❯ ") {
        Some(rest) => (true, column, rest),
        None => (false, column.checked_sub(2)?, rest),
    };
    if !(1..=4).contains(&column) || rest.starts_with(' ') || rest.trim().is_empty() {
        return None;
    }
    let (numbered, rest) = match rest.split_once(". ") {
        Some((number, after))
            if !number.is_empty()
                && number.len() <= 2
                && number.chars().all(|c| c.is_ascii_digit()) =>
        {
            (true, after.trim_start())
        }
        _ => (false, rest),
    };
    let rest = rest.trim_end();
    let (label, hint) = match rest.find("  ") {
        Some(at) => (&rest[..at], rest[at..].trim()),
        None => (rest, ""),
    };
    Some(Entry {
        label: label.to_string(),
        hint: hint.to_string(),
        pointed,
        numbered,
        column,
    })
}

/// 一列编号的选项。窗口窄的时候名字、说明各在自己那一栏里往下折，接回来；空了一行就不再接。`None`：有一行
/// 都不是的。
fn listed(rows: &[Row]) -> Option<Vec<Entry>> {
    let mut out: Vec<Entry> = Vec::new();
    // 名字、说明各从第几格开始
    let mut columns: Option<(usize, usize)> = None;
    for row in rows {
        let text = edge(&row.text).trim_end();
        if text.trim().is_empty() {
            columns = None;
            continue;
        }
        if let Some(option) = entry(text).filter(|option| option.numbered) {
            let label = text.find(&option.label).map_or(0, |at| cells(&text[..at]));
            let hint = match option.hint.as_str() {
                "" => usize::MAX,
                hint => text.rfind(hint).map_or(usize::MAX, |at| cells(&text[..at])),
            };
            columns = Some((label, hint));
            out.push(option);
            continue;
        }
        let (label, hint) = columns?;
        let (mut name, mut rest, mut at) = (String::new(), String::new(), 0);
        for c in text.chars() {
            match at < hint {
                true => name.push(c),
                false => rest.push(c),
            }
            at += cells(c.encode_utf8(&mut [0; 4]));
        }
        let inset = cells(&name[..name.len() - name.trim_start().len()]);
        if !name.trim().is_empty() && inset < label {
            return None;
        }
        let last = out.last_mut()?;
        for (to, more) in [
            (&mut last.label, name.trim()),
            (&mut last.hint, rest.trim()),
        ] {
            if !more.is_empty() {
                to.push(' ');
                to.push_str(more);
            }
        }
    }
    Some(out)
}

/// 选项的名字和是不是现在用着的：用着的后面打着勾。
fn ticked(label: &str) -> (String, bool) {
    match label.trim_end().strip_suffix('✔') {
        Some(name) => (name.trim_end().to_string(), true),
        None => (label.to_string(), false),
    }
}

/// 底下的提示行：窗口窄时折成几行，接起来。返回它从第几行开始和小写的字。
fn footer(rows: &[Row], end: usize) -> Option<(usize, String)> {
    let last = end.checked_sub(1)?;
    let from = (last.saturating_sub(2)..=last)
        .rev()
        .take_while(|&at| {
            let text = rows[at].text.trim();
            !text.is_empty() && !rule(text)
        })
        .last()?;
    let text: Vec<&str> = (rows[from..end].iter())
        .map(|row| row.text.trim())
        .collect();
    Some((from, text.join(" ").to_lowercase()))
}

/// 程序自己折的几行接成一段：上一行放不下下一行的头一个词的是折行，别的是另起一行，空行隔开的是两段。
fn unfold<'a>(lines: impl Iterator<Item = &'a str>, cols: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    // 上一行写到第几格，空行后面是另一段
    let mut before = None;
    for line in lines {
        let text = line.trim();
        if text.is_empty() {
            before = None;
            continue;
        }
        let word = cells(text.split(' ').next().unwrap_or_default());
        // 左右各留着一点边
        let folded = before.filter(|at| at + 1 + word + 3 > cols);
        match (out.last_mut(), folded) {
            (Some(last), Some(at)) => rejoin(last, text, at + 2 >= cols, cols.saturating_sub(4)),
            _ => out.push(text.to_string()),
        }
        before = Some(cells(line.trim_end()));
    }
    out
}

/// 说明里的几行：折下来的每行前面画着 `│`，换成空格。
fn ungutter(row: &Row) -> String {
    row.text.trim_end().replacen('│', " ", 1)
}

/// 提问、计划里的一项。
struct Pick {
    pointed: bool,
    /// 没编号的是最后那个「交」
    numbered: bool,
    /// 多选的：勾没勾
    checked: Option<bool>,
    /// 第一行是名字，折下来的、说明在后面
    lines: Vec<String>,
}

/// 从 `rows` 开头起连着的一列选项（到末尾为止全是），认不出是 None。
fn picks(rows: &[Row]) -> Option<Vec<Pick>> {
    let mut out: Vec<Pick> = Vec::new();
    // 名字从第几格开始
    let mut column = 0;
    for row in rows {
        let text = row.text.trim_end();
        let (pointed, rest) = match text.trim_start().strip_prefix('❯') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let bare = rest.trim_start();
        // 边框、分栏：带预览的，不认
        if bare.is_empty() || bare.contains(['│', '┌', '└']) {
            return None;
        }
        let number = format!("{}. ", out.len() + 1);
        if let Some(label) = bare.strip_prefix(number.as_str()) {
            let (checked, label) = match label.strip_prefix('[').and_then(|s| s.split_once("] ")) {
                Some((mark, label)) if mark.chars().count() == 1 => (Some(mark != " "), label),
                _ => (None, label),
            };
            column = cells(&text[..text.len() - label.len()]);
            out.push(Pick {
                pointed,
                numbered: true,
                checked,
                lines: vec![text.to_string(), label.trim().to_string()],
            });
            continue;
        }
        let last = out.last_mut()?;
        // 指着的没编号、和名字对齐的「Submit」「Next」：交
        let submits = last.checked.is_some() && matches!(bare, "Submit" | "Next");
        if submits {
            out.push(Pick {
                pointed,
                numbered: false,
                checked: None,
                lines: vec![text.to_string(), bare.to_string()],
            });
            continue;
        }
        if pointed || !last.numbered || cells(&text[..text.len() - bare.len()]) + 4 < column {
            return None;
        }
        last.lines.push(text.to_string());
    }
    let one = out.iter().filter(|pick| pick.pointed).count() == 1;
    (one && out.iter().filter(|pick| pick.numbered).count() >= 2).then_some(out)
}

impl Pick {
    /// 名字和说明。`lines` 头一个是带编号的整行（看折没折行用），第二个是名字。
    fn split(&self, cols: usize) -> (String, String) {
        let name = &self.lines[1];
        let mut before = cells(&self.lines[0]);
        let mut label = name.clone();
        let mut rest = self.lines[2..].iter();
        let mut hint: Vec<&str> = Vec::new();
        for line in rest.by_ref() {
            let text = line.trim();
            let word = cells(text.split(' ').next().unwrap_or_default());
            if before + 1 + word + 3 <= cols {
                hint.push(line);
                break;
            }
            rejoin(&mut label, text, before + 2 >= cols, cols.saturating_sub(4));
            before = cells(line);
        }
        hint.extend(rest.map(String::as_str));
        (label, unfold(hint.into_iter(), cols).join("\n"))
    }

    /// 自己写的那一项里写了的字（折成几行的接起来）。
    fn typed(&self, placeholder: &str) -> String {
        let text: Vec<&str> = (self.lines[1..].iter()).map(|line| line.trim()).collect();
        match text.join(" ") {
            text if text == placeholder => String::new(),
            text => text,
        }
    }
}

const WRITE_OWN: &str = "Type something else";
const CHANGE_PLAN: &str = "Tell Claude what to change";

fn arrows(toggle: &str) -> Nav {
    Nav {
        prev: "up".into(),
        next: "down".into(),
        confirm: "enter".into(),
        toggle: toggle.into(),
    }
}

/// Claude 的提问（`AskUserQuestion`）。几题的一题一页，顶上一排短标题，答完一题自己翻到下一页：
///
/// ```text
/// ────────────────────────────────
///   Ask · Toppings                      （几题的：`Ask  Size ✔   Extras   Submit`）
///
///   Which toppings?
///   ❯ 1. [ ] Cheese
///            Melted cheese layer
///     2. [✔] Ham
///     3. [ ] Type something else
///        Submit
///
///   ↑/↓ to navigate · space to toggle · esc to cancel
/// ```
///
/// 最后一个编号的是自己写：指着它打字，字替掉 `Type something else`。
fn question(rows: &[Row], end: usize, cols: usize) -> Option<(usize, AskView)> {
    let (foot, hint) = footer(rows, end)?;
    if !hint.contains("esc to cancel") {
        return None;
    }
    let top = (foot.saturating_sub(QUESTION_ROWS)..foot)
        .rev()
        .find(|&at| rule(&rows[at].text))?;
    let head = rows.get(top + 1)?.text.trim();
    let (header, tabs) = match head.strip_prefix("Ask · ") {
        Some(header) => (header.trim(), None),
        None => ("", Some(head.strip_prefix("Ask  ")?.trim())),
    };
    let blank = |at: &usize| rows[*at].text.trim().is_empty();
    let last = (top + 2..foot).rev().find(|at| !blank(at))?;
    // 问的话和选项之间不空行：从第一个编号的选项起
    let first = (top + 2..=last).find(|&at| {
        let text = rows[at].text.trim_start().trim_start_matches('❯');
        text.trim_start().starts_with("1. ")
    })?;
    let list = picks(&rows[first..=last])?;
    let said: Vec<String> = rows[top + 2..first].iter().map(ungutter).collect();
    let said: Vec<&str> = said.iter().map(String::as_str).collect();

    // 几题的最后一页：列着各题的回答，选「交」
    if let Some(tabs) = tabs
        && list[0].lines[1] == "Submit answers"
    {
        let all = (tabs.trim_end_matches("Submit").split("   "))
            .map(str::trim)
            .filter(|tab| !tab.is_empty())
            .all(|tab| tab.ends_with('✔'));
        let choices: Vec<AskChoice> = (list.iter().enumerate())
            .map(|(at, pick)| AskChoice {
                id: format!("o{}", at + 1),
                kind: match (at, all) {
                    (0, true) => "submit".into(),
                    _ => "other".into(),
                },
                label: pick.lines[1].clone(),
                selected: pick.pointed,
                ..AskChoice::default()
            })
            .collect();
        let detail: Vec<&str> = (said.iter().map(|text| text.trim()))
            .filter(|text| !text.is_empty())
            .collect();
        let ask = AskView {
            state: Presence::Present,
            mark: digest(["submit"].into_iter().chain(detail.iter().copied())),
            kind: "menu".into(),
            title: "Submit answers?".into(),
            detail: detail.join("\n"),
            complete: true,
            choices,
            nav: Some(arrows("")),
            ..AskView::default()
        };
        return Some((top, ask));
    }

    let title = unfold(said.into_iter(), cols).join("\n");
    if title.is_empty() {
        return None;
    }
    let numbered = list.iter().filter(|pick| pick.numbered).count();
    let multi = list.iter().any(|pick| pick.checked.is_some());
    // 多选的要有「交」，没有的是没读全
    if multi && list.last().is_none_or(|pick| pick.numbered) {
        return None;
    }
    let mut choices: Vec<AskChoice> = Vec::new();
    for (at, pick) in list.iter().enumerate() {
        let (kind, (label, hint)) = match (pick.numbered, at + 1 == numbered) {
            (false, _) => ("submit", (String::new(), String::new())),
            (true, true) => ("text", (pick.typed(WRITE_OWN), String::new())),
            (true, false) => ("other", pick.split(cols)),
        };
        choices.push(AskChoice {
            id: match kind {
                "other" => format!("o{}", at + 1),
                kind => kind.to_string(),
            },
            kind: kind.into(),
            label,
            hint,
            selected: pick.pointed,
            checked: pick.checked == Some(true),
            ..AskChoice::default()
        });
    }
    let labels = (choices.iter())
        .filter(|choice| choice.kind == "other")
        .map(|choice| choice.label.as_str());
    let mark = digest(
        ["question", header, title.as_str()]
            .into_iter()
            .chain(labels),
    );
    choices.push(AskChoice {
        id: "cancel".into(),
        kind: "cancel".into(),
        key: "esc".into(),
        ..AskChoice::default()
    });
    let ask = AskView {
        state: Presence::Present,
        mark,
        kind: "question".into(),
        title,
        detail: header.to_string(),
        complete: true,
        choices,
        nav: Some(arrows("space")),
        ..AskView::default()
    };
    Some((top, ask))
}

/// 确认计划的框：头一行、问的话、写在选项底下的
const PLAN_HEAD: &str = "Ready to code?";
const PLAN_ASK: &str = "Would you like to proceed?";
const PLAN_KEYS: &str = "to approve with this feedback";

/// 确认计划（`ExitPlanMode`）：计划在上面两条虚线之间，下面另一条线、问话、几个选项。最后一项是说要改
/// 什么，指着它打字。
fn plan(rows: &[Row], end: usize, cols: usize) -> Option<(usize, AskView)> {
    let (foot, hint) = footer(rows, end)?;
    if !hint.contains("esc to cancel") {
        return None;
    }
    let line = (foot.saturating_sub(QUESTION_ROWS)..foot)
        .rev()
        .find(|&at| rule(&rows[at].text))?;
    let inside: Vec<&Row> = rows[line + 1..foot].iter().collect();
    // 写着「带着这句话批准」的才是计划。窗口窄时折成两行
    let extra = (0..inside.len()).rev().find(|&at| {
        let next = inside.get(at + 1).map_or("", |row| row.text.trim());
        format!("{} {next}", inside[at].text.trim()).contains(PLAN_KEYS)
    })?;
    let title = inside.first()?.text.trim();
    let first = inside.iter().position(|row| {
        let text = row.text.trim_start().trim_start_matches('❯');
        text.trim_start().starts_with("1. ")
    })?;
    let list = picks(&rows[line + 1 + first..line + 1 + extra])?;
    if list.iter().any(|pick| pick.checked.is_some()) {
        return None;
    }
    let mut choices: Vec<AskChoice> = Vec::new();
    for (at, pick) in list.iter().enumerate() {
        let (label, _) = pick.split(cols);
        let lower = label.to_lowercase();
        let (id, kind) = match () {
            () if at + 1 == list.len() => ("text".to_string(), "text"),
            // 逐个确认修改的是一般的批准；自动接受修改的有自己的说法。先清空上下文的、放开更多的照程序写的显示
            () if lower.contains("clear context") => (format!("o{}", at + 1), "other"),
            () if lower.contains("manually approve") => (nth(&choices, "allow"), "allow"),
            () if lower.contains("auto-accept edits") => (nth(&choices, "session"), "session"),
            () => (format!("o{}", at + 1), "other"),
        };
        choices.push(AskChoice {
            id,
            kind: kind.into(),
            label: match kind {
                "text" => pick.typed(CHANGE_PLAN),
                _ => label,
            },
            selected: pick.pointed,
            ..AskChoice::default()
        });
    }
    let labels = (choices.iter())
        .filter(|choice| choice.kind != "text")
        .map(|choice| choice.label.as_str());
    let mark = digest(["plan", title].into_iter().chain(labels));
    choices.push(AskChoice {
        id: "deny".into(),
        kind: "deny".into(),
        key: "esc".into(),
        ..AskChoice::default()
    });
    let (top, body, complete) = plan_body(rows, line);
    let ask = AskView {
        state: Presence::Present,
        mark,
        kind: "plan".into(),
        title: title.to_string(),
        complete,
        file: plan_file(&rows[line + 1..end], cols).unwrap_or_default(),
        body,
        choices,
        nav: Some(arrows("")),
        ..AskView::default()
    };
    Some((top, ask))
}

/// 计划的正文：两条虚线之间的，`line` 是它们底下那条实线。放不下的只有看得见的几行（没读全，由 kuaid 照文件
/// 补）：全屏模式的框在里面自己滚，行尾写着 `↑`、`↓`；经典模式的顶上滚出屏幕了。返回框顶在第几行、正文、
/// 全不全。
fn plan_body(rows: &[Row], line: usize) -> (usize, Vec<String>, bool) {
    let framed = (0..line)
        .rev()
        .find(|&at| rule(&rows[at].text) && rows[at].text.contains('▔'));
    let from = framed.map_or(0, |top| top + 1);
    let dashed: Vec<usize> = (from..line)
        .rev()
        .filter(|&at| {
            let text = edge(&rows[at].text).trim();
            text.chars().count() >= 20 && text.chars().all(|c| c == '╌')
        })
        .take(2)
        .collect();
    let headed = |at: usize| {
        (at.saturating_sub(4).max(from)..at).any(|row| rows[row].text.trim().starts_with(PLAN_HEAD))
    };
    let (over, below) = match dashed.as_slice() {
        [below, over] => (Some(*over), Some(*below)),
        [one] if headed(*one) => (Some(*one), None),
        [one] => (None, Some(*one)),
        _ => (None, None),
    };
    let top = framed.unwrap_or_else(|| {
        let over = over.unwrap_or(line);
        (over.saturating_sub(4)..over)
            .rev()
            .find(|&at| rule(&rows[at].text))
            .unwrap_or(over)
    });
    let seen = over.map_or(from, |at| at + 1)..below.unwrap_or(line);
    let body = (rows[seen].iter())
        .map(|row| edge(&row.text).trim_end())
        .map(|text| text.strip_prefix(' ').unwrap_or(text).to_string())
        .collect();
    (top, body, over.is_some() && below.is_some())
}

/// 提示行上写的计划存在哪：`ctrl+g to edit in Notepad · ~/.claude/plans/x.md · esc to cancel`。折在空格处的接
/// 回空格；路径自己就放不下的顶到头折开，直接接上。
fn plan_file(rows: &[Row], cols: usize) -> Option<String> {
    let mut text = String::new();
    let mut full = false;
    for row in rows {
        let line = row.text.trim();
        if !full || text.ends_with('·') || line.starts_with('·') {
            text.push(' ');
        }
        text.push_str(line);
        full = cells(row.text.trim_end()) + 3 >= cols;
    }
    (text.split(" · "))
        .map(str::trim)
        .find(|part| part.ends_with(".md"))
        .map(str::to_string)
}

/// 提问的框可以很高：几个选项各带几行说明
const QUESTION_ROWS: usize = 80;

/// 菜单最多这么多项（再多的是要翻、要搜的列表）
const MENU_OPTIONS: usize = 9;
/// 菜单、面板顶上的线离底下的提示行最多这么远
const BOX_ROWS: usize = 30;

struct Menu {
    /// 顶上的线在第几行
    top: usize,
    title: String,
    detail: Vec<String>,
    options: Vec<Entry>,
    /// Esc 能关掉
    cancel: bool,
}

/// 启动时画的头一行，后面是版本号
const BANNER: &str = "Claude Code v";

/// 要不要信任这个目录，两项：不信任（退出）、信任。下面是路径和这一句
const TRUST: &str = "Trust this folder?";
const TRUST_WHY: &str = "Files here can run code";

/// 程序的菜单：一条线，标题、说明，空一行，连着的一列选项（指着一个），空一行，底下一行提示写着回车
/// 选。别的样子（带预览、带搜索框、分页、选项里还有别的控件）都不认，宁可请人到终端看。
fn menu(rows: &[Row], end: usize, cols: usize) -> Option<Menu> {
    let (foot, hint) = footer(rows, end)?;
    if !(hint.contains("enter to select") || hint.contains("enter to confirm")) {
        return None;
    }
    if foot < 5 || !rows[foot - 1].text.trim().is_empty() {
        return None;
    }
    let last = foot - 2;
    let first = (0..=last)
        .rev()
        .find(|&at| rows[at].text.trim().is_empty())?
        + 1;
    let inside = &rows[first..=last];
    let options: Vec<Entry> = match entry(inside[0].text.trim_end())?.numbered {
        true => listed(inside)?,
        false => (inside.iter())
            .map(|row| entry(row.text.trim_end()))
            .collect::<Option<_>>()?,
    };
    let aligned = (options.iter()).all(|option| option.column == options[0].column);
    let pointed = options.iter().filter(|option| option.pointed).count();
    if !(2..=MENU_OPTIONS).contains(&options.len()) || !aligned || pointed != 1 {
        return None;
    }
    // 选项上面空一行，再往上到线为止是标题和说明
    let below = first.checked_sub(1)?;
    let top = (below.saturating_sub(BOX_ROWS)..below)
        .rev()
        .find(|&at| rule(&rows[at].text))?;
    let mut head = said(&rows[top + 1..below], cols).into_iter();
    let title = head.next()?;
    let detail: Vec<String> = head.collect();
    if rows[top + 1].text.trim().is_empty()
        || (detail.iter().chain([&title])).any(|text| text.starts_with(['❯', '⌕']))
    {
        return None;
    }
    Some(Menu {
        top,
        title,
        detail,
        options,
        cancel: ["esc to cancel", "esc to close", "esc to exit"]
            .iter()
            .any(|key| hint.contains(key)),
    })
}

/// 菜单的标题和说明，一段一条。
fn said(rows: &[Row], cols: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for row in rows {
        let text = ungutter(row);
        // 窗口矮时路径和这一句之间不空行
        if text.trim_start().starts_with(TRUST_WHY) {
            lines.push(String::new());
        }
        lines.push(text);
    }
    unfold(lines.iter().map(String::as_str), cols)
}

/// 窗口矮的时候要不要信任这个目录的框：空行都省掉了，选项比说明缩进得深。别的菜单少画了几项也看不出，不这样认。
fn trust(rows: &[Row], end: usize, cols: usize) -> Option<Menu> {
    let confirm = |row: &Row| {
        let text = row.text.trim().to_lowercase();
        text.starts_with("enter to confirm")
    };
    let foot = (end.saturating_sub(3)..end).find(|&at| confirm(&rows[at]))?;
    let first = foot.checked_sub(2)?;
    let options: Vec<Entry> = (rows[first..foot].iter())
        .map(|row| entry(row.text.trim_end()))
        .collect::<Option<_>>()?;
    let [one, two] = options.as_slice() else {
        return None;
    };
    if one.column != two.column || one.pointed == two.pointed {
        return None;
    }
    let top = (0..first).rev().find(|&at| rule(&rows[at].text))?;
    let mut head = said(&rows[top + 1..first], cols).into_iter();
    if head.next()? != TRUST {
        return None;
    }
    Some(Menu {
        top,
        title: TRUST.to_string(),
        detail: head.collect(),
        options,
        cancel: true,
    })
}

fn menu_ask(menu: &Menu) -> AskView {
    let mut choices: Vec<AskChoice> = (menu.options.iter().enumerate())
        .map(|(at, option)| AskChoice {
            id: format!("o{}", at + 1),
            kind: "other".into(),
            label: ticked(&option.label).0,
            selected: option.pointed,
            hint: option.hint.clone(),
            current: ticked(&option.label).1,
            ..AskChoice::default()
        })
        .collect();
    if menu.cancel {
        choices.push(AskChoice {
            id: "cancel".into(),
            kind: "cancel".into(),
            key: "esc".into(),
            ..AskChoice::default()
        });
    }
    // 信任目录的说明，窗口矮时写得短一些
    let said = match menu.title == TRUST {
        true => String::new(),
        false => menu.detail.concat(),
    };
    let parts = ([menu.title.as_str(), &said].into_iter())
        .chain(menu.options.iter().map(|option| option.label.as_str()));
    AskView {
        state: Presence::Present,
        mark: digest(parts),
        kind: "menu".into(),
        title: menu.title.clone(),
        detail: menu.detail.join("\n"),
        complete: true,
        choices,
        nav: Some(arrows("")),
        ..AskView::default()
    }
}

/// 两个面板的标题
const PANEL_MODEL: &str = "Select model";
const PANEL_EFFORT: &str = "Effort";

/// 换模型、思考深度的面板（`/model`、`/effort`）：底下的提示行写着按哪个键只管这一个会话
/// （`s to use this session only`；思考深度指着 max 时是 `enter to use this session only`）。
fn panel(rows: &[Row], end: usize) -> Option<(usize, Panel)> {
    let (foot, hint) = footer(rows, end)?;
    let apply = (hint.split('·'))
        .find_map(|part| part.trim().strip_suffix(" to use this session only"))
        .filter(|key| matches!(*key, "s" | "enter"))?
        .to_string();
    let top = (foot.saturating_sub(BOX_ROWS)..foot)
        .rev()
        .find(|&at| rule(&rows[at].text))?;
    let inside = &rows[top + 1..foot];
    let panel = match inside.first()?.text.trim() {
        PANEL_MODEL => {
            // 从头一个编号的到空行为止；列表长的上下各有一行写着还有几项
            let numbered = |row: &Row| entry(&row.text).is_some_and(|one| one.numbered);
            let first = inside.iter().position(numbered)?;
            let count = (inside[first..].iter())
                .take_while(|row| !row.text.trim().is_empty() && !more(&row.text))
                .count();
            let options: Vec<PanelOption> = (listed(&inside[first..first + count])?.into_iter())
                .map(|option| {
                    let (label, current) = ticked(&option.label);
                    PanelOption {
                        id: (label.split_whitespace().next().unwrap_or_default()).to_lowercase(),
                        label,
                        pointed: option.pointed,
                        more: false,
                        current,
                        hint: option.hint,
                    }
                })
                .collect();
            Panel {
                id: "model".into(),
                options,
                prev: "up".into(),
                next: "down".into(),
                apply,
            }
        }
        PANEL_EFFORT => Panel {
            id: "effort".into(),
            options: slider(inside).or_else(|| stepper(inside))?,
            prev: "left".into(),
            next: "right".into(),
            apply,
        },
        _ => return None,
    };
    let pointed = panel.options.iter().filter(|option| option.pointed).count();
    (panel.options.len() >= 2 && pointed == 1).then_some((top, panel))
}

/// 思考深度的滑条：一条线上的 `▲` 指着下一行的哪一档（`low  medium  high  xhigh  max`）。
fn slider(rows: &[Row]) -> Option<Vec<PanelOption>> {
    let at = rows.iter().position(|row| row.text.contains('▲'))?;
    let line: Vec<char> = rows[at].text.chars().collect();
    let pointer = line.iter().position(|&c| c == '▲')?;
    // 线到哪一列为止：它右边还写着别的（Ultracode）
    let until = (pointer..line.len())
        .take_while(|&col| matches!(line[col], '─' | '▲'))
        .last()?;
    let labels: Vec<char> = rows.get(at + 1)?.text.chars().collect();
    let mut stops: Vec<(String, usize, usize)> = Vec::new();
    let mut col = 0;
    while col < labels.len() && col <= until {
        if labels[col] == ' ' {
            col += 1;
            continue;
        }
        let from = col;
        while col < labels.len() && labels[col] != ' ' {
            col += 1;
        }
        stops.push((labels[from..col].iter().collect(), from, col - 1));
    }
    // 指着离它最近的那一档
    let near = (stops.iter().enumerate())
        .min_by_key(|(_, (_, from, to))| (from + to).abs_diff(pointer * 2))
        .map(|(index, _)| index)?;
    Some(
        (stops.into_iter().enumerate())
            .map(|(index, (label, ..))| PanelOption {
                id: label.to_lowercase(),
                label,
                pointed: index == near,
                ..PanelOption::default()
            })
            .collect(),
    )
}

/// 窄屏上的滑条只写现在这一档，左右还能调的写着箭头：`low ›`、`‹ medium ›`、`‹ max`。没写出来的几档照
/// 程序的顺序补上；模型没有的那一档，调的时候会跳过去。
fn stepper(rows: &[Row]) -> Option<Vec<PanelOption>> {
    let now = rows.iter().find_map(|row| {
        let text = row.text.trim();
        let left = text.strip_prefix("‹ ").unwrap_or(text);
        let word = left.strip_suffix(" ›").unwrap_or(left);
        (word.len() < text.len()).then(|| EFFORTS.iter().position(|level| *level == word))?
    })?;
    let option = |(at, level): (usize, &&str)| PanelOption {
        id: level.to_string(),
        label: level.to_string(),
        pointed: at == now,
        ..PanelOption::default()
    };
    Some(EFFORTS.iter().enumerate().map(option).collect())
}

/// 一整行的横线：输入框上下、确认框顶上的边。全屏模式里面板、计划、菜单顶上的是 `▔`。
fn rule(text: &str) -> bool {
    let text = text.trim();
    let all = |line: char| text.chars().all(|c| c == line);
    text.chars().count() >= 20 && (all('─') || all('▔'))
}

/// 第 `top` 行以上都不依据。
fn above(view: &mut View, top: usize) {
    view.noise.clear();
    if top > 0 {
        view.noise.push([0, (top - 1) as u16]);
    }
}

/// 排着队的话底下写着按什么键马上交：`⎿  Queued · ctrl+x ctrl+s to send now`。
fn push(rows: &[Row]) -> String {
    let keys = |row: &Row| {
        let text = row.text.trim().strip_prefix('⎿')?;
        let keys = text.trim().strip_prefix("Queued · ")?;
        Some(keys.strip_suffix(" to send now")?.to_string())
    };
    rows.iter().rev().find_map(keys).unwrap_or_default()
}

/// 接口出错、程序自己在重试：转圈那一行写着的原话，去掉一直在变的倒数。
/// `✻ API error · retrying in 1s · attempt 2/10` 是 `API error · retrying · attempt 2/10`。
fn retrying(rows: &[Row]) -> String {
    let said = |row: &Row| -> Option<String> {
        let first = row.text.chars().next()?;
        if first.is_alphanumeric()
            || first.is_whitespace()
            || matches!(first, '●' | '⎿' | '❯' | '│')
        {
            return None;
        }
        let (why, rest) = (row.text[first.len_utf8()..].trim()).split_once(" · retrying in ")?;
        let tries = rest
            .split(" · ")
            .find(|part| part.starts_with("attempt "))?;
        Some(format!("{why} · retrying · {tries}"))
    };
    let tail = &rows[rows.len().saturating_sub(24)..];
    tail.iter().rev().find_map(said).unwrap_or_default()
}

/// 转圈的那一行：顶格，开头一个符号（不是回复、工具调用、提示符的），接着英文的动词和「…」，后面
/// 可以带括号里的计时（`✢ Considering… (4s · ↓ 77 tokens)`；刚开始的第一秒只有 `· Considering…`）。
/// 回复里的字都缩进着或以 `●` 开头，不会顶格这样写。
fn spinner_like(text: &str) -> bool {
    let Some(first) = text.chars().next() else {
        return false;
    };
    if first.is_alphanumeric()
        || first.is_whitespace()
        || matches!(
            first,
            '●' | '⎿' | '❯' | '›' | '>' | '│' | '─' | '-' | '#' | '+'
        )
    {
        return false;
    }
    let rest = text[first.len_utf8()..].trim_start();
    let Some(end) = rest.find('…') else {
        return false;
    };
    let (verb, tail) = (&rest[..end], rest[end + '…'.len_utf8()..].trim_end());
    !verb.is_empty()
        && verb.len() <= 40
        && verb
            .chars()
            .all(|c| c.is_ascii_alphabetic() || c == '-' || c == ' ')
        && (tail.is_empty() || tail.starts_with(" ("))
}

/// 开头那几行写的模型：`Claude Code v…` 的下一行。只认这一处，别处长得像的不算（用户自己配的状态
/// 行也常以模型名开头）。滚出屏幕了是 None。
fn banner_model(rows: &[Row]) -> Option<String> {
    let at = rows.iter().position(|row| row.text.contains(BANNER))?;
    term_text::claude_model(rows.get(at + 1..at + 2)?)
}

/// 输入框里的字。程序把贴进去的长文字折成一行摘要（`[Pasted text #1 +12 lines]`）的，读不到原文；
/// 贴进去的图片路径换成的记号（`[Image #1]`）不算字，只数个数。
fn draft(text: String) -> Draft {
    if text.is_empty() {
        return Draft {
            state: DraftState::Empty,
            ..Draft::default()
        };
    }
    let (text, images) = term_text::strip_images(&text);
    if let Some(at) = text.find("[Pasted text #") {
        let lines = text[at..]
            .split_once('+')
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .and_then(|count| count.parse::<u64>().ok())
            // 写的是「多出来的行数」
            .map(|more| more + 1);
        return Draft {
            state: DraftState::Folded,
            text,
            lines,
            chars: None,
            images,
        };
    }
    Draft {
        state: DraftState::Text,
        text,
        lines: None,
        chars: None,
        images,
    }
}

/// 批准工具调用的一项是什么意思、放开的是什么。写着 `Yes, and …`、`Yes, allow …` 的都不只是批准这一次；前面已经有
/// 一项批准这一次的（`once`），再来的 `Yes, …` 没见过的照程序的原话显示。
fn meaning(label: &str, once: bool) -> (&'static str, String) {
    let plain = label.replace('’', "'");
    let lower = plain.to_lowercase();
    if lower.starts_with("no") {
        return ("deny", String::new());
    }
    if !lower.starts_with("yes") {
        return ("other", String::new());
    }
    let session = ["this session", "during this", "allow all", "and switch to "];
    let always = ["always", "don't ask again", "yes, and ", "yes, allow "];
    let has = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    let kind = match () {
        () if has(&session) => "session",
        () if has(&always) => "always",
        () if once => return ("other", String::new()),
        () => return ("allow", String::new()),
    };
    // 「Yes, and don't ask again for: docker compose up *」只写后面放开的
    let heads = [
        "yes, and don't ask again for",
        "yes, and always ",
        "yes, and ",
        "yes, allow ",
        "yes, ",
    ];
    let cut = (heads.iter()).find(|head| lower.starts_with(*head));
    let scope = cut.and_then(|head| plain.get(head.len()..));
    let scope = scope.unwrap_or(&plain).trim_start_matches([':', ' ']);
    // 「switch to auto mode · auto mode handles these prompts for you」：点后面的是说明
    let scope = scope.split_once(" · ").map_or(scope, |(what, _)| what);
    (kind, scope.to_string())
}

/// 选项的编号按意思起；同一种有几项的在后面加序号，不然点后一个按到前一个。
fn nth(before: &[AskChoice], kind: &str) -> String {
    match before.iter().filter(|choice| choice.kind == kind).count() {
        0 => kind.to_string(),
        more => format!("{kind}{}", more + 1),
    }
}

fn ask(prompt: &Prompt, cols: usize) -> AskView {
    let question = prompt.question.to_lowercase();
    let kind = match question.contains("trust") {
        true => "trust",
        false => "approve",
    };
    let mut choices: Vec<AskChoice> = Vec::new();
    for option in &prompt.options {
        let once = choices.iter().any(|choice| choice.kind == "allow");
        let (kind, scope) = meaning(&option.label, once);
        choices.push(AskChoice {
            id: nth(&choices, kind),
            kind: kind.to_string(),
            label: option.label.clone(),
            key: match option.key {
                0 => String::new(),
                key => key.to_string(),
            },
            selected: option.selected,
            scope,
            ..AskChoice::default()
        });
    }
    // 框顶上的实线在屏幕上才读得到要做的事；它滚出去了就是没读全，不出记号
    let complete = !prompt.head.is_empty();
    let title = prompt.head.first().map_or("", |title| title.trim());
    fn lines(lines: &[String]) -> impl Iterator<Item = &str> {
        lines.iter().map(String::as_str)
    }
    let mut detail = match prompt.head.len() {
        0 | 1 => prompt.question.clone(),
        _ => unfold(lines(&prompt.head[1..]), cols.saturating_sub(1)).join("\n"),
    };
    // 调工具：标题写哪个服务的哪个工具，正文是参数
    let mut body = prompt.body.clone();
    let mut tool = None;
    if title == "Tool use" {
        if let Some(name) = mcp_tool(&detail, &prompt.foot) {
            detail.clear();
            tool = Some(name);
        } else if let Some((name, args)) = called(&prompt.body) {
            body = args;
            tool = Some(name);
        }
    }
    let about = match title {
        _ if kind != "approve" => "",
        _ if tool.is_some() => "tool",
        "Bash command" | "PowerShell command" => "command",
        "Edit file" | "Create file" | "Overwrite file" | "Edit notebook" => "edit",
        "Fetch" => "web",
        _ => "",
    };
    let mut guess = false;
    if about == "command" {
        (body, guess) = command(&body, cols);
    }
    // 为什么要问、要当心什么（这个命令会删东西、换了目录再跑 git），MCP 工具是做什么的
    for text in unfold(lines(&told(&prompt.foot)), cols.saturating_sub(FOOT_INSET)) {
        if !detail.is_empty() {
            detail.push('\n');
        }
        detail.push_str(&text);
    }
    AskView {
        state: match complete {
            true => Presence::Present,
            false => Presence::Unknown,
        },
        mark: match complete {
            true => mark(prompt, tool.as_deref()),
            false => String::new(),
        },
        kind: kind.to_string(),
        about: about.into(),
        detail,
        title: tool.unwrap_or_else(|| title.to_string()),
        body,
        guess,
        complete,
        // 没编号的要挪过去
        nav: (prompt.options.iter().any(|option| option.key == 0)).then(|| arrows("")),
        choices,
        ..AskView::default()
    }
}

/// 说明左边空的、`│` 占的几格
const FOOT_INSET: usize = 3;

/// 框里的命令，照窗口宽度折开的接回一行，要跑的到底是几行看得清楚。折在空格上的，空格留在下一行开头；一个词
/// 一行放不下的从中间断开：都直接接上。左边 ` │ `、右边一格不写字。`true` 是有从中间断开的：也可能是它自己在
/// 那里换了行，正好写满。
fn command(rows: &[String], cols: usize) -> (Vec<String>, bool) {
    let room = cols.saturating_sub(4);
    let mut out: Vec<String> = Vec::new();
    let mut guess = false;
    // 上一行写到第几格、它最后一个词有多长
    let (mut at, mut last) = (0, 0);
    for row in rows {
        let word = |text: &str| cells(text.split(' ').next().unwrap_or_default());
        let folded = match row.strip_prefix(' ') {
            // 缩进不会只空一格
            Some(rest) => !rest.starts_with(' ') && at + 1 + word(rest) > room,
            None => {
                let first = row.chars().next().map_or(0, width);
                at + first > room && last + word(row) > room
            }
        };
        match out.last_mut() {
            Some(line) if folded => {
                guess |= !row.starts_with(' ');
                line.push_str(row);
            }
            _ => out.push(row.clone()),
        }
        at = cells(row);
        last = cells(row.rsplit(' ').next().unwrap_or_default());
    }
    (out, guess)
}

/// 说明里去掉 MCP 工具的小标题（`About the fake — Delete Rows Tool:`）和全名（见 [`mcp_tool`]）。
fn told(foot: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut lines = foot.iter();
    while let Some(line) = lines.next() {
        // 窗口窄时折成几行
        if line.starts_with("About the ") {
            let mut last = line;
            while !last.ends_with("Tool:") {
                let Some(next) = lines.next() else { break };
                last = next;
            }
            out.push(String::new());
        } else if line.starts_with(THIS_TOOL) {
            (lines.by_ref()).find(|line| line.is_empty());
            out.push(String::new());
        } else {
            out.push(line.clone());
        }
    }
    out
}

/// 程序自己的工具：`Agent(Look at the parser)`，名字和参数。
fn called(body: &[String]) -> Option<(String, Vec<String>)> {
    let text = body.join("\n");
    let (name, args) = text.trim().strip_suffix(')')?.split_once('(')?;
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-');
    if name.is_empty() || name.len() > 40 || name.ends_with(' ') || !name.chars().all(plain) {
        return None;
    }
    Some((name.to_string(), args.lines().map(str::to_string).collect()))
}

/// MCP 工具的全名写在这后面
const THIS_TOOL: &str = "This tool: ";

/// `fake — Delete Rows Tool: (MCP)` 写成 `mcp__fake__Delete Rows`。窄屏幕上名字截短了，底下的说明（`foot`）
/// 最后一段 `This tool: fake — Delete Rows` 是全的。
fn mcp_tool(text: &str, foot: &[String]) -> Option<String> {
    let line = |text: String| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = line(text.to_string());
    let short = text.strip_suffix("(MCP)")?.trim();
    let whole = (foot.iter().rposition(|text| text.starts_with(THIS_TOOL)))
        .map(|at| line(foot[at..].join(" ")));
    let named = whole
        .as_deref()
        .and_then(|text| text.strip_prefix(THIS_TOOL));
    let (server, tool) = named.unwrap_or(short).split_once(" — ")?;
    let tool = tool.strip_suffix("Tool:").unwrap_or(tool).trim();
    Some(format!("mcp__{server}__{tool}"))
}

/// 提问的记号：按问话、要做的事（`tool` 是调的 MCP 工具）、每个选项的字算。选中项移到哪不算。
fn mark(prompt: &Prompt, tool: Option<&str>) -> String {
    let parts = [
        &prompt.question,
        &tool.map_or_else(|| prompt.head.concat(), str::to_string),
        &prompt.body.concat(),
    ];
    let labels = prompt.options.iter().map(|option| &option.label);
    digest(parts.into_iter().chain(labels).map(String::as_str))
}

/// 几段字的记号。窗口宽窄不同折行也不同：空白、折下来的行前面的 `│` 都不算。
fn digest<'a>(parts: impl Iterator<Item = &'a str>) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        let bare = |c: &char| !c.is_whitespace() && *c != '│';
        let part: String = part.chars().filter(bare).collect();
        hash.update(part.as_bytes());
        hash.update([0]);
    }
    let digest = hash.finalize();
    digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_plugin::proto::Line;

    const RULE: &str = "────────────────────────────────────────────────────────────";

    fn screen(lines: &[&str]) -> Screen {
        Screen {
            rev: 1,
            cols: 160,
            rows: lines.len() as u16,
            lines: (lines.iter())
                .map(|text| Line {
                    text: text.to_string(),
                    ..Line::default()
                })
                .collect(),
            ..Screen::default()
        }
    }

    #[test]
    fn 计划存在哪_窄的终端里折开了也接得回来() {
        let found = |lines: &[&str], cols: usize| {
            let rows: Vec<Row> = (lines.iter())
                .map(|text| Row {
                    text: text.to_string(),
                    ..Row::default()
                })
                .collect();
            plan_file(&rows, cols)
        };
        let whole = " ctrl+g to edit in Notepad · ~\\.claude\\plans\\neat-plan.md · esc to cancel";
        assert_eq!(
            found(&[whole], 160).as_deref(),
            Some("~\\.claude\\plans\\neat-plan.md")
        );
        let split = [
            " ctrl+g to edit in Notepad ·",
            " ~/.claude/plans/plan-create-hello-txt",
            " -containing-polished-bear.md · esc to",
            " cancel",
        ];
        assert_eq!(
            found(&split, 40).as_deref(),
            Some("~/.claude/plans/plan-create-hello-txt-containing-polished-bear.md")
        );
        assert_eq!(found(&[" esc to cancel"], 40), None);
    }

    #[test]
    fn 接口出错在重试的写出原话_不带倒数() {
        let seen = |line: &str| {
            let lines = [
                "❯ 你好",
                "",
                line,
                "  ⎿  If it persists, check your inference gateway (127.0.0.1)",
                "",
                RULE,
                "❯ ",
                RULE,
                "  esc to interrupt",
            ];
            let seen = view(&screen(&lines));
            assert_eq!((seen.screen, seen.busy), (ScreenKind::Input, Tri::Yes));
            seen.progress.unwrap().what
        };
        assert_eq!(
            seen("✻ 529 Overloaded · retrying in 12s · attempt 3/10"),
            "529 Overloaded · retrying · attempt 3/10"
        );
        assert_eq!(seen("✢ Considering… (4s · ↓ 77 tokens)"), "");
        // 回答里写着同样的字
        assert_eq!(seen("● API error · retrying in 1s · attempt 2/10"), "");
    }

    /// 聊的就是命令行程序的画面：回答里有一段确认框，下面是空着的、打着字的输入框。
    #[test]
    fn 回答里引用的确认框不算() {
        let quote = |ruled: bool, typed: &str| {
            let rule = if ruled { RULE } else { "" };
            let lines = [
                "● 屏幕上是这样：",
                rule,
                "   Bash command",
                "",
                "     rm -rf build",
                "",
                "   Do you want to proceed?",
                "   ❯ 1. Yes",
                "     2. No",
                "",
                "   Esc to cancel · Tab to amend",
                "",
                "  选 1 就行。",
                "",
                RULE,
                typed,
                RULE,
                "  ? for shortcuts",
            ];
            view(&screen(&lines))
        };
        for ruled in [true, false] {
            for (typed, draft) in [("❯ ", ""), ("❯ 那就选 1", "那就选 1")] {
                let seen = quote(ruled, typed);
                assert_eq!(seen.screen, ScreenKind::Input, "{ruled} {typed}");
                assert!(seen.can_send);
                assert_eq!(seen.ask.state, Presence::None);
                assert_eq!(seen.draft.text, draft);
            }
        }
    }

    /// 答完以后冒出来的选单画在输入框上方：按键归它，输入框里只有灰字建议。
    #[test]
    fn 输入框上方的选单() {
        let rule = "─".repeat(160);
        let show = |top: &str, foot: &str| {
            let lines = [
                "● 好",
                "",
                top,
                "  Teach auto mode about your environment?",
                "",
                "  Auto mode works better when it knows your environment. Takes about a minute.",
                "",
                "  ❯ 1. Yes",
                "    2. Not now",
                "    3. Don't show again",
                "",
                foot,
                "Opus 5.6 xhigh · ctx 44%",
                "",
                &rule,
                "❯ ",
                &rule,
                "  ⏵⏵ auto mode on (shift+tab to cycle)",
            ];
            view(&screen(&lines))
        };
        let seen = show(&rule, "  enter to confirm · esc to cancel");
        assert_eq!((seen.screen, seen.can_send), (ScreenKind::Ask, false));
        assert_eq!(seen.ask.title, "Teach auto mode about your environment?");
        let labels: Vec<&str> = (seen.ask.choices.iter())
            .map(|one| one.label.as_str())
            .collect();
        assert_eq!(labels, ["Yes", "Not now", "Don't show again", ""]);
        assert_eq!(seen.noise, [[0, 1], [12, 17]]);

        // 样子没见过的：请人到终端
        let seen = show(&rule, "  tab to preview · esc to cancel");
        assert_eq!((seen.screen, seen.can_send), (ScreenKind::Terminal, false));
        assert_eq!(seen.ask.kind, "dialog");

        // 没信任就退出了、又起了一次：上一次的框还留在屏幕上
        let left = [
            &*rule,
            " Trust this folder?",
            "",
            " ❯ No, exit",
            "   Yes, I trust this folder",
            "",
            " enter to confirm · esc to cancel",
            "",
            "Claude Code didn't start because this folder isn't trusted.",
            "$ claude",
            " ▐▛███▛█   Claude Code v2.1.358",
            "▝▜██████▀  Haiku 5.5 · Claude Max",
            "",
            &rule,
            "❯ ",
            &rule,
            "  ⏵⏵ bypass permissions on (shift+tab to cycle)",
        ];
        let seen = view(&screen(&left));
        assert_eq!((seen.screen, seen.can_send), (ScreenKind::Input, true));

        // 回答里引用的缩进两格
        let quoted = format!("  {}", "─".repeat(156));
        let seen = show(&quoted, "  enter to confirm · esc to cancel");
        assert_eq!((seen.screen, seen.can_send), (ScreenKind::Input, true));
    }

    #[test]
    fn 程序的菜单_一列选项指着一个才认_别的样子请人到终端() {
        let menu = |options: &[&str], foot: &str| {
            let mut lines = vec!["● 好", "", RULE, "  Pick one", "  Says what it is", ""];
            lines.extend(options);
            lines.extend(["", foot]);
            view(&screen(&lines))
        };
        let hint = "  ↑/↓ to navigate · enter to select · esc to cancel";
        let seen = menu(&["  ❯ First  Does one", "    2nd thing"], hint);
        assert_eq!(
            (seen.screen, seen.ask.kind.as_str()),
            (ScreenKind::Ask, "menu")
        );
        assert_eq!(seen.noise, [[0, 1]]);
        assert_eq!(
            (seen.ask.title.as_str(), seen.ask.detail.as_str()),
            ("Pick one", "Says what it is")
        );
        let shown: Vec<(&str, &str, &str, bool)> = (seen.ask.choices.iter())
            .map(|one| {
                (
                    one.id.as_str(),
                    one.label.as_str(),
                    one.hint.as_str(),
                    one.selected,
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("o1", "First", "Does one", true),
                ("o2", "2nd thing", "", false),
                ("cancel", "", "", false),
            ]
        );
        assert!(seen.ask.nav.is_some() && seen.ask.choices[2].key == "esc");
        // 指针挪了还是同一个提问；选项的字变了是另一个
        let moved = menu(&["    First  Does one", "  ❯ 2nd thing"], hint);
        assert_eq!(moved.ask.mark, seen.ask.mark);
        assert!(moved.ask.choices[1].selected);
        let other = menu(&["  ❯ First  Does one", "    3rd thing"], hint);
        assert_ne!(other.ask.mark, seen.ask.mark);
        // 不能按 Esc 关的没有「取消」
        let stuck = menu(&["  ❯ First", "    Second"], "  enter to confirm");
        assert_eq!(stuck.ask.choices.len(), 2);

        // 两个指针、没对齐、只有一项、选项和提示之间还有别的：都不当菜单，请人到终端（能关的给关）
        for options in [
            &["  ❯ First", "  ❯ Second"][..],
            &["  ❯ First", "      Second"],
            &["  ❯ First"],
            &["  ❯ First", "    Second", "", "  ● Extra control"],
        ] {
            let seen = menu(options, hint);
            assert_eq!(
                (seen.screen, seen.ask.kind.as_str(), seen.ask.title.as_str()),
                (ScreenKind::Terminal, "dialog", "Pick one"),
                "{options:?}"
            );
            assert_eq!(seen.ask.choices.len(), 1);
            assert_eq!(seen.ask.choices[0].key, "esc");
        }
    }

    #[test]
    fn 底下列着的主对话和子任务_看着谁指着谁() {
        let list = |rows: &[&str]| {
            let mut lines = vec!["● 好", "", RULE, "❯ ", RULE];
            lines.extend(rows);
            view(&screen(&lines))
        };
        let brief = |view: &View| -> Vec<(String, String, bool, bool)> {
            (view.mates.iter().flat_map(|mates| &mates.rows))
                .map(|one| (one.name.clone(), one.title.clone(), one.shown, one.pointed))
                .collect()
        };
        let row = |name: &str, title: &str, shown, pointed| {
            (name.to_string(), title.to_string(), shown, pointed)
        };
        let main = list(&[
            "  ⏵⏵ bypass permissions on (shift+tab to cycle) · ← for agents · ↓ to manage",
            "  ● main",
            "  ◯ side-android  查改动                                      3s · ↓ 15 tokens",
        ]);
        assert!(!main.away());
        assert_eq!(
            brief(&main),
            [
                row("main", "", true, false),
                row("side-android", "查改动", false, false)
            ]
        );
        let there = list(&[
            "  ↑/↓ to select",
            "  ◯ main",
            "❯ ● general-purpose  查 改动                      13s · ↓ 15 tokens · 1 queued",
        ]);
        assert!(there.away() && there.screen == ScreenKind::Input);
        assert_eq!(
            brief(&there),
            [
                row("main", "", false, false),
                row("general-purpose", "查 改动", true, true)
            ]
        );
        // 正看着的那一页，框的上边写着它的名字
        let edge = format!("{} @side-android ─", RULE);
        let short = view(&screen(&[
            "● 好",
            &edge,
            "❯ 给它的话",
            RULE,
            "  esc to stop",
        ]));
        assert!(short.away() && short.screen == ScreenKind::Input);
        assert_eq!(short.draft.text, "给它的话");
        // 没起名字的写派它做什么
        let edge = format!("{} 查 测试 ─", RULE);
        let there = view(&screen(&[
            "● 好",
            &edge,
            "❯ ",
            RULE,
            "  esc to stop",
            "  ◯ main",
            "  ● general-purpose  查 测试                13s · ↓ 15 tokens",
        ]));
        assert!(there.away() && there.screen == ScreenKind::Input);
        // 没有子任务的不列；对话里的「●」不算
        assert_eq!(
            list(&["  ⏵⏵ auto mode on (shift+tab to cycle)"]).mates,
            None
        );
    }

    #[test]
    fn 输入框_空的_有字_框以上的行不算() {
        let idle = view(&screen(&[
            "● 都过了",
            "",
            RULE,
            "❯ ",
            RULE,
            "  ⏵⏵ accept edits on (shift+tab to cycle)",
        ]));
        assert_eq!(
            (idle.screen, idle.busy, idle.can_send),
            (ScreenKind::Input, Tri::No, true)
        );
        assert_eq!(idle.draft.state, DraftState::Empty);
        assert_eq!(idle.ask.state, Presence::None);
        assert_eq!(idle.status.mode.as_deref(), Some("edits"));
        // 输入框顶上的线以上都不依据
        assert_eq!(idle.noise, vec![[0, 1]]);

        let busy = view(&screen(&[
            "● 先看看有哪些测试",
            "",
            "✻ Creating… (1m 5s · ↓ 2.3k tokens)",
            "  ⎿  Tip: 用 /clear 开新对话",
            "",
            RULE,
            "❯ 顺便把文档也改了",
            RULE,
            "  esc to interrupt",
        ]));
        assert_eq!(busy.busy, Tri::Yes);
        assert_eq!(busy.noise, vec![[0, 4]]);
        let progress = busy.progress.unwrap();
        assert_eq!((progress.secs, progress.why.as_str()), (Some(65), "work"));
        assert_eq!(busy.draft.state, DraftState::Text);
        assert_eq!(busy.draft.text, "顺便把文档也改了");
        // 状态行上没写模式：默认的那一种
        assert_eq!(busy.status.mode.as_deref(), Some("supervised"));

        let pasted = view(&screen(&[RULE, "❯ [Pasted text #1 +12 lines]", RULE]));
        assert_eq!(pasted.draft.state, DraftState::Folded);
        assert_eq!(pasted.draft.lines, Some(13));
        assert!(pasted.noise.is_empty());

        // 用户装的 mod 在输入框上面画的行：一直在变，不依据
        let modded = view(&screen(&[
            "● 都过了",
            "",
            "Opus 5.5 high · 100 tok/s · ctx 10% · 5h 10% resets 1h",
            "",
            RULE,
            "❯ ",
            RULE,
            "  ⏵⏵ auto mode on (shift+tab to cycle)",
        ]));
        assert_eq!(modded.noise, vec![[0, 3]]);
    }

    #[test]
    fn 确认框_读全了才出记号_选中项挪了记号不变() {
        let lines = [
            "● 我来跑一下测试",
            "",
            RULE,
            " Bash command",
            "",
            "   cargo test",
            "   Run the tests",
            "",
            " Do you want to proceed?",
            " ❯ 1. Yes",
            "   2. Yes, and don't ask again for cargo test commands in C:\\work\\repo",
            "   3. No",
            "",
            " Esc to cancel · Tab to amend",
        ];
        let first = view(&screen(&lines));
        assert_eq!(first.screen, ScreenKind::Ask);
        assert_eq!(first.ask.state, Presence::Present);
        assert!(first.ask.complete && !first.ask.mark.is_empty());
        assert_eq!(first.ask.title, "Bash command");
        let kinds: Vec<&str> = first.ask.choices.iter().map(|c| c.kind.as_str()).collect();
        assert_eq!(kinds, ["allow", "always", "deny"]);
        assert_eq!(first.ask.choices[1].key, "2");
        assert!(first.ask.choices[1].scope.contains("cargo test"));
        assert!(first.ask.choices[0].selected);

        // 选中项挪到第二项：还是这个提问
        let mut moved = lines;
        moved[9] = "   1. Yes";
        moved[10] = " ❯ 2. Yes, and don't ask again for cargo test commands in C:\\work\\repo";
        assert_eq!(view(&screen(&moved)).ask.mark, first.ask.mark);
        // 窗口窄了，命令折成两行：还是这个提问
        let mut narrow = lines.to_vec();
        narrow.splice(5..6, ["   cargo te", "   st"]);
        assert_eq!(view(&screen(&narrow)).ask.mark, first.ask.mark);
        // 命令不一样：是另一个提问
        let mut other = lines;
        other[5] = "   cargo build";
        assert_ne!(view(&screen(&other)).ask.mark, first.ask.mark);

        // 框顶滚出去了：没读全，不出记号、不给批准
        let cut = view(&screen(&lines[5..]));
        assert_eq!(cut.screen, ScreenKind::Ask);
        assert_eq!(cut.ask.state, Presence::Unknown);
        assert!(!cut.ask.complete && cut.ask.mark.is_empty());
    }

    #[test]
    fn 批准的几项_只有头一个_yes_是批准这一次() {
        let scoped = |kind, scope: &str| (kind, scope.to_string());
        assert_eq!(meaning("Yes", false), scoped("allow", ""));
        assert_eq!(meaning("Yes, run it", false), scoped("allow", ""));
        // 读项目外的文件：放开的是整个目录
        assert_eq!(
            meaning(r"Yes, allow reading from other\ from this project", true),
            scoped("always", r"reading from other\ from this project")
        );
        // 前面已经有一项「Yes」了，没见过的写法不当成批准这一次
        assert_eq!(meaning("Yes, open the gates", true), scoped("other", ""));
        assert_eq!(
            meaning("Yes, for this session", true),
            scoped("session", "for this session")
        );
        assert_eq!(
            meaning(
                "Yes, and switch to auto mode · auto mode handles these prompts for you",
                true
            ),
            scoped("session", "switch to auto mode")
        );
        assert_eq!(meaning("No", true), scoped("deny", ""));
    }

    #[test]
    fn 命令折开的几行接回一行_真的几行还是几行() {
        // 真程序 2.1.357 在三种宽度的窗口里画的
        let one = r#"echo "first part of a long line" && echo "second part of the same long line" && echo https://example.com/api/v1/items/with/a/long/path?limit=100 && curl -s --max-time 5 https://example.com/x | jq length"#;
        let two = [
            r#"echo "first part of a long line" && echo "second part of the same long line" && echo https://example.com/api/v1/items/with"#,
            "echo done && curl -s https://example.com/x",
        ];
        let read = |cols: usize, rows: &[&str]| {
            let rows: Vec<String> = rows.iter().map(|row| row.to_string()).collect();
            assert!(rows.iter().all(|row| cells(row) <= cols - 4));
            let (lines, guess) = command(&rows, cols);
            // 从一个词中间接起来的，也可能是它自己在那里换了行
            let starts = |row: &String| lines.iter().any(|line| line.starts_with(row));
            let cut = |row: &String| !row.starts_with(' ') && !starts(row);
            assert_eq!(guess, rows[1..].iter().any(cut), "{lines:?}");
            lines
        };
        assert_eq!(
            read(
                110,
                &[
                    r#"echo "first part of a long line" && echo "second part of the same long line" && echo"#,
                    " https://example.com/api/v1/items/with/a/long/path?limit=100 && curl -s --max-time 5 https://example.com/x",
                    " | jq length",
                ]
            ),
            [one]
        );
        assert_eq!(
            read(
                60,
                &[
                    r#"echo "first part of a long line" && echo "second part of"#,
                    r#" the same long line" && echo https://example.com/api/v1/"#,
                    "items/with/a/long/path?limit=100 && curl -s --max-time 5",
                    " https://example.com/x | jq length",
                ]
            ),
            [one]
        );
        assert_eq!(
            read(
                45,
                &[
                    r#"echo "first part of a long line" && echo"#,
                    r#" "second part of the same long line" &&"#,
                    " echo https://example.com/api/v1/items/wi",
                    "th/a/long/path?limit=100 && curl -s",
                    " --max-time 5 https://example.com/x | jq",
                    " length",
                ]
            ),
            [one]
        );
        assert_eq!(
            read(
                110,
                &[
                    r#"echo "first part of a long line" && echo "second part of the same long line" && echo"#,
                    " https://example.com/api/v1/items/with",
                    "echo done && curl -s https://example.com/x",
                ]
            ),
            two
        );
        assert_eq!(
            read(
                45,
                &[
                    r#"echo "first part of a long line" && echo"#,
                    r#" "second part of the same long line" &&"#,
                    " echo",
                    " https://example.com/api/v1/items/with",
                    "echo done && curl -s",
                    " https://example.com/x",
                ]
            ),
            two
        );
        // 缩进的几行、正好写满一行的
        let block = ["for f in *.log; do", "  gzip $f", " done"];
        assert_eq!(read(30, &block), block);
        let full = ["cargo build --release && ls", "cargo test"];
        assert_eq!(read(31, &full), full);
        // 正好写满、两边的词又都长：看不出是不是同一个词
        let long = ["curl https://example.com/abc", "/srv/tools/clean.sh --all"];
        assert_eq!(read(32, &long), [long.concat()]);
    }

    #[test]
    fn 调工具的确认_写哪个服务的哪个工具_说明里只留讲的话() {
        let foot = |lines: &[&str]| {
            lines
                .iter()
                .map(|line| line.to_string())
                .collect::<Vec<_>>()
        };
        // 标题窄窗口里省略了，全名在说明的最后一段
        let text = foot(&[
            "About the fake — Delete",
            "Rows Tool:",
            "Delete rows of a table",
            "",
            "This tool: fake — Delete",
            "Rows",
        ]);
        let cut = "fake — Delete Rows To… (MCP)";
        assert_eq!(
            mcp_tool(cut, &text).as_deref(),
            Some("mcp__fake__Delete Rows")
        );
        let left: Vec<String> = told(&text)
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect();
        assert_eq!(left, ["Delete rows of a table"]);
        // 程序自己的工具
        let own = called(&foot(&["Agent(Look at the parser", "(twice))"])).unwrap();
        assert_eq!(own.0, "Agent");
        assert_eq!(own.1, ["Look at the parser", "(twice)"]);
        assert!(called(&foot(&["cargo test (all)"])).is_none());
        assert!(called(&foot(&["echo $(date)"])).is_none());
    }

    #[test]
    fn 菜单要到终端操作_别的认不出() {
        let menu = view(&screen(&[
            " Select model",
            " ❯ Default (recommended)",
            "   Opus",
            "",
            " Enter to confirm · Esc to exit",
        ]));
        assert_eq!(menu.screen, ScreenKind::Terminal);
        assert!(!menu.hint.is_empty());
        let shell = view(&screen(&["PS C:\\work> ls", "a.txt", "PS C:\\work> "]));
        assert_eq!(shell.screen, ScreenKind::Unknown);
        assert_eq!(shell.busy, Tri::Unknown);
    }
}
