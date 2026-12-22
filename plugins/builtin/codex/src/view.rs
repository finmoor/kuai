//! 认画面：一屏字 → 是哪种界面、在不在干活、输入框里的字、提问、状态行。纯函数；认不出就说认不出。
//!
//! Codex 的界面（0.179 上核对过，`--no-alt-screen` 和备用屏里一个样）：
//!
//! - **输入框**：上下两条满宽的线夹着，第一行以 `› ` 开头，续行缩进两格。空着时是淡色的占位字。线
//!   下面一行是 `  <模型> <思考深度> · <目录>`（刚起来的头几秒没有），再一行是快捷键提示。
//! - **在干活**：输入框顶上的线上面有一行 `• Working (12s • esc to interrupt)`；正往外写回答时没有
//!   这一行，最底下的提示行写着 `esc to interrupt`。
//! - **要人选的**（批准命令、信任目录、选模型、选权限）：输入框整个换成一块：标题、说明，一列编号的
//!   选项（`›` 指着一个，有的后面括号里写着快捷键，长的会折到下一行），最后一行是按键的提示。
//! - **盖在中间的一块**（开完全访问前的确认）：样子同上，但画在屏幕中间，左右两边露着底下的输入框。
//!
//! 屏幕会被抓到画了一半的样子（线没画满）：线不满宽就当没有，等下一帧。

use fr_plugin::proto::{
    AskChoice, AskView, Draft, DraftState, Line, Nav, Panel, PanelOption, Presence, Progress,
    Screen, ScreenKind, Status, Tri, View,
};
use sha2::{Digest, Sha256};

/// 干活时那一行写的（能打断）
const INTERRUPT: &str = "esc to interrupt";
/// 刚起来、还没准备好时最底下写的
const STARTING: &str = "Waiting for startup";
const FRESH: &str = "? for shortcuts";
/// 输入框最多这么多行（再多它自己滚）
const BOX_ROWS: usize = 16;
/// 输入框底下最多几行（状态、快捷键提示）
const FOOT_ROWS: usize = 3;
/// 要人选的那一块最多往上找这么多行
const BLOCK_ROWS: usize = 40;
/// 状态行上思考深度的写法
const EFFORTS: [&str; 8] = [
    "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];

pub fn view(screen: &Screen) -> View {
    let rows = &screen.lines;
    let mut view = View::default();
    let end = (rows.iter().rposition(|row| !row.text.trim().is_empty())).map_or(0, |last| last + 1);
    if end == 0 {
        return view;
    }
    // 盖在中间、输入框还露在底下的询问：先答它，这时打的字进不了输入框
    if let Some(found) = middle(rows, end, screen.cols) {
        view.screen = ScreenKind::Ask;
        view.busy = Tri::No;
        above(&mut view, found.top);
        view.ask = ask(&found);
        return view;
    }
    if let Some((top, bottom)) = input_box(rows, end, screen.cols) {
        view.screen = ScreenKind::Input;
        view.can_send = true;
        view.ask.state = Presence::None;
        view.draft = draft(&rows[top + 1..bottom]);
        // 线以上：对话、干活的那一行（计时一直在变）、斜杠命令的提示。判断只依据输入框和它底下的
        above(&mut view, top);
        // 在干活：线上面有计时的那一行；正往外写回答时那一行没了，提示行上写着能打断
        let working = (rows[top.saturating_sub(6)..top].iter())
            .rev()
            .find(|row| row.text.contains(INTERRUPT));
        let foot = &rows[bottom + 1..end];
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
                secs: working.and_then(|row| elapsed(&row.text)),
                tokens: None,
                why: "work".into(),
                retry: serde_json::Value::Null,
            });
        } else {
            view.busy = Tri::No;
        }
        view.status = status(foot);
        return view;
    }
    let found = choice_block(rows, end, screen.cols).or_else(|| overlay(rows, end, screen.cols));
    if let Some(found) = found {
        view.screen = ScreenKind::Ask;
        view.busy = Tri::No;
        above(&mut view, found.top);
        view.ask = ask(&found);
        view.panel = panel(&found);
        return view;
    }
    if let Some((top, title)) = page(rows, end) {
        view.screen = ScreenKind::Terminal;
        above(&mut view, top);
        view.hint = "终端里开着菜单或对话框".into();
        view.ask = AskView {
            state: Presence::Present,
            mark: digest(["dialog", title.as_str()].into_iter()),
            kind: "dialog".into(),
            title,
            complete: true,
            choices: vec![AskChoice {
                id: "cancel".into(),
                kind: "cancel".into(),
                key: "esc".into(),
                ..AskChoice::default()
            }],
            note: "no".into(),
            ..AskView::default()
        };
    }
    view
}

/// 盖在中间的一块，底下还看得见输入框：提示行（`enter select · esc back`）缩进得很深。输入框上方的横幅
/// 提示行只缩进两格，不算。
fn middle(rows: &[Line], end: usize, cols: u16) -> Option<Block> {
    let hint = (end.saturating_sub(BLOCK_ROWS)..end).rev().find(|&at| {
        let text = rows[at].text.as_str();
        let indent = text.len() - text.trim_start().len();
        indent >= 8 && text.contains("enter ") && text.trim_end().ends_with("esc back")
    })?;
    overlay(rows, hint + 1, cols)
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
    if (rows[top..end].iter()).any(|row| option_row(&row.text).is_some()) {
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

/// 满宽的一条线。
fn rule(line: &Line, cols: u16) -> bool {
    let text = line.text.trim_end();
    let count = text.chars().count();
    count >= 20 && (cols == 0 || count == cols as usize) && text.chars().all(|c| c == '─')
}

/// 输入框上下两条线各在第几行。
fn input_box(rows: &[Line], end: usize, cols: u16) -> Option<(usize, usize)> {
    let bottom = (end.saturating_sub(FOOT_ROWS + 1)..end)
        .rev()
        .find(|&at| rule(&rows[at], cols))?;
    let top = (bottom.saturating_sub(BOX_ROWS + 1)..bottom)
        .rev()
        .find(|&at| rule(&rows[at], cols))?;
    let inside = &rows[top + 1..bottom];
    let shaped = inside.first().is_some_and(|row| row.text.starts_with('›'))
        && (inside[1..].iter()).all(|row| row.text.is_empty() || row.text.starts_with("  "));
    shaped.then_some((top, bottom))
}

/// 输入框里的字。
fn draft(inside: &[Line]) -> Draft {
    let Some(first) = inside.first() else {
        return Draft::default();
    };
    let head = first.text.strip_prefix('›').unwrap_or(&first.text);
    // 占位字：`›` 后面全是淡色的
    let placeholder = first.faint > 0 && first.faint >= head.chars().count();
    if inside.len() == 1 && (placeholder || head.trim().is_empty()) {
        return Draft {
            state: DraftState::Empty,
            ..Draft::default()
        };
    }
    let mut text = head
        .strip_prefix(' ')
        .unwrap_or(head)
        .trim_end()
        .to_string();
    for (before, row) in inside.iter().zip(&inside[1..]) {
        // 写满了折下来的接着写，自己换的行另起
        if !before.wraps {
            text.push('\n');
        }
        text.push_str(row.text.strip_prefix("  ").unwrap_or(&row.text).trim_end());
    }
    let state = match text.contains("[Pasted Content") {
        true => DraftState::Folded,
        false => DraftState::Text,
    };
    Draft {
        state,
        text,
        chars: None,
        lines: None,
        images: 0,
    }
}

/// 干活那一行括号里写的用时：`(12s •`、`(1m 05s •`。
fn elapsed(text: &str) -> Option<u64> {
    let inner = text.split_once('(')?.1.split('•').next()?.trim();
    let mut secs = 0u64;
    for part in inner.split_whitespace() {
        let (number, unit) = part.split_at(part.len().checked_sub(1)?);
        let number: u64 = number.parse().ok()?;
        secs += match unit {
            "s" => number,
            "m" => number * 60,
            "h" => number * 3600,
            _ => return None,
        };
    }
    Some(secs)
}

/// 输入框底下的状态行：`  GPT-6.2-Sol low · ~/repo`。
fn status(foot: &[Line]) -> Status {
    // 模型的名字（可能带空格）、思考深度，后面可能还有速度档（`fast`）
    let found = foot.iter().find_map(|row| {
        let (head, _) = row.text.trim().split_once(" · ")?;
        let words: Vec<&str> = head.split_whitespace().collect();
        let at = (words.iter().rposition(|word| EFFORTS.contains(word))).filter(|at| *at > 0)?;
        Some((words[..at].join("-"), words[at]))
    });
    match found {
        Some((model, effort)) => Status {
            state: Presence::Present,
            // 写的是名字（`GPT-6.2-Sol`、`GPT-6.1 Terra`），编号是它的小写、空格换成连字符
            model: Some(model.to_lowercase()),
            effort: Some(effort.to_string()),
            mode: None,
        },
        None => Status {
            state: Presence::None,
            ..Status::default()
        },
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

/// 要人选的一块。
struct Block {
    /// 这一块从第几行起
    top: usize,
    title: String,
    /// 标题下面的说明
    detail: Vec<String>,
    /// 要运行的命令（`$ ` 起的那几行）
    body: Vec<String>,
    choices: Vec<Choice>,
    /// 提示行
    hint: String,
}

/// 一行编号的选项：`› 1. Yes, proceed (y)`、`  2. No`。返回指着没有、后面的字。
fn option_row(text: &str) -> Option<(bool, &str)> {
    let (pointed, rest) = match text.strip_prefix("› ") {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix("  ")?),
    };
    let (number, label) = rest.split_once(". ")?;
    let numbered =
        !number.is_empty() && number.len() <= 2 && number.bytes().all(|b| b.is_ascii_digit());
    numbered.then_some((pointed, label.trim()))
}

/// 屏幕末尾是不是一块要人选的：一列编号的选项（恰好指着一个），空一行，一行按键的提示。
fn choice_block(rows: &[Line], end: usize, cols: u16) -> Option<Block> {
    let hint = rows[end - 1].text.trim().to_string();
    let lower = hint.to_lowercase();
    let arrow = |text: &str| matches!(text.trim(), "↓" | "↑");
    if !lower.contains("enter") || end < 3 {
        return None;
    }
    // 提示行上面隔一个空行是选项；选项多得要翻的，末尾是一行箭头，紧挨着提示行
    let mut tail = end - 1;
    // 选项和提示行之间可以有一两行补充（`Learn more: …`），和选项隔着空行
    while tail >= 2 && end - 1 - tail < 2 {
        let text = &rows[tail - 1].text;
        if text.trim().is_empty() || arrow(text) || option_row(text).is_some() {
            break;
        }
        tail -= 1;
    }
    let above = &rows[tail - 1].text;
    if !above.trim().is_empty() && !arrow(above) {
        return None;
    }
    let note: Vec<String> = (rows[tail..end - 1].iter())
        .map(|row| row.text.trim().to_string())
        .collect();
    let mut last = tail - 1;
    while last > 0 && rows[last].text.trim().is_empty() {
        last -= 1;
    }
    if arrow(&rows[last].text) {
        last = last.checked_sub(1)?;
    }
    let mut first = last;
    while first > 0 {
        let text = &rows[first - 1].text;
        let part = option_row(text).is_some() || text.starts_with("     ") || arrow(text);
        if !part {
            break;
        }
        first -= 1;
    }
    // 正好写到右边（留两格）才折下来的一行：是从字中间断开的，接回去时不加空格。照词折的短一些
    let full = |row: &Line| cols > 2 && row.text.trim_end().chars().count() + 2 == cols as usize;
    let mut choices: Vec<Choice> = Vec::new();
    let mut broken = false;
    for row in &rows[first..=last] {
        let was_broken = std::mem::replace(&mut broken, full(row));
        match option_row(&row.text) {
            Some((pointed, label)) => choices.push(Choice {
                label: label.to_string(),
                hint: String::new(),
                key: String::new(),
                pointed,
            }),
            // 折下来的半行接在上一项后面
            None if row.text.starts_with("     ") => {
                let choice = choices.last_mut()?;
                if !was_broken {
                    choice.label.push(' ');
                }
                choice.label.push_str(row.text.trim());
            }
            None => {}
        }
    }
    if choices.len() < 2 || choices.iter().filter(|choice| choice.pointed).count() != 1 {
        return None;
    }
    for choice in &mut choices {
        // 名字后面隔着两格以上是说明
        if let Some((label, hint)) = choice.label.split_once("  ") {
            (choice.hint, choice.label) = (hint.trim().to_string(), label.trim().to_string());
        }
        if let Some((label, key)) = hotkey(&choice.label) {
            (choice.key, choice.label) = (key, label);
        }
    }
    // 这一块从哪起：选项上面的空行再往上，到连着两个空行、对话里的一条（顶格的 `• `、`› `）为止
    let blank = |at: usize| rows[at].text.trim().is_empty();
    let mut bottom = first;
    while bottom > 0 && blank(bottom - 1) {
        bottom -= 1;
    }
    let mut top = bottom;
    while top > 0 && bottom - top < BLOCK_ROWS {
        let text = &rows[top - 1].text;
        let ends = text.starts_with('•')
            || text.starts_with('›')
            || (blank(top - 1) && (top < 2 || blank(top - 2)));
        if ends {
            break;
        }
        top -= 1;
    }
    let mut lines = (rows[top..first].iter()).filter(|row| !row.text.trim().is_empty());
    let title = lines.next()?.text.trim().to_string();
    let (mut detail, mut body): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    let mut broken = false;
    for row in lines {
        let line = row.text.trim();
        let was_broken = std::mem::replace(&mut broken, full(row));
        match (line.strip_prefix("$ "), body.last_mut()) {
            (Some(command), _) => body.push(command.to_string()),
            (None, Some(last)) if was_broken => last.push_str(line),
            (None, Some(_)) => body.push(line.to_string()),
            (None, None) => detail.push(line.to_string()),
        }
    }
    detail.extend(note);
    Some(Block {
        top,
        title,
        detail,
        body,
        choices,
        hint: lower,
    })
}

/// 盖在屏幕中间的一块：提示行缩进着，左右两边是底下露出来的字。照它的左边（提示行往左两格）和对称
/// 的右边切出来，再当平常的一块认。
fn overlay(rows: &[Line], end: usize, cols: u16) -> Option<Block> {
    let hint = &rows[end - 1].text;
    let indent = hint.chars().take_while(|c| *c == ' ').count();
    let left = indent.checked_sub(2).filter(|left| *left >= 2)?;
    let width = (cols as usize)
        .checked_sub(left * 2)
        .filter(|width| *width >= 20)?;
    let from = end.saturating_sub(BLOCK_ROWS);
    let cut: Vec<Line> = (rows[from..end].iter())
        .map(|row| {
            let text: String = row.text.chars().skip(left).take(width).collect();
            let text = text.trim_end();
            // 这一块里的字都缩进两格（选项的 `›` 顶着左边）；顶着左边写别的是底下露出来的，到此为止
            let inside = text.is_empty() || text.starts_with("  ") || text.starts_with("› ");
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

fn ask(block: &Block) -> AskView {
    let approve = block.title.starts_with("Would you like to");
    let mut choices: Vec<AskChoice> = Vec::new();
    for (at, choice) in block.choices.iter().enumerate() {
        let lower = choice.label.to_lowercase();
        let kind = match approve {
            true if lower.starts_with("yes") && lower.contains("don't ask again") => "always",
            true if lower.starts_with("yes") => "allow",
            true if lower.starts_with("no") => "deny",
            false if lower == "cancel" => "cancel",
            _ => "other",
        };
        let same = choices.iter().filter(|one| one.kind == kind).count();
        choices.push(AskChoice {
            id: match (approve, same) {
                (false, _) if kind == "cancel" => "cancel".to_string(),
                (false, _) => format!("o{}", at + 1),
                (true, 0) => kind.to_string(),
                (true, more) => format!("{kind}{}", more + 1),
            },
            kind: kind.to_string(),
            label: current(&choice.label).0,
            key: choice.key.clone(),
            selected: choice.pointed,
            hint: choice.hint.clone(),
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
        .chain(block.body.iter().map(String::as_str))
        .chain(["\u{1}"])
        .chain(block.choices.iter().map(|choice| choice.label.as_str()));
    AskView {
        state: Presence::Present,
        mark: digest(parts),
        kind: match approve {
            true => "approve".into(),
            false => "menu".into(),
        },
        title: block.title.clone(),
        detail: block.detail.join("\n"),
        body: block.body.clone(),
        complete: true,
        choices,
        note: "no".into(),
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

/// 按内容算的记号：同一个提问每次看到都一样，换了一个就不一样。
fn digest<'a>(parts: impl Iterator<Item = &'a str>) -> String {
    let mut hash = Sha256::new();
    for part in parts {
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

    const RULE: &str = "────────────────────────────────────────";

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
        let line = |text: &str| Line {
            text: text.to_string(),
            ..Line::default()
        };
        let fast = status(&[line("  GPT-6.1 Terra xhigh fast · ~/repo")]);
        assert_eq!(fast.model.as_deref(), Some("gpt-6.1-terra"));
        assert_eq!(fast.effort.as_deref(), Some("xhigh"));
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
        assert_eq!(typed.status.state, Presence::None);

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
        // 80 列。写到右边才折下来的（从字中间断开）接回去不加空格，别的加
        let fill = |head: &str| format!("{head}{}", "a".repeat(78 - head.chars().count()));
        let command = fill("  $ type C:\\work\\");
        let always = fill("  2. Yes, and don't ask again for commands that start with `type ");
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
            (&command, 0),
            ("  bc.txt", 0),
            ("", 0),
            ("", 0),
            ("› 1. Yes, proceed (y)", 0),
            (&always, 0),
            ("     bc.txt`", 0),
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
        assert_eq!(ask.detail, "Reason: create b.txt");
        let path = format!("type C:\\work\\{}bc.txt", "a".repeat(61));
        assert_eq!(ask.body, vec!["echo hi > b.txt;".to_string(), path]);
        assert!(ask.choices[1].label.ends_with("aabc.txt`"));
        let ids: Vec<(&str, &str)> = (ask.choices.iter())
            .map(|choice| (choice.id.as_str(), choice.key.as_str()))
            .collect();
        assert_eq!(ids, vec![("allow", "y"), ("always", "p"), ("deny", "esc")]);
        assert!(ask.choices[0].selected);
        assert_eq!(found.noise, vec![[0, 3]]);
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
