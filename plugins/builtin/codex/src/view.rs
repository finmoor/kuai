//! 认画面：一屏字 → 是哪种界面、在不在干活、输入框里的字、提问、状态行。纯函数；认不出就说认不出。
//!
//! Codex 的界面（0.179 上核对过，`--no-alt-screen` 和备用屏里一个样）：
//!
//! - **输入框**：上下两条满宽的线夹着，第一行以 `› ` 开头，续行缩进两格。空着时是淡色的占位字。线
//!   下面是 `  <模型> <思考深度> · <目录> · <标题>`（刚起来的头几秒没有；窗口窄的折成几行），再一行是
//!   快捷键提示。思考深度是 Ultra 的，`›` 换成 `»`；开头敲了 `!` 的（运行命令）换成 `!`，提示行写着
//!   `Shell mode`。
//! - **翻看对话**：空着输入框按 Esc 进，输入框还画着，最底下写着 `Browsing …`；再按 `/` 是找字，多一行
//!   `Find: …`。这时打的字、回车都不是给输入框的（回车是回退到那一句）。
//! - **在干活**：输入框顶上的线上面有一行 `• Working (12s • esc to interrupt)`；正往外写回答时没有
//!   这一行，最底下的提示行写着 `esc to interrupt`。
//! - **要人选的**（批准命令、信任目录、选模型、选权限）：输入框整个换成一块：标题、说明，一列编号的
//!   选项（`›` 指着一个，有的后面括号里写着快捷键，长的会折到下一行），最后一行是按键的提示。
//!   选项也有没编号的：`›` 指着一个，挪过去再回车。
//! - **盖在中间的一块**（开完全访问前的确认）：样子同上，但画在屏幕中间，左右两边露着底下的输入框。
//! - **问了、接着干活的**：输入框上面写着还有几题没答，打开了一题换下输入框（见 [`later`]）。
//! - **MCP 工具**：批准调用的列着名字、说明、头三个参数；要填的表单一次一格；要打开的网址单独一块。
//! - **整屏一页**（`Ctrl+A` 看命令、改动的全文，`/status` 这类）：盖着整屏，`q` 或 Esc 退出来。
//! - **分成两栏**：`/diff` 的改动停在右边，代理列表停在左边，中间一道竖线；窗口窄的盖住整屏。只看对话那一栏。
//! - **光标不在输入框里**：选择文字（`Ctrl+X [`）、查找停在一处、往上翻着。看不出在不在干活时照实说。
//! - 屏幕矮的，选项、标题画不全，写着 `↓`、`…`。
//!
//! 屏幕会被抓到画了一半的样子（线没画满）：线不满宽就当没有，等下一帧。

use fr_core::agent::{EditOp, FileEdit, TIER_STANDARD};
use fr_core::term_text::{cells, rejoin, strip_images, width};
use fr_plugin::proto::{
    AskChoice, AskView, Draft, DraftState, Fill, Line, Nav, Panel, PanelOption, Presence, Progress,
    Screen, ScreenKind, Status, Tri, View,
};
use sha2::{Digest, Sha256};

use crate::later;

/// 干活时那一行写的（能打断）
const INTERRUPT: &str = "esc to interrupt";
/// 刚起来、还没准备好时最底下写的
const STARTING: &str = "Waiting for startup";
const FRESH: &str = "? for shortcuts";
/// 输入框底下最多几行：窗口窄的，状态折成几行，加上找字、快捷键提示
const FOOT_ROWS: usize = 7;
/// 要人选的那一块最多往上找这么多行
const BLOCK_ROWS: usize = 40;
/// 按键的提示最多折成几行
const HINT_ROWS: usize = 3;
/// 菜单一屏最多列这么多项，再多的要翻
const LIST_ROWS: usize = 8;
/// 只能到终端里操作的一屏
const OPEN: &str = "终端里开着菜单或对话框";
/// 输入框空着时的占位字
const PLACEHOLDER: &str = "Ask Codex to do anything";
/// 输入框第一行的开头：说话、思考深度是 Ultra 时说话、运行命令
const PROMPTS: [char; 3] = ['›', '»', '!'];
/// 选择文字时才有的提示，写着 `q close` 的另认
const KEYS: [&str; 2] = ["enter/q/esc close", "esc clear"];
/// 批准命令、改文件的问话
const RUN: &str = "Would you like to run the following command?";
const CHANGE: &str = "Would you like to make the following edits?";
/// 状态行上思考深度的写法
const EFFORTS: [&str; 8] = [
    "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];

pub fn view(screen: &Screen) -> View {
    // 旁边还有一栏：只认对话那一栏
    let Some((talk, split)) = beside(screen) else {
        return single(screen, used(&screen.lines));
    };
    let mut view = view(&talk);
    if !split.leave.is_empty() {
        // 焦点不在对话这一栏时提示行空着，正往外写回答也看不出来
        if view.busy == Tri::No {
            view.busy = Tri::Unknown;
        }
        behind(&mut view, &split.hint, split.leave);
    }
    view
}

/// 输入框底下的字（模型、目录、会话名，按键的提示）。输入框不在、窗口太矮放不下的是空的。
pub fn foot(screen: &Screen) -> String {
    let talk = beside(screen).map(|(talk, _)| talk);
    let screen = talk.as_ref().unwrap_or(screen);
    let end = used(&screen.lines);
    let Some((_, bottom)) = input_box(screen, end) else {
        return String::new();
    };
    let rows = screen.lines.get(bottom + 1..end).unwrap_or_default();
    rows.iter()
        .map(|row| row.text.trim())
        .collect::<Vec<_>>()
        .join(" ")
}

/// 对话那一栏有几格宽：命令照它折行。旁边没有别的栏的是整个屏幕。
pub fn columns(screen: &Screen) -> u16 {
    beside(screen).map_or(screen.cols, |(talk, _)| columns(&talk))
}

/// 旁边还有一栏的：去掉那一栏，单独成一屏。
fn beside(screen: &Screen) -> Option<(Screen, Split)> {
    let end = used(&screen.lines);
    let split = split(&screen.lines[..end], screen.cols)?;
    let mut cursor = screen.cursor;
    cursor.col = cursor.col.saturating_sub(split.from as u16);
    let talk = Screen {
        rev: screen.rev,
        cols: (split.to - split.from) as u16,
        rows: screen.rows,
        alt: screen.alt,
        cursor,
        lines: (screen.lines[..end].iter())
            .map(|row| part(row, split.from, split.to))
            .collect(),
        ..Screen::default()
    };
    Some((talk, split))
}

/// 写着字的有几行（末尾的空行不算）。
fn used(rows: &[Line]) -> usize {
    (rows.iter().rposition(|row| !blank(row))).map_or(0, |last| last + 1)
}

/// 屏幕上只有对话这一栏（`end`：写着字的有几行）。
fn single(screen: &Screen, end: usize) -> View {
    let rows = &screen.lines;
    let mut view = View::default();
    if end == 0 {
        return view;
    }
    // 窗口窄，旁边那一栏盖住了对话。有竖线的是分成两栏、还没画好
    let first = (rows.iter().find(|row| !blank(row))).filter(|first| !first.text.contains('│'));
    if let Some((hint, leave)) = first.and_then(|first| aside(&first.text, &rows[end - 1].text)) {
        behind(&mut view, &hint, leave);
        return view;
    }
    // 盖住整屏的一页。批准的全文（`EXEC`、`PATCH`）底下是那个批准框，要人答；别的只给人看
    if let Some(name) = pager(rows, end) {
        view.screen = ScreenKind::Terminal;
        view.leave = "q".into();
        view.ask.state = Presence::None;
        view.hint = "终端里开着全文".into();
        let asked = match name.as_str() {
            "TRANSCRIPT" | "DIFF" => None,
            "EXEC" => Some(RUN),
            "PATCH" => Some(CHANGE),
            _ => Some(""),
        };
        if let Some(title) = asked {
            view.busy = Tri::No;
            view.ask = dialog(title, "q");
        }
        return view;
    }
    // 盖在中间、输入框还露在底下的询问：先答它，这时打的字进不了输入框
    if let Some(found) = middle(rows, end, screen.cols) {
        asked(&mut view, &found);
        return view;
    }
    if let Some((top, bottom)) = input_box(screen, end) {
        view.screen = ScreenKind::Input;
        view.can_send = true;
        view.ask.state = Presence::None;
        // 光标停在头一格
        let home = usize::from(screen.cursor.row) == top + 1 && screen.cursor.col == 2;
        view.draft = draft(&rows[top + 1..bottom], home);
        // 框占满了它能占的（30 行的窗口里 18 行），底下的状态行就没了；再长的在框里滚，只看得见末尾
        let filled = bottom + 1 >= end;
        if filled && view.draft.state == DraftState::Text {
            view.draft.state = DraftState::Partial;
        }
        // 线以上：对话、干活的那一行（计时一直在变）、斜杠命令的提示。判断只依据输入框和它底下的
        above(&mut view, top);
        view.later = later::queued(rows, top);
        // 在干活：线上面有计时的那一行；正往外写回答时那一行没了，提示行上写着能打断
        let working = (top.saturating_sub(6)..top)
            .rev()
            .find(|at| rows[*at].text.contains(INTERRUPT));
        let foot = rows.get(bottom + 1..end).unwrap_or_default();
        // 界面出来了、程序还没准备好：刚答完信任目录的写着正在启动；刚起来的头一两秒底下只有一行
        // 快捷键提示（还没有状态行），这时候可能马上换成信任目录的询问
        let fresh = working.is_none() && matches!(foot, [only] if only.text.trim() == FRESH);
        if fresh || foot.iter().any(|row| row.text.contains(STARTING)) {
            view.screen = ScreenKind::Starting;
            view.can_send = false;
            view.busy = Tri::No;
            return view;
        }
        let writing = foot.iter().any(|row| row.text.contains(INTERRUPT));
        if working.is_some() || writing {
            view.busy = Tri::Yes;
            view.progress = Some(Progress {
                secs: working.and_then(|at| elapsed(&rows[at].text)),
                why: "work".into(),
                what: working.map_or(String::new(), |at| {
                    reconnecting(&rows[at..top]).unwrap_or_else(|| running(&rows[..at]))
                }),
            });
        } else {
            // 状态行没了的，正往外写回答也看不出来
            view.busy = if filled { Tri::Unknown } else { Tri::No };
        }
        view.status = status(foot);
        if let Some((hint, leave)) = browsing(foot) {
            // 对话滚上去了，干活的那一行可能在屏幕外面
            if view.busy == Tri::No {
                view.busy = Tri::Unknown;
            }
            behind(&mut view, hint, leave);
        }
        return view;
    }
    // 问了、没停下来等的，打开了一题：打的字、回车都是给它的。退回去就是输入框
    if let Some((top, asked, leave)) = later::page(screen, end) {
        let working =
            (rows[..top].iter().rev().take(FOOT_ROWS)).find(|row| row.text.contains(INTERRUPT));
        if let Some(row) = working {
            view.busy = Tri::Yes;
            view.progress = Some(Progress {
                secs: elapsed(&row.text),
                why: "work".into(),
                ..Progress::default()
            });
        }
        above(&mut view, top);
        // 一题一个样：退了一题看得出来
        let title = asked.page.as_ref().map_or("", |page| page.title.as_str());
        behind(&mut view, &format!("终端里开着提问：{title}"), &leave);
        view.later = Some(asked);
        return view;
    }
    let found = (choice_block(rows, end, screen.cols))
        .or_else(|| form(rows, end, screen.cols))
        .or_else(|| {
            let last = &rows[end - 1].text;
            overlay(rows, end, screen.cols, last.len() - last.trim_start().len())
        });
    if let Some(found) = found {
        asked(&mut view, &found);
        view.panel = panel(&found);
        return view;
    }
    if let Some((top, title)) = page(rows, end) {
        view.screen = ScreenKind::Terminal;
        above(&mut view, top);
        view.hint = OPEN.into();
        view.ask = dialog(&title, "esc");
    }
    view
}

/// 焦点不在输入框上（在旁边那一栏、在翻看对话）：打的字进不去，先按 `leave` 关掉。
fn behind(view: &mut View, hint: &str, leave: &str) {
    view.screen = ScreenKind::Terminal;
    view.can_send = false;
    view.draft = Draft::default();
    view.panel = None;
    view.ask = AskView {
        state: Presence::None,
        ..AskView::default()
    };
    view.hint = hint.into();
    view.leave = leave.into();
}

/// 对话旁边的一栏：侧栏（`/diff`，头一行是标签 ` Diff  ×     +  ›`）、代理列表（按左方向键开的，头一行写着
/// `Group: Project` 或 `Command Center`）。窗口窄时盖住对话。照它的头一行、最后一行认，给说明、按什么键关掉
/// （空的是焦点在对话那边）。里面还有几层（查找、选择文字、帮助），说明里带着提示行，一层一个样。
fn aside(first: &str, last: &str) -> Option<(String, &'static str)> {
    let (first, last) = (first.trim(), last.trim());
    let tabs = first.contains(" ×")
        && (first.strip_suffix('›')).is_some_and(|text| text.trim_end().ends_with('+'));
    let list = first.contains("Group: ") || first.to_lowercase().contains("command center");
    // 焦点不在这一栏：`ctrl+x s focus sidebar`、`ctrl+x a focus Command Center`，在等人批准时空着
    let away = last.is_empty() || last.contains(" focus ");
    let name = match tabs {
        true => "侧栏",
        false if list && (away || last.contains("esc ")) => "代理列表",
        false => return None,
    };
    let leave = match away {
        true => "",
        false if selecting(last) => "q",
        // 旁支对话里 Esc 关不掉这一栏
        false if tabs && chats(first) && !last.contains("esc ") => "ctrl+x -",
        false => "esc",
    };
    Some((format!("终端里开着{name}：{last}"), leave))
}

/// 旁边开着侧栏，里面有旁支对话（不只是 ` Diff  ×`）。
pub fn side_chat(screen: &Screen) -> bool {
    let end = used(&screen.lines);
    let Some(first) = screen.lines[..end].iter().find(|row| !blank(row)) else {
        return false;
    };
    let tabs = match split(&screen.lines[..end], screen.cols) {
        Some(split) if split.from == 0 => slice(&first.text, split.to + 1, screen.cols.into()),
        Some(_) => return false,
        None => &first.text,
    };
    aside(tabs, "").is_some_and(|(hint, _)| hint.contains("侧栏")) && chats(tabs)
}

/// 侧栏的标签里有旁支对话的。
fn chats(tabs: &str) -> bool {
    (tabs.rsplit(" ×").skip(1)).any(|tab| !matches!(tab.trim(), "" | "Diff"))
}

/// 提示行写着正在选择文字（`Ctrl+X [`）：按 `q` 退出来。写法随宽度、选没选中变。
fn selecting(hint: &str) -> bool {
    (hint.trim().split(" · ")).any(|part| part.ends_with("q close") || KEYS.contains(&part))
}

/// 屏幕分成左右两栏：对话那一栏从第几格到第几格，另一栏的说明、按什么键关掉（见 [`aside`]）。
struct Split {
    from: usize,
    to: usize,
    hint: String,
    leave: &'static str,
}

fn split(rows: &[Line], cols: u16) -> Option<Split> {
    let (first, last) = (&rows.first()?.text, &rows.last()?.text);
    // 隔开两栏的竖线：每一行都在同一格
    let mut bars = Vec::new();
    let mut at = 0;
    for c in first.chars() {
        if c == '│' && rows.iter().all(|row| slice(&row.text, at, at + 1) == "│") {
            bars.push(at);
        }
        at += width(c);
    }
    let end = usize::from(cols);
    // 侧栏在右边，代理列表在左边；很宽的窗口两样都有，一次去掉一栏
    if let Some(&at) = bars.last()
        && let Some((hint, leave)) = aside(slice(first, at + 1, end), slice(last, at + 1, end))
    {
        return Some(Split {
            from: 0,
            to: at,
            hint,
            leave,
        });
    }
    let &at = bars.first()?;
    let (hint, leave) = aside(slice(first, 0, at), slice(last, 0, at))?;
    (at + 2 < end).then_some(Split {
        from: at + 2,
        to: end,
        hint,
        leave,
    })
}

/// 一行里从第 `from` 格到第 `to` 格的字。
fn slice(text: &str, from: usize, to: usize) -> &str {
    let mut cell = 0;
    let (mut start, mut end) = (text.len(), text.len());
    // 叠在别的字上的跟着那个字
    let shown = text.char_indices().filter(|(_, c)| width(*c) > 0);
    for (at, c) in shown {
        if cell >= from && start == text.len() {
            start = at;
        }
        if cell >= to {
            end = at;
            break;
        }
        cell += width(c);
    }
    &text[start.min(end)..end]
}

/// 一行里从第 `from` 格到第 `to` 格的那一段，另成一行。
fn part(row: &Line, from: usize, to: usize) -> Line {
    let whole = slice(&row.text, from, to);
    let text = whole.trim_end();
    // 整行后面这么多个字是淡色的，换成这一段里的
    let plain = row.text.chars().count().saturating_sub(row.faint);
    let before = (slice(&row.text, 0, from).chars()).count();
    let count = text.chars().count();
    Line {
        text: text.to_string(),
        wraps: cells(text) >= to - from,
        faint: count.min((before + count).saturating_sub(plain)),
        fills: (row.fills.iter())
            .filter(|fill| usize::from(fill.to) > from && usize::from(fill.from) < to)
            .map(|fill| Fill {
                from: fill.from.saturating_sub(from as u16),
                to: fill.to.min(to as u16) - from as u16,
                color: fill.color.clone(),
            })
            .collect(),
        at: row.at,
        ..Line::default()
    }
}

/// 屏幕上是要人选的一块。
fn asked(view: &mut View, block: &Block) {
    view.busy = Tri::No;
    above(view, block.top);
    view.ask = ask(block);
    view.folded = block.folded;
    view.screen = ScreenKind::Ask;
    // 没画全的、答不了的请人到终端
    if view.ask.kind == "dialog" {
        view.screen = ScreenKind::Terminal;
        view.hint = OPEN.into();
    }
}

/// 盖在中间的一块，底下还看得见输入框：提示行（`enter select · esc back`）从很里面写起，左右两边可能露着
/// 底下的字。输入框上方的横幅提示行只缩进两格，不算。
fn middle(rows: &[Line], end: usize, cols: u16) -> Option<Block> {
    (end.saturating_sub(BLOCK_ROWS)..end).rev().find_map(|at| {
        let text = rows[at].text.as_str();
        let from = text.rfind("  enter ")? + 2;
        let indent = cells(&text[..from]);
        let right = usize::from(cols).checked_sub(indent.checked_sub(2)?)?;
        let hint = slice(text, indent, right).trim_end();
        (indent >= 8 && hint.ends_with("esc back"))
            .then(|| overlay(rows, at + 1, cols, indent))
            .flatten()
    })
}

/// 占了整屏或下半屏的页面（`/status`、`/hooks`、`/resume`）：最后一行写着按 Esc 关。给它从第几行起、
/// 标题。
fn page(rows: &[Line], end: usize) -> Option<(usize, String)> {
    let foot = rows[end - 1].text.trim();
    // 按键之间隔着 `·`，或者两格以上的空白
    let keys = |text: &str| {
        (text.split(" · ").flat_map(|part| part.split("  ")))
            .map(str::trim)
            .any(|part| matches!(part, "esc close" | "esc back" | "esc exit" | "esc cancel"))
    };
    let from = end.saturating_sub(2);
    if !keys(foot) && !rows[from..end].iter().any(|row| keys(&row.text)) {
        return None;
    }
    // 提示行上面的空行、横线跳过去，再往上到连着两个空行、对话里的一条为止
    let blank = |at: usize| rows[at].text.trim().is_empty();
    let hints = (from..end).find(|&at| !blank(at))?;
    let mut top = hints;
    while top > 0 && (blank(top - 1) || rows[top - 1].text.starts_with('─')) {
        top -= 1;
    }
    let bottom = top;
    while top > 0 && end - top < BLOCK_ROWS {
        let text = &rows[top - 1].text;
        if text.starts_with('•') || (blank(top - 1) && (top < 2 || blank(top - 2))) {
            break;
        }
        top -= 1;
    }
    // 编号的选项没认成菜单：多半是画了一半，等下一帧
    if (rows[top..end].iter()).any(|row| item(&row.text, false).is_some()) {
        return None;
    }
    let resume = "Resume a previous session";
    let title = (rows[..bottom].iter())
        .map(|row| row.text.trim())
        .find(|text| *text == resume)
        .or_else(|| {
            (rows[top..bottom].iter())
                .map(|row| row.text.trim().trim_start_matches(">_").trim())
                .find(|text| !text.is_empty())
        })?;
    let title = title.split("  ").next().unwrap_or_default();
    Some((top, title.chars().take(80).collect()))
}

/// 在翻看对话、找字、选择文字、把对话滚上去了（`foot` 是输入框底下的几行）：给说明（几层的不一样）、按什么键
/// 退出来。提示行随宽度变，照里面的一项认。
fn browsing(foot: &[Line]) -> Option<(&'static str, &'static str)> {
    let (last, more) = foot.split_last()?;
    let last = last.text.trim();
    let has = |what: &str| last.split(" · ").any(|part| part == what);
    let find = has("esc cancel")
        && (more.last()).is_some_and(|row| row.text.trim_start().starts_with("Find:"));
    if find {
        Some(("终端里正在对话中查找", "esc"))
    } else if last.starts_with("Browsing ") {
        Some(("终端里正在翻看对话", "esc"))
    } else if selecting(last) {
        Some(("终端里正在对话中选择文字", "q"))
    } else if has("esc latest") || has("enter/esc latest") {
        // 停在找到的一处时回车发不出去，滚上去时 Esc 打断不了
        Some(("终端里的对话滚上去了", "esc"))
    } else {
        None
    }
}

/// 满宽的一条线。
fn rule(line: &Line, cols: u16) -> bool {
    let text = line.text.trim_end();
    let count = text.chars().count();
    count >= 20 && (cols == 0 || count == cols as usize) && text.chars().all(|c| c == '─')
}

/// 输入框的上边、下边各在第几行。
fn input_box(screen: &Screen, end: usize) -> Option<(usize, usize)> {
    let (rows, cols) = (&screen.lines, screen.cols);
    ruled(rows, end, cols).or_else(|| {
        let (top, bottom) = painted(rows, end, cols)?;
        // 对话里发过的话也是这个样子（底下是菜单时离屏幕底也近）：光标在里面的才是，在翻看对话时没有光标
        let typing = (top..=bottom).contains(&usize::from(screen.cursor.row));
        let foot = rows.get(bottom + 1..end).unwrap_or_default();
        (typing || browsing(foot).is_some()).then_some((top, bottom))
    })
}

/// 铺着底色的一块，上下各空一行（也铺着）。`end` 以下没有字了，空着的那一行可能在它外面。
fn painted(rows: &[Line], end: usize, cols: u16) -> Option<(usize, usize)> {
    let color = |at: usize| {
        let fill = rows.get(at)?.fills.first()?;
        (fill.from == 0 && fill.to >= cols).then_some(&fill.color)
    };
    let bottom = (end.saturating_sub(FOOT_ROWS + 1)..=end)
        .rev()
        .find(|&at| color(at).is_some())?;
    let top = (0..bottom)
        .rev()
        .take_while(|&at| color(at) == color(bottom))
        .last()?;
    let inside = rows.get(top + 1..bottom)?;
    let edges = blank(&rows[top]) && blank(&rows[bottom]);
    (edges && typed(inside)).then_some((top, bottom))
}

/// 输入框里的几行：头一行是提示符，后面的缩进两格。
fn typed(inside: &[Line]) -> bool {
    (inside.first()).is_some_and(|row| row.text.starts_with(PROMPTS))
        && (inside[1..].iter()).all(|row| row.text.is_empty() || row.text.starts_with("  "))
}

/// 上下两条线夹着的输入框。
fn ruled(rows: &[Line], end: usize, cols: u16) -> Option<(usize, usize)> {
    let bottom = (end.saturating_sub(FOOT_ROWS + 1)..end)
        .rev()
        .find(|&at| rule(&rows[at], cols))?;
    let top = (0..bottom).rev().find(|&at| rule(&rows[at], cols))?;
    typed(&rows[top + 1..bottom]).then_some((top, bottom))
}

/// 输入框里的字。`home`：光标停在头一格。
fn draft(inside: &[Line], home: bool) -> Draft {
    let Some(first) = inside.first() else {
        return Draft::default();
    };
    let shell = first.text.starts_with('!');
    let head = first.text.strip_prefix(PROMPTS).unwrap_or(&first.text);
    // 占位字：`›` 后面全是淡色的。旁边那一栏在同一行写着字的看不出深浅，照字和光标认
    let placeholder = (first.faint > 0 && first.faint >= head.chars().count())
        || (home && head.trim() == PLACEHOLDER);
    let head = match placeholder {
        true => "",
        false => head,
    };
    if inside.len() == 1 && head.trim().is_empty() && !shell {
        return Draft {
            state: DraftState::Empty,
            ..Draft::default()
        };
    }
    let mut text = if shell {
        "!".to_string()
    } else {
        String::new()
    };
    text.push_str(head.strip_prefix(' ').unwrap_or(head).trim_end());
    for (before, row) in inside.iter().zip(&inside[1..]) {
        // 写满了折下来的接着写，自己换的行另起
        if !before.wraps {
            text.push('\n');
        }
        text.push_str(row.text.strip_prefix("  ").unwrap_or(&row.text).trim_end());
    }
    // 贴进去的图片路径换成了附件的，框里是记号：只数个数
    let (text, images) = strip_images(&text);
    let chars = folded(&text);
    Draft {
        state: match chars {
            Some(_) => DraftState::Folded,
            None => DraftState::Text,
        },
        text,
        chars,
        images,
        ..Draft::default()
    }
}

/// 贴进去的很长、折成了 `[Pasted Content 3401 chars]` 的（分几次收到的有几个）：一共几个字，连框里另外写着的。
pub fn folded(text: &str) -> Option<u64> {
    const HEAD: &str = "[Pasted Content ";
    let mut parts = text.split(HEAD);
    let mut count = parts.next()?.chars().count() as u64;
    let mut any = false;
    for part in parts {
        let (chars, rest) = part.split_once(" chars]")?;
        count += chars.replace(',', "").parse::<u64>().ok()? + rest.chars().count() as u64;
        any = true;
    }
    any.then_some(count)
}

/// `rows` 最底下正在做的一样：`• Running npm test`、`▸ Calling server.tool`，在翻文件的是最后翻的那个
/// （`• Exploring` 底下的 `└ Read a.txt`）。做完的、说的话不算。
fn running(rows: &[Line]) -> String {
    let texts = rows.iter().rev().map(|row| row.text.trim());
    let mut under = "";
    for text in texts.filter(|text| !text.is_empty()).take(12) {
        let Some(head) = text.strip_prefix(['•', '◦', '▸']) else {
            if text.starts_with(['›', '■', '✔', '✗', '─']) {
                break;
            }
            under = if under.is_empty() { text } else { under };
            continue;
        };
        let head = head.trim_start();
        if head == "Exploring" {
            return under.trim_start_matches(['└', '│', ' ']).to_string();
        }
        let doing = head
            .strip_prefix("Running ")
            .or_else(|| head.strip_prefix("Calling "));
        // 说的话也是 `• ` 开头，写成一句的
        let said = |what: &str| {
            let end = what.strip_suffix(['.', ':', '…']);
            end.is_some_and(|rest| rest.ends_with(|c: char| c.is_alphabetic() || c == ')'))
        };
        return match doing {
            // 写不下、有几行的只写头一行
            Some(what) if under.starts_with('│') => format!("{what} …"),
            Some(what) if !said(what) => what.to_string(),
            _ => String::new(),
        };
    }
    String::new()
}

/// 连不上接口、程序自己在重试：干活那一行和它下面写着的原话，`Reconnecting... 1/4 · Unexpected status 503`。
fn reconnecting(rows: &[Line]) -> Option<String> {
    let (head, under) = rows.split_first()?;
    let said = head.text.trim().trim_start_matches(['•', '◦', '▸', ' ']);
    let said = said.split_once(" (")?.0;
    if !said.starts_with("Reconnecting") {
        return None;
    }
    let why = under
        .iter()
        .find_map(|row| row.text.trim().strip_prefix('└'));
    Some(match why.map(str::trim).filter(|why| !why.is_empty()) {
        Some(why) => format!("{said} · {why}"),
        None => said.to_string(),
    })
}

/// 干活那一行括号里写的用时：`(12s •`、`(1m 05s •`。
fn elapsed(text: &str) -> Option<u64> {
    fr_core::term_text::duration_secs(text.split_once('(')?.1.split('•').next()?.trim())
}

/// 输入框底下的状态行：`  GPT-6.2-Sol low · ~/repo`，窗口窄的折成几行。
fn status(foot: &[Line]) -> Status {
    // 模型的名字（可能带空格）、思考深度，后面是速度档（`fast`），标准的不写
    let whole = (foot.iter().map(|row| row.text.trim())).fold(String::new(), |mut all, row| {
        all.push_str(row);
        all.push(' ');
        all
    });
    let found = whole.split_once(" · ").and_then(|(head, _)| {
        let words: Vec<&str> = head.split_whitespace().collect();
        let at = (words.iter().rposition(|word| EFFORTS.contains(word))).filter(|at| *at > 0)?;
        let tier = words.get(at + 1).copied().unwrap_or(TIER_STANDARD);
        Some((words[..at].join("-"), words[at], tier))
    });
    match found {
        Some((model, effort, tier)) => Status {
            // 写的是名字（`GPT-6.2-Sol`、`GPT-6.1 Terra`），编号是它的小写、空格换成连字符
            model: Some(model.to_lowercase()),
            effort: Some(effort.to_string()),
            mode: None,
            tier: Some(tier.to_lowercase()),
        },
        None => Status::default(),
    }
}

/// 第 `top` 行以上都不依据。
fn above(view: &mut View, top: usize) {
    view.noise.clear();
    if top > 0 {
        view.noise.push([0, (top - 1) as u16]);
    }
}

struct Choice {
    label: String,
    /// 写在名字后面的说明
    hint: String,
    key: String,
    pointed: bool,
}

#[derive(PartialEq)]
enum Kind {
    /// 批准运行命令
    Command,
    /// 批准改文件
    Edit,
    /// 批准调 MCP 工具：`mcp__服务__工具`
    Tool(String),
    /// 批准别的（访问网络、额外的权限）
    Approve,
    /// 让人选一样
    Menu,
}

/// 要人选的一块。
struct Block {
    /// 这一块从第几行起
    top: usize,
    kind: Kind,
    title: String,
    /// 标题下面的说明，一段一行
    detail: Vec<String>,
    /// 要改的文件
    files: Vec<String>,
    /// 要运行的命令，一行行照屏幕上的：折下来的和自己换的行分不清，不接。要调的工具是它的参数
    body: Vec<String>,
    choices: Vec<Choice>,
    /// 提示行（小写）
    hint: String,
    /// 窗口矮，没画全
    folded: bool,
    /// 要打字的、一次填几格的：对话里答不了
    shut: bool,
}

/// 折下来的半行 `next` 接回 `text`（见 [`rejoin`]）。Codex 在词里的连字符后面也折，那里没有空格。
fn refold(text: &mut String, next: &str, full: bool, room: usize) {
    let mut last = text.chars().rev();
    let hyphen = last.next() == Some('-') && last.next().is_some_and(char::is_alphanumeric);
    match hyphen && next.starts_with(char::is_alphanumeric) {
        true => text.push_str(next),
        false => rejoin(text, next, full, room),
    }
}

/// 写着字的几行：空行隔开的是两段，一段里折下来的（上一行放不下它的头一个词）接回去。`label`：这一行是另起的
/// 一项。
fn lines(rows: &[Line], cols: u16, mut label: impl FnMut(&str) -> bool) -> Vec<String> {
    let edge = usize::from(cols).saturating_sub(2);
    let mut out: Vec<String> = Vec::new();
    // 上一行写到第几格；空行后面是另一段
    let mut before = None;
    for row in rows {
        let text = row.text.trim();
        if text.is_empty() {
            before = None;
            continue;
        }
        let word = cells(text.split(' ').next().unwrap_or_default());
        let own = label(text);
        let folded = !own && before.is_some_and(|at| at + 1 + word > edge);
        match out.last_mut().filter(|_| folded) {
            Some(last) => refold(last, text, before >= Some(edge), edge.saturating_sub(2)),
            None => out.push(text.to_string()),
        }
        before = Some(cells(row.text.trim_end()));
    }
    out
}

/// `Reason: …`、`Destination: …` 这样起头的。
fn labelled(text: &str) -> bool {
    text.split_once(':').is_some_and(|(name, rest)| {
        (rest.is_empty() || rest.starts_with(' '))
            && name.starts_with(|c: char| c.is_ascii_uppercase())
            && name.len() <= 24
            && name.bytes().all(|b| b.is_ascii_alphabetic() || b == b' ')
    })
}

fn blank(row: &Line) -> bool {
    row.text.trim().is_empty()
}

/// 一行选项：`› 1. Yes, proceed (y)`、`  2. No`。返回指着没有、名字从第几个字节起。编号只写到 9，再往后的只缩进
/// 着，前面有 9 号的（`long`）才认。
fn item(text: &str, long: bool) -> Option<(bool, usize)> {
    let pointed = text.starts_with('›');
    let at = match pointed {
        true => '›'.len_utf8(),
        false => 1,
    } + 1;
    let rest = (text.starts_with("  ") || text.starts_with("› ")).then(|| &text[at..])?;
    if let Some((number, _)) = rest.split_once(". ")
        && (1..=2).contains(&number.len())
        && number.bytes().all(|b| b.is_ascii_digit())
    {
        return Some((pointed, at + number.len() + 2));
    }
    let bare = (rest.strip_prefix("    "))
        .is_some_and(|name| !name.trim().is_empty() && !name.starts_with(' ') && (pointed || long));
    bare.then_some((pointed, at + 4))
}

/// 说明太长收起来了：`[… 16 lines] ctrl+a view all`。
fn cut(text: &str) -> bool {
    let text = text.trim_start();
    text.starts_with("[… ") && text.contains(" line")
}

/// 左边正好空两格的一行字，不是选项。
fn said(text: &str) -> bool {
    text.starts_with("  ") && !text.starts_with("   ") && item(text, false).is_none() && !cut(text)
}

/// 最后按键的提示（窗口窄的折成几行）从第几行起、写的什么（小写）。
fn hint(rows: &[Line], end: usize) -> Option<(usize, String)> {
    let from = (end.saturating_sub(HINT_ROWS)..end)
        .rev()
        .take_while(|&at| said(&rows[at].text))
        .find(|&at| rows[at].text.to_lowercase().contains("enter"))?;
    let all: Vec<&str> = rows[from..end].iter().map(|row| row.text.trim()).collect();
    Some((from, all.join(" ").to_lowercase()))
}

/// 一列选项占着哪几行（`first..last`）。
struct Span {
    first: usize,
    last: usize,
    /// 左边多空几格（表单里的是 2）
    shift: usize,
    /// 和提示行之间没有空行
    tight: bool,
    /// 底下写着箭头：后面还有
    more: bool,
    /// 有编号写不下的
    long: bool,
    /// 选项和提示行之间的补充（`Learn more: …`）
    note: Vec<String>,
}

impl Span {
    /// 第 `foot` 行起是提示行，它上面的一列选项。
    fn find(rows: &[Line], foot: usize, shift: usize) -> Option<Span> {
        let arrow = |at: usize| matches!(rows[at].text.trim(), "↓" | "↑");
        // 补充和选项隔着空行，最多两行
        let mut note = foot;
        while note > 0 && foot - note < 2 && said(&rows[note - 1].text) {
            note -= 1;
        }
        if note == 0 || !blank(&rows[note - 1]) {
            note = foot;
        }
        let mut last = note;
        while last > 0 && blank(&rows[last - 1]) {
            last -= 1;
        }
        let more = last > 0 && arrow(last - 1);
        let tight = last == foot && !more;
        if more {
            last -= 1;
        }
        let mut first = last;
        while first > 0 {
            let text = indented(&rows[first - 1].text, shift);
            if !arrow(first - 1) && item(text, false).is_none() && !text.starts_with("     ") {
                break;
            }
            first -= 1;
        }
        // 头一行是选项或者箭头，别的是上面的字
        while first < last && !arrow(first) {
            if item(indented(&rows[first].text, shift), false).is_some() {
                break;
            }
            first += 1;
        }
        let long = (first..last).any(|at| arrow(at) || rows[at].text.contains(" 9. "));
        (first < last).then(|| Span {
            first,
            last,
            shift,
            tight,
            more,
            long,
            note: (rows[note..foot].iter())
                .map(|row| row.text.trim().to_string())
                .collect(),
        })
    }

    /// 一个个选项。`hints`：名字后面隔着两格以上写的是说明（批准命令的那几项没有，命令里可能有几个空格）。
    fn choices(&self, rows: &[Line], cols: u16, hints: bool) -> Vec<Choice> {
        let edge = usize::from(cols).saturating_sub(2);
        let mut out: Vec<Choice> = Vec::new();
        // 说明那一栏从第几格起
        let mut col = None;
        let mut full = false;
        for row in &rows[self.first..self.last] {
            let text = indented(row.text.trim_end(), self.shift);
            let before = std::mem::replace(&mut full, cells(row.text.trim_end()) >= edge);
            let at = item(text, self.long);
            let start = at.map_or(text.len() - text.trim_start().len(), |(_, start)| start);
            let gap = (text[start..].find("  ")).filter(|_| hints);
            let (name, mut hint) = match gap {
                Some(gap) => (&text[start..start + gap], text[start + gap..].trim_start()),
                None => (&text[start..], ""),
            };
            let begins = text[..text.len() - hint.len()].chars().count();
            if let Some((pointed, _)) = at {
                if !hint.is_empty() {
                    col.get_or_insert(begins);
                }
                out.push(Choice {
                    label: name.trim().to_string(),
                    hint: hint.to_string(),
                    key: String::new(),
                    pointed,
                });
                continue;
            }
            // 折下来的半行：左边空到说明那一栏的是说明，别的先是名字
            let (Some(choice), false) = (out.last_mut(), text.trim().is_empty()) else {
                continue;
            };
            match col {
                Some(col) if start >= col => hint = text.trim_start(),
                Some(_) => refold(&mut choice.label, name.trim(), false, edge),
                None => refold(
                    &mut choice.label,
                    name.trim(),
                    before,
                    edge.saturating_sub(5),
                ),
            }
            if !hint.is_empty() {
                let room = edge.saturating_sub(col.unwrap_or_default() + self.shift);
                refold(&mut choice.hint, hint, before, room);
            }
        }
        for choice in &mut out {
            if let Some((label, key)) = hotkey(&choice.label) {
                (choice.key, choice.label) = (key, label);
            }
        }
        out
    }
}

/// 去掉左边 `shift` 格；没有空这么多的给个不是选项的字。
fn indented(text: &str, shift: usize) -> &str {
    match shift {
        0 => text,
        _ => text.strip_prefix("  ").unwrap_or("•"),
    }
}

/// 批准的问话的头一行。
fn approving(text: &str) -> bool {
    let text = text.trim_start();
    text.starts_with("Would you like to ") || text.starts_with("Do you want to approve ")
}

/// 批准的是什么，照问话认。
fn approval(title: &str) -> Kind {
    match title {
        RUN => Kind::Command,
        CHANGE => Kind::Edit,
        _ => Kind::Approve,
    }
}

/// 屏幕末尾是不是一块要人选的：标题、说明，一列选项（恰好指着一个），按键的提示。
fn choice_block(rows: &[Line], end: usize, cols: u16) -> Option<Block> {
    let (foot, hint) = hint(rows, end)?;
    let span = Span::find(rows, foot, 0)?;
    let mut bottom = span.first;
    while bottom > 0 && blank(&rows[bottom - 1]) {
        bottom -= 1;
    }
    let spaced = |at: usize| (at < 1 || blank(&rows[at - 1])) && (at < 2 || blank(&rows[at - 2]));
    // 批准的从最上面那句问话起：命令里也会有连着的空行，会有像问话的字，都要给人看到
    let mut up = bottom;
    while up > 0 && (blank(&rows[up - 1]) || rows[up - 1].text.starts_with("  ")) {
        up -= 1;
    }
    let asked = (up..bottom).find(|&at| {
        let text = &rows[at].text;
        said(text) && approving(text) && spaced(at)
    });
    // 别的：选项上面的空行再往上，到连着两个空行、对话里的一条（顶格的 `• `、`› `）为止
    let top = asked.unwrap_or_else(|| {
        let mut top = bottom;
        while top > 0 && bottom - top < BLOCK_ROWS {
            let text = &rows[top - 1].text;
            if text.starts_with(['•', '›']) || spaced(top) {
                break;
            }
            top -= 1;
        }
        top
    });
    // 连问话都收起来了的，看选项
    let answers = |row: &Line| {
        row.text.contains(". No, and tell Codex") || row.text.contains(". Yes, proceed (")
    };
    let menu = asked.is_none() && !rows[span.first..span.last].iter().any(answers);
    let choices = span.choices(rows, cols, menu);
    if choices.iter().filter(|choice| choice.pointed).count() != 1 {
        return None;
    }
    let block = &rows[top..bottom];
    let clipped = block.iter().any(|row| cut(&row.text));
    // 窗口矮：说明收起来了，后面的选项没画出来（有的写着箭头，有的只是和提示行之间的空行也没了）
    let folded = match menu {
        true => {
            (span.more && choices.len() < LIST_ROWS) || (span.tight && !hint.contains("↑ ↓ move"))
        }
        false => {
            clipped
                || span.more
                || span.tight && choices.last().is_none_or(|last| last.key != "esc")
        }
    };
    if choices.len() < 2 && !folded {
        return None;
    }
    let command = (block.iter()).position(|row| !menu && row.text.starts_with("  $ "));
    let (text, body) = block.split_at(command.unwrap_or(block.len()));
    let body = (body.iter().enumerate())
        .filter(|(_, row)| !cut(&row.text))
        .map(|(at, row)| {
            let line = row.text.trim_end();
            let line = line.strip_prefix("  ").unwrap_or(line);
            match at {
                0 => line.strip_prefix("$ ").unwrap_or(line).to_string(),
                _ => line.to_string(),
            }
        })
        .collect();
    // 网址写在 `URL` 下面一行
    let mut url = false;
    let own = |text: &str| std::mem::replace(&mut url, text == "URL") || labelled(text);
    let mut said = (lines(text, cols, own).into_iter()).filter(|line| !cut(line));
    let mut title = said.next().unwrap_or_default();
    let (mut detail, mut files): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    for line in said.chain(span.note) {
        match line.split_once(": ") {
            Some(("Destination", path)) if !menu => files.push(path.to_string()),
            Some(("Reason", why)) if !menu => detail.push(why.to_string()),
            // 平常都一样的
            Some(("Environment", "local")) => {}
            Some(("Description", "Apply proposed file edits")) if !menu => {}
            _ => detail.push(line),
        }
    }
    // MCP 服务请人打开网址：问的话写在 `Action required` 下面。放不下的几行直接没了，没有记号：占满了屏幕的
    // 都当成没画全
    let link = title == "Action required";
    let folded = folded || link && top <= 1;
    if link && let Some(url) = detail.iter().position(|line| line == "URL") {
        detail.remove(url);
        if let Some(asked) = url.checked_sub(1).filter(|&at| !labelled(&detail[at])) {
            title = detail.remove(asked);
        }
    }
    if title.is_empty() && !folded {
        return None;
    }
    Some(Block {
        top,
        kind: match menu {
            true => Kind::Menu,
            false => approval(&title),
        },
        title,
        detail,
        files,
        body,
        choices,
        hint,
        folded,
        shut: false,
    })
}

/// MCP 服务要人答的：第一行写着 `Field 1/3`，下面是问的话、这一格的名字，一列选项（比别处多空两格）或者打字的
/// 框。调工具前的批准也是这个样子。
fn form(rows: &[Line], end: usize, cols: u16) -> Option<Block> {
    let field = |row: &Line| -> Option<bool> {
        let count = row.text.strip_prefix("  Field ")?.split(' ').next()?;
        let (_, of) = count.split_once('/')?;
        Some(of.parse::<u16>().ok()? > 1)
    };
    let (foot, hint) = hint(rows, end)?;
    let (top, many) = (0..foot)
        .rev()
        .find_map(|at| Some((at, field(&rows[at])?)))?;
    if top > 0 && !blank(&rows[top - 1]) {
        return None;
    }
    let span = Span::find(rows, foot, 2).filter(|span| span.first > top);
    let text = &rows[top + 1..span.as_ref().map_or(foot, |span| span.first)];
    let choices = (span.as_ref()).map_or(Vec::new(), |span| span.choices(rows, cols, true));
    let first = text.iter().position(blank).unwrap_or(text.len());
    let mut said = lines(&text[..first], cols, labelled);
    let tool = said.first().and_then(|line| mcp_tool(line));
    // 露出来的不是全部：`option 1/4 | enter to submit`
    let all = (hint.strip_prefix("option "))
        .and_then(|rest| rest.split(' ').next()?.split_once('/')?.1.parse().ok())
        .unwrap_or(choices.len());
    let mut block = Block {
        top,
        kind: Kind::Menu,
        title: String::new(),
        detail: Vec::new(),
        files: Vec::new(),
        body: Vec::new(),
        folded: choices.len() < all || tool.is_some() && choices.is_empty(),
        shut: many || choices.len() < 2,
        choices,
        hint,
    };
    if let Some(tool) = tool {
        block.title = said.remove(0);
        block.kind = Kind::Tool(tool);
        // 参数一行一个
        let named = |text: &str| {
            let name =
                (text.split_once(": ")).map_or(text.strip_suffix(':'), |(name, _)| Some(name));
            name.is_some_and(|name| !name.contains(char::is_whitespace))
        };
        block.body = lines(&text[first..], cols, named);
        block.shut = false;
        return Some(block);
    }
    said.extend(lines(&text[first..], cols, labelled));
    let asked = said.iter().position(|line| !labelled(line))?;
    block.title = said.remove(asked);
    block.detail = said;
    Some(block)
}

/// `Allow the fake MCP server to run tool "delete_rows"?` → `mcp__fake__delete_rows`。
fn mcp_tool(line: &str) -> Option<String> {
    let (who, tool) = (line.strip_prefix("Allow ")?).split_once(" to run tool \"")?;
    let who = who.strip_prefix("the ").unwrap_or(who);
    let who = who.strip_suffix(" MCP server").unwrap_or(who);
    Some(format!("mcp__{who}__{}", tool.strip_suffix("\"?")?))
}

/// 盖住整屏、能翻的一页：第一行是 `/ E X E C / / /`，最后写着 `q close`。返回它的名字（`EXEC`）。
fn pager(rows: &[Line], end: usize) -> Option<String> {
    let (name, _) = rows.first()?.text.strip_prefix("/ ")?.split_once(" /")?;
    let spelled = name.split(' ').all(|one| one.len() == 1);
    let closes = (rows[end.saturating_sub(HINT_ROWS)..end].iter())
        .any(|row| row.text.contains("q close") || row.text.contains("q to quit"));
    (spelled && closes).then(|| name.replace(' ', ""))
}

/// 盖在屏幕中间的一块：提示行缩进着，左右两边是底下露出来的字。照它的左边（提示行往左两格）和对称
/// 的右边切出来，再当平常的一块认。
fn overlay(rows: &[Line], end: usize, cols: u16, indent: usize) -> Option<Block> {
    let left = indent.checked_sub(2).filter(|left| *left >= 2)?;
    let width = (cols as usize)
        .checked_sub(left * 2)
        .filter(|width| *width >= 20)?;
    let from = end.saturating_sub(BLOCK_ROWS);
    // 铺着底色的，这一块就到铺着的那几行（提示行在它下面，不铺）
    let filled = |row: &Line| {
        (row.fills.iter())
            .any(|fill| usize::from(fill.from) == left && usize::from(fill.to) == left + width)
    };
    let painted = rows[from..end].iter().any(filled);
    let last = (from..end).rfind(|&at| filled(&rows[at])).unwrap_or(from);
    let cut: Vec<Line> = (from..end)
        .map(|at| {
            let row = &rows[at];
            let text = slice(&row.text, left, left + width).trim_end();
            // 这一块里的字都缩进两格（选项的 `›` 顶着左边）；顶着左边写别的是底下露出来的，到此为止
            let inside = text.is_empty() || text.starts_with("  ") || text.starts_with("› ");
            let inside = inside && (!painted || at > last || filled(row));
            Line {
                text: match inside {
                    true => text.to_string(),
                    false => "•".into(),
                },
                ..Line::default()
            }
        })
        .collect();
    let mut block = choice_block(&cut, cut.len(), width as u16)?;
    block.top += from;
    Some(block)
}

/// 选项末尾括号里的快捷键：`Yes, proceed (y)` → (`Yes, proceed`, `y`)。
fn hotkey(label: &str) -> Option<(String, String)> {
    let (head, tail) = label.trim_end().rsplit_once(" (")?;
    let key = tail.strip_suffix(')')?;
    let short = key == "esc" || (key.len() == 1 && key.bytes().all(|b| b.is_ascii_alphanumeric()));
    short.then(|| (head.trim_end().to_string(), key.to_string()))
}

/// 选项的名字和是不是现在用着的：用着的后面写着 `(current)`。
fn current(label: &str) -> (String, bool) {
    match label.trim_end().strip_suffix("(current)") {
        Some(name) => (name.trim_end().to_string(), true),
        None => (label.to_string(), false),
    }
}

/// 批准的一项是什么意思、不再询问的放开到什么范围。
fn meaning(kind: &Kind, label: &str) -> (&'static str, String) {
    let lower = label.to_lowercase();
    if let Kind::Tool(_) = kind {
        let kind = match lower.as_str() {
            "allow" => "allow",
            "allow for this session" => "session",
            "always allow" => "always",
            "cancel" => "deny",
            _ => "other",
        };
        return (kind, String::new());
    }
    let ends = |with: &[&str]| with.iter().any(|with| lower.ends_with(with));
    let here = ends(&["this session", "this conversation"]);
    if let Some((_, what)) = label.split_once("don't ask again for ") {
        // 命令写的是开头几个词，改文件的只管这一个会话
        let scope = match what.strip_prefix("commands that start with ") {
            Some(start) => format!("{} *", start.trim_matches('`')),
            None => what.trim_end_matches(" in this session").to_string(),
        };
        return match here || *kind == Kind::Edit {
            true => ("session", scope),
            false => ("always", scope),
        };
    }
    let kind = match lower.split([',', ' ']).next() {
        Some("yes") if here => "session",
        Some("yes") if ends(&["in the future"]) => "always",
        Some("yes") if lower.contains("strict") => "other",
        Some("yes") => "allow",
        Some("no") if lower.contains("block") => "other",
        Some("no") => "deny",
        Some("cancel") => "cancel",
        _ => "other",
    };
    (kind, String::new())
}

fn ask(block: &Block) -> AskView {
    if block.folded || block.shut {
        return dialog(&block.title, "esc");
    }
    let menu = block.kind == Kind::Menu;
    let mut choices: Vec<AskChoice> = Vec::new();
    for (at, choice) in block.choices.iter().enumerate() {
        let (mut kind, scope) = match menu {
            // 打开网址那一块的 `Back` 就是关掉
            true if matches!(choice.label.as_str(), "Cancel" | "Back") => ("cancel", String::new()),
            true => ("other", String::new()),
            false => meaning(&block.kind, &choice.label),
        };
        let same = |kind: &str| choices.iter().filter(|one| one.kind == kind).count();
        // 有「不运行、接着干」的，按 Esc 的是停下
        if kind == "deny" && same("deny") > 0 && choice.key == "esc" {
            kind = "abort";
        }
        // 只有头一个「Yes」是批准这一次，再来的没见过的照程序的原话显示
        if kind == "allow" && same("allow") > 0 {
            kind = "other";
        }
        choices.push(AskChoice {
            id: match (menu, same(kind)) {
                (true, _) if kind != "cancel" => format!("o{}", at + 1),
                (_, 0) => kind.to_string(),
                (_, more) => format!("{kind}{}", more + 1),
            },
            kind: kind.to_string(),
            label: current(&choice.label).0,
            key: match &block.kind {
                Kind::Tool(_) if kind == "deny" => "esc".into(),
                _ => choice.key.clone(),
            },
            selected: choice.pointed,
            scope,
            hint: match menu {
                true => choice.hint.clone(),
                false => String::new(),
            },
            current: current(&choice.label).1,
            ..AskChoice::default()
        });
    }
    // 提示行写着 Esc 能退、选项里又没有按 Esc 的那一项：多一个「取消」
    let escapes = block.hint.contains("esc")
        && !(choices.iter()).any(|one| one.key == "esc" || one.kind == "cancel");
    if escapes {
        choices.push(AskChoice {
            id: "cancel".into(),
            kind: "cancel".into(),
            key: "esc".into(),
            ..AskChoice::default()
        });
    }
    let parts = ([block.title.as_str()].into_iter())
        .chain(block.detail.iter().map(String::as_str))
        .chain(block.files.iter().map(String::as_str))
        .chain(block.body.iter().map(String::as_str))
        .chain(["\u{1}"])
        .chain(block.choices.iter().map(|choice| choice.label.as_str()));
    // 只写着文件名，改了什么由 [`crate::original`] 去记录里找
    let files = (block.files.iter())
        .map(|path| FileEdit::new(path.as_str(), EditOp::Other, Vec::new()))
        .collect();
    AskView {
        state: Presence::Present,
        mark: digest(parts),
        kind: match menu {
            true => "menu".into(),
            false => "approve".into(),
        },
        about: match &block.kind {
            Kind::Command => "command".into(),
            Kind::Edit => "edit".into(),
            Kind::Tool(_) => "tool".into(),
            Kind::Approve | Kind::Menu => String::new(),
        },
        title: match &block.kind {
            Kind::Tool(name) => name.clone(),
            _ => block.title.clone(),
        },
        detail: block.detail.join("\n"),
        body: block.body.clone(),
        files,
        complete: true,
        // 查到原文的去掉（`original.rs`）
        guess: block.kind == Kind::Command,
        choices,
        nav: Some(Nav {
            prev: "up".into(),
            next: "down".into(),
            // 有「只管这一个会话」的键就用它：回车这时是存成以后的默认
            confirm: hint_key(&block.hint, "session").unwrap_or_else(|| "enter".into()),
            ..Nav::default()
        }),
        ..AskView::default()
    }
}

/// 要到终端操作的：只说有这么个东西，按 `key` 能关掉。
fn dialog(title: &str, key: &str) -> AskView {
    AskView {
        state: Presence::Present,
        mark: digest(["dialog", title].into_iter()),
        kind: "dialog".into(),
        title: title.to_string(),
        complete: true,
        choices: vec![AskChoice {
            id: "cancel".into(),
            kind: "cancel".into(),
            key: key.into(),
            ..AskChoice::default()
        }],
        ..AskView::default()
    }
}

/// `/model` 开出来的两层（先选模型，再选思考深度）、`/permissions` 开出来的一层。kuaid 替人换选项时
/// 照它挪，按「只管这一个会话」的键。
fn panel(block: &Block) -> Option<Panel> {
    let id = match block.title.as_str() {
        "Select Model and Effort" => "model",
        "Update Model Permissions" => "mode",
        title if title.starts_with("Select Reasoning Level") => "effort",
        // 思考深度那一层的 `More reasoning…` 里面：max、ultra
        "Advanced Reasoning" => "effort",
        _ => return None,
    };
    let options: Vec<PanelOption> = (block.choices.iter())
        .map(|choice| {
            // 名字后面括号里的记号（当前的、默认的）不算名字
            let name = (choice.label.split(" (").next().unwrap_or_default()).trim();
            let lower = name.to_lowercase();
            PanelOption {
                id: match (id, lower.as_str()) {
                    ("effort", "extra high") => "xhigh".into(),
                    // 统一的几种权限模式
                    ("mode", "read only") => "supervised".into(),
                    ("mode", "ask for approval") => "edits".into(),
                    ("mode", "approve for me") => "auto".into(),
                    ("mode", "full access") => "full".into(),
                    _ => lower.replace(' ', "-"),
                },
                label: name.to_string(),
                pointed: choice.pointed,
                more: id == "effort" && name.ends_with('…'),
                current: current(&choice.label).1,
                hint: choice.hint.clone(),
            }
        })
        .collect();
    let deeper = options.iter().any(|one| one.pointed && one.more);
    Some(Panel {
        id: id.into(),
        options,
        prev: "up".into(),
        next: "down".into(),
        apply: match id {
            // 选模型这一层回车只是进下一层
            "model" => "enter".into(),
            // 选了只在这个会话里生效（0.179 上核对过不写配置）
            "mode" => hint_key(&block.hint, "select")?,
            // 指着的是进下一层的那一项
            _ if deeper => hint_key(&block.hint, "select")?,
            // 提示行上没有「只管这一个会话」的键：不替人按（回车可能是存成以后的默认）
            _ => hint_key(&block.hint, "session")?,
        },
    })
}

/// 提示行上写着做 `what` 的键。「只管这一个会话」（`session`）：`enter default · s session · esc back`
/// 是 `s`，`enter session · esc back` 是回车。哪种看程序当时给的，没有就是 None。
fn hint_key(hint: &str, what: &str) -> Option<String> {
    hint.split('·').find_map(|part| {
        let (key, does) = part.trim().split_once(' ')?;
        (does.trim() == what).then(|| key.to_string())
    })
}

/// 按内容算的记号：同一个提问每次看到都一样，换了一个就不一样。空白不算：换了宽度折行的地方不一样。
fn digest<'a>(parts: impl Iterator<Item = &'a str>) -> String {
    let mut hash = Sha256::new();
    for part in parts.flat_map(str::split_whitespace) {
        hash.update(part.as_bytes());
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

    const RULE: &str = "────────────────────────────────────────";

    /// 一屏字，`filled` 那几行铺着底色，光标在第 `row` 行。
    fn painted_screen(lines: &[&str], filled: &[std::ops::Range<usize>], row: u16) -> Screen {
        let mut screen = screen(&lines.iter().map(|text| (*text, 0)).collect::<Vec<_>>());
        for (nth, rows) in filled.iter().enumerate() {
            for line in &mut screen.lines[rows.clone()] {
                line.fills = vec![Fill {
                    from: 0,
                    to: 40,
                    color: format!("48;5;{}", 230 + nth),
                }];
            }
        }
        screen.cursor.row = row;
        screen
    }

    #[test]
    fn 铺着底色的输入框_发过的话不当成它() {
        let foot = "  gpt-6.2-sol low · ~/app";
        // 在最底下：下面空着的一行也铺着
        let talk = [
            "",
            "› 你好",
            "",
            "",
            "• 好",
            "",
            "",
            "› 写到一半",
            "  第二行",
            "",
            foot,
        ];
        let view = view(&painted_screen(&talk, &[0..3, 6..10], 7));
        assert_eq!((view.screen, view.can_send), (ScreenKind::Input, true));
        assert_eq!(view.draft.text, "写到一半\n第二行");
        assert_eq!(view.status.model.as_deref(), Some("gpt-6.2-sol"));
        // 字多得把底下的状态行挤没了
        let long = ["• 好", "", "› 前面还有", "  末尾", ""];
        let view = super::view(&painted_screen(&long, &[1..5], 3));
        assert_eq!(view.draft.state, DraftState::Partial);
        assert_eq!(view.draft.text, "前面还有\n末尾");
        // 输入框换成了别的，剩下发过的话：光标不在那里
        let asked = ["", "› 你好", "", "", "  没见过的一屏"];
        let view = super::view(&painted_screen(&asked, &[0..3], 4));
        assert_eq!((view.screen, view.can_send), (ScreenKind::Unknown, false));
        // 在翻看对话时没有光标
        let browse = ["", "› ", "", foot, "  Browsing · esc back"];
        let view = super::view(&painted_screen(&browse, &[0..3], 4));
        assert_eq!(
            (view.screen, view.leave.as_str()),
            (ScreenKind::Terminal, "esc")
        );
    }

    fn screen(lines: &[(&str, usize)]) -> Screen {
        Screen {
            rev: 1,
            cols: 40,
            rows: lines.len() as u16,
            lines: (lines.iter())
                .map(|(text, faint)| Line {
                    text: text.to_string(),
                    faint: *faint,
                    ..Line::default()
                })
                .collect(),
            ..Screen::default()
        }
    }

    #[test]
    fn 按格子截_附加字符跟着前一个字() {
        assert_eq!(slice("ab中文cd", 1, 6), "b中文");
        assert_eq!(slice("ที่นี่ │ x", 0, 2), "ที่นี่");
        assert_eq!(slice("ที่นี่ │ x", 3, 4), "│");
        assert_eq!(slice("ab", 5, 9), "");
    }

    #[test]
    fn 输入框_空着是占位字_有字读出来_干活看线上面那一行() {
        let idle = view(&screen(&[
            ("• OK", 0),
            ("", 0),
            (RULE, 0),
            ("› Ask Codex to do anything", 25),
            (RULE, 0),
            ("  GPT-6.2-Sol low · ~/repo", 0),
            ("  ? for shortcuts", 0),
        ]));
        assert_eq!(idle.screen, ScreenKind::Input);
        assert_eq!(idle.draft.state, DraftState::Empty);
        assert_eq!(idle.busy, Tri::No);
        assert_eq!(idle.status.model.as_deref(), Some("gpt-6.2-sol"));
        assert_eq!(idle.status.effort.as_deref(), Some("low"));
        assert_eq!(idle.status.tier.as_deref(), Some("default"));
        let line = |text: &str| Line {
            text: text.to_string(),
            ..Line::default()
        };
        let fast = status(&[line("  GPT-6.1 Terra xhigh fast · ~/repo")]);
        assert_eq!(fast.model.as_deref(), Some("gpt-6.1-terra"));
        assert_eq!(fast.effort.as_deref(), Some("xhigh"));
        assert_eq!(fast.tier.as_deref(), Some("fast"));
        assert_eq!(idle.noise, vec![[0, 1]]);

        let typed = view(&screen(&[
            ("• Working (1m 05s • esc to interrupt)", 0),
            ("", 0),
            (RULE, 0),
            ("› first line", 0),
            ("  second", 0),
            (RULE, 0),
            ("  ? for shortcuts", 0),
        ]));
        assert_eq!(typed.draft.state, DraftState::Text);
        assert_eq!(typed.draft.text, "first line\nsecond");
        assert_eq!(typed.busy, Tri::Yes);
        assert_eq!(typed.progress.unwrap().secs, Some(65));
        assert_eq!(typed.status, Status::default());

        // 连不上接口，在重试
        let again = view(&screen(&[
            ("• Reconnecting... 1/4 (0s • esc to interrupt)", 0),
            ("  └ Unexpected status 503 Service Unavailable", 0),
            ("", 0),
            (RULE, 0),
            ("› Ask Codex to do anything", 25),
            (RULE, 0),
            ("  ? for shortcuts", 0),
        ]));
        let progress = again.progress.unwrap();
        assert_eq!(progress.secs, Some(0));
        assert_eq!(
            progress.what,
            "Reconnecting... 1/4 · Unexpected status 503 Service Unavailable"
        );

        // 开头敲了 `!`，要运行命令
        let shell = |first: &str, faint: usize| {
            let rows = [("• OK", 0), (RULE, 0), (first, faint), (RULE, 0)];
            let foot = [("  GPT-6.2-Sol low · ~/repo", 0), ("  Shell mode", 0)];
            let seen = view(&screen(&[&rows[..], &foot[..]].concat()));
            assert_eq!((seen.screen, seen.busy), (ScreenKind::Input, Tri::No));
            (seen.draft.state, seen.draft.text)
        };
        assert_eq!(shell("! ls -a", 0), (DraftState::Text, "!ls -a".into()));
        assert_eq!(shell("!", 0), (DraftState::Text, "!".into()));
        assert_eq!(
            shell("! Ask Codex to do anything", 25),
            (DraftState::Text, "!".into())
        );

        // 折成了摘要的，后面又敲了几个字
        let pasted = |text: &str| folded(text);
        assert_eq!(pasted("[Pasted Content 1045 chars]"), Some(1045));
        assert_eq!(
            pasted("看 [Pasted Content 1200 chars][Pasted Content 20 chars] 好"),
            Some(1224)
        );
        assert_eq!(pasted("一句话"), None);

        // 很长的话占满了框：状态行没了，只看得见末尾
        let mut rows = vec![("• OK", 0), (RULE, 0), ("› 那一截", 0)];
        rows.extend([("  很长的话", 0); 25]);
        rows.push((RULE, 0));
        let long = view(&screen(&rows));
        assert_eq!(long.screen, ScreenKind::Input);
        assert_eq!(long.draft.state, DraftState::Partial);
        assert!(long.draft.text.starts_with("那一截\n很长的话"));
        assert_eq!(long.busy, Tri::Unknown);

        // 正在做的
        let doing = |above: &[&str]| {
            let mut lines: Vec<(&str, usize)> = above.iter().map(|text| (*text, 0)).collect();
            lines.extend([
                ("", 0),
                ("• Working (4s • esc to interrupt)", 0),
                ("", 0),
                (RULE, 0),
                ("› Ask Codex to do anything", 25),
                (RULE, 0),
                ("  ? for shortcuts", 0),
            ]);
            view(&screen(&lines)).progress.unwrap().what
        };
        let run = "• Running npm test";
        assert_eq!(
            doing(&["• Explored", "  └ Read a.txt", "", run]),
            "npm test"
        );
        assert_eq!(
            doing(&["    ▸ Calling fake.delete_rows"]),
            "fake.delete_rows"
        );
        assert_eq!(doing(&["◦ Running git add ."]), "git add .");
        let folded = ["◦ Running for f in *.txt; do", "  │ wc -l $f", "  │ done"];
        assert_eq!(doing(&folded), "for f in *.txt; do …");
        let exploring = ["• Exploring", "  └ Read a.txt", "    Search todo in src"];
        assert_eq!(doing(&exploring), "Search todo in src");
        for done in [
            &["• Ran npm test", "  └ (no output)"][..],
            &["• Explored", "  └ Read a.txt"],
            &["• Running the tests to make sure nothing broke."],
            &[run, "■ Conversation interrupted"],
            &["› Running late"],
        ] {
            assert_eq!(doing(done), "", "{done:?}");
        }

        // 线没画满（抓到画了一半的）：认不出，等下一帧
        let half = view(&screen(&[
            ("────────────────────", 0),
            ("› Ask Codex to do anything", 25),
            ("────────────────────", 0),
            ("  ? for shortcuts", 0),
        ]));
        assert_eq!(half.screen, ScreenKind::Unknown);
    }

    #[test]
    fn 批准命令出成提问_快捷键从括号里读_折行的选项接回去() {
        // 80 列。一行放不下的词写到右边、从中间断开，接回去不加空格，别的加
        let fill = |head: &str| format!("{head}{}", "a".repeat(78 - head.chars().count()));
        let command = fill("  type C:\\work\\");
        let always = fill("  2. Yes, and don't ask again for commands that start with `type ");
        let middle = format!("     {}", "b".repeat(73));
        let mut shown = screen(&[
            ("• Explored", 0),
            ("  └ Read a.txt", 0),
            ("", 0),
            ("", 0),
            ("  Would you like to run the following command?", 0),
            ("", 0),
            ("  Reason: create b.txt", 0),
            ("", 0),
            ("  $ echo hi > b.txt;", 0),
            ("", 0),
            ("    if (1) {", 0),
            (&command, 0),
            ("  bc.txt", 0),
            ("", 0),
            ("", 0),
            ("› 1. Yes, proceed (y)", 0),
            (&always, 0),
            (&middle, 0),
            ("     c.txt`", 0),
            ("     (p)", 0),
            ("  3. No, and tell Codex what to do differently (esc)", 0),
            ("", 0),
            ("  Press enter to confirm or esc to cancel", 0),
        ]);
        shown.cols = 80;
        let found = view(&shown);
        assert_eq!(found.screen, ScreenKind::Ask);
        let ask = found.ask;
        assert_eq!(ask.kind, "approve");
        assert_eq!(ask.title, "Would you like to run the following command?");
        assert_eq!(ask.detail, "create b.txt");
        // 命令照屏幕上的行，不猜哪几行是折下来的
        let path = format!("type C:\\work\\{}", "a".repeat(63));
        let body = vec!["echo hi > b.txt;", "", "  if (1) {", &path, "bc.txt"];
        assert_eq!(ask.body, body);
        let scope = &ask.choices[1].scope;
        assert!(
            scope.starts_with("type aaa") && scope.contains("aabb") && scope.ends_with("bbc.txt *")
        );
        let ids: Vec<(&str, &str)> = (ask.choices.iter())
            .map(|choice| (choice.id.as_str(), choice.key.as_str()))
            .collect();
        assert_eq!(ids, vec![("allow", "y"), ("always", "p"), ("deny", "esc")]);
        assert!(ask.choices[0].selected);
        assert_eq!(found.noise, vec![[0, 3]]);
    }

    #[test]
    fn 在连字符后面折开的接回去不加空格() {
        let join = |text: &str, next: &str| {
            let mut text = text.to_string();
            refold(&mut text, next, false, 40);
            text
        };
        assert_eq!(
            join("git push --force-", "with-lease"),
            "git push --force-with-lease"
        );
        assert_eq!(join("git checkout --", "a.txt"), "git checkout -- a.txt");
        assert_eq!(join("git push", "--force"), "git push --force");
        assert_eq!(join("cat a.txt -", "b.txt"), "cat a.txt - b.txt");
    }

    #[test]
    fn 没见过的第二个_yes_照原话显示() {
        let shown = screen(&[
            ("", 0),
            ("  Would you like to run the following command?", 0),
            ("", 0),
            ("  $ echo hi", 0),
            ("", 0),
            ("› 1. Yes, proceed (y)", 0),
            ("  2. Yes, open the gates (g)", 0),
            ("  3. No, and tell Codex what to do differently (esc)", 0),
            ("", 0),
            ("  Press enter to confirm or esc to cancel", 0),
        ]);
        let ask = view(&shown).ask;
        let read: Vec<(&str, &str)> = (ask.choices.iter())
            .map(|choice| (choice.kind.as_str(), choice.label.as_str()))
            .collect();
        assert_eq!(read[0].0, "allow");
        assert_eq!(read[1], ("other", "Yes, open the gates"));
        assert_eq!(read[2].0, "deny");
    }

    #[test]
    fn 选思考深度_确认键照提示行读_回车是存成默认时用只管这个会话的键() {
        let menu = |hint: &str| {
            view(&screen(&[
                ("", 0),
                ("  Select Reasoning Level for GPT-6.2-Sol", 0),
                ("", 0),
                ("  1. Low (default)     Fast responses", 0),
                ("› 2. Extra high (current)  Deep", 0),
                ("", 0),
                (hint, 0),
            ]))
        };
        let found = menu("  enter default · s session · esc back");
        let panel = found.panel.unwrap();
        assert_eq!((panel.id.as_str(), panel.apply.as_str()), ("effort", "s"));
        let ids: Vec<(&str, bool)> = (panel.options.iter())
            .map(|one| (one.id.as_str(), one.pointed))
            .collect();
        assert_eq!(ids, vec![("low", false), ("xhigh", true)]);
        assert_eq!(found.ask.nav.unwrap().confirm, "s");
        // 说过话以后回车就是只管这一个会话
        let found = menu("  enter session · esc back");
        assert_eq!(found.panel.unwrap().apply, "enter");
        assert_eq!(found.ask.nav.unwrap().confirm, "enter");
        // 没有只管这个会话的键：不替人按，只出成菜单
        let found = menu("  enter default · esc back");
        assert!(found.panel.is_none());
        assert_eq!(found.ask.kind, "menu");
    }

    #[test]
    fn 别的一列选项出成菜单_能按_esc_退的多一个取消() {
        let found = view(&screen(&[
            ("", 0),
            ("  Folder access", 0),
            ("  /repo", 5),
            ("", 0),
            ("  Trust this folder? Codex can read files here.", 0),
            ("", 0),
            ("› 1. Trust and continue", 0),
            ("  2. Back to Agent Command Center", 0),
            ("", 0),
            ("  enter continue · esc back · ctrl+c quit", 0),
        ]));
        let ask = found.ask;
        assert_eq!(ask.kind, "menu");
        assert_eq!(ask.title, "Folder access");
        let ids: Vec<&str> = ask
            .choices
            .iter()
            .map(|choice| choice.id.as_str())
            .collect();
        assert_eq!(ids, vec!["o1", "o2", "cancel"]);
        assert_eq!(ask.nav.unwrap().confirm, "enter");
        // 没有恰好指着一个的不认
        let none = view(&screen(&[
            ("  Title", 0),
            ("", 0),
            ("  1. One", 0),
            ("  2. Two", 0),
            ("", 0),
            ("  enter select · esc back", 0),
        ]));
        assert_eq!(none.screen, ScreenKind::Unknown);
    }
}
