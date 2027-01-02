//! 认画面：一屏字 → 是哪种界面、在不在干活、输入框里的字、提问、状态行。纯函数；认不出就说认不出。
//!
//! Antigravity CLI 的界面（1.6.4、1.6.7）从下往上：状态行（左边 `? for shortcuts`、`esc to cancel`，右边
//! `auto · Gemini Neon · low`，「每次询问」时没有前面的模式）、横线、输入框（`> ` 开头，续行缩进两格）、横线。
//! 横线和窗口一样宽；对话里分隔用的短一截。干活时输入框上面有转圈的一行（`⣾ Generating...`）。
//!
//! 补全菜单、`/model` 这些面板画在输入框和状态行中间；要人批准、问人时整个输入框换成 `Command`、`Question`
//! 这样的标题、横线、内容、按键提示。按键提示里的词，1.6.4 首字母大写，1.6.7 全是小写：都不分大小写地认。

use fr_core::agent::{Body, FileEdit, Item};
use fr_core::term_text::{cells, width};
use fr_plugin::proto::{
    AsideView, AskChoice, AskView, Draft, DraftState, Line, Nav, Panel, PanelOption, Presence,
    Progress, Screen, ScreenKind, Status, Tri, View,
};
use sha2::{Digest, Sha256};

use crate::models::{EFFORTS, Names};
use crate::re;

/// 看不到标题下面那条横线时，窗口至少这么高才照「Requesting permission for:」认：矮的窗口里，这一行可能是选项里
/// 照抄的命令
const COPIED: usize = 20;
/// 选项一项折开以后最多几行
const FOLDS: usize = 6;
/// 按键提示最多折成几行
const WRAPPED: usize = 5;
/// 转圈那行离输入框最多隔几行；下面列着步骤的最多隔几行（七步、头尾各省略一行，窄了会折）
const NEAR: usize = 6;
const LISTED: usize = 16;
/// 「哪个子代理要批准什么」折开以后最多几行，连同下面那条横线
const TITLE: usize = 5;

/// 状态行上写的模式 → 统一的权限模式。没写的是「每次询问」。
fn mode_of(written: &str) -> Option<&'static str> {
    Some(match written {
        "auto" => "auto",
        "plan" => "plan",
        "accept-edits" => "edits",
        _ => return None,
    })
}

/// 输入框上面打断的那一行
fn interrupted(row: &str) -> bool {
    re!(r"^\s*⎿\s+Interrupted · ").is_match(row)
}

/// 问人的那些框最底下的按键提示，补全菜单的不是
fn asking(row: &str) -> bool {
    match re!(r"(?i)^\s*↑/↓ Navigate\b").is_match(row) {
        // 子代理的一页另外认，见 [`managed`]
        true => !completing(row) && !choosing(row),
        false => re!(r"(?i)^\s*enter Submit\b.* · esc Back\b").is_match(row),
    }
}

/// 打开了要批准的那个子代理的一页，最底下的按键提示：1.6.4 写 `/ select`，1.6.7 写 `1/2 select`
fn choosing(row: &str) -> bool {
    re!(r"(?i)^\s*↑/↓ Navigate · [\d/]+ select · enter confirm\b").is_match(row)
}

/// 补全菜单最底下的按键提示
fn completing(row: &str) -> bool {
    re!(r"(?i)\btab Complete$").is_match(row)
}

/// 只有几个选项的一屏（信任目录、选登录方式）最底下的按键提示
fn picks(row: &str) -> bool {
    re!(r"(?i)^\s*↑/↓ Navigate · enter (Confirm|Select|Continue)$").is_match(row)
}

/// 最底下的按键提示（`last`：它的最后一行）从第几行起、写着什么。窄了 1.6.4 截掉后面的，1.6.7 折成几行：接成一行。
/// 认不出开头的就是 `last` 那一行。
fn hinted(rows: &[&str], last: usize) -> (usize, String) {
    let start = re!(r"(?i)^\s*(↑/↓ Navigate|enter Submit)\b");
    let from = (rows[..=last].iter().enumerate().rev())
        .take(WRAPPED)
        .take_while(|(_, row)| !row.is_empty())
        .find(|(_, row)| start.is_match(row))
        .map_or(last, |(at, _)| at);
    (from, joined(&rows[from..=last]))
}

/// 折成几行的按键提示接成一行。
fn joined(rows: &[&str]) -> String {
    let parts: Vec<&str> = (rows.iter())
        .map(|row| row.trim().trim_end_matches('·').trim_end())
        .collect();
    parts.join(" · ")
}

/// 面板最底下的按键提示（窄了会折行）
fn keys(row: &str) -> bool {
    re!(r"(?i)^\s*Keyboard: |^\s*↑/↓ Scroll\b|\besc (close|cancel|exit|go back|back|clear)\b")
        .is_match(row)
}

/// 整行是横线
fn dashes(row: &str) -> bool {
    !row.is_empty() && row.chars().all(|one| one == '─')
}

/// 和窗口一样宽的横线
fn rule(row: &str, cols: usize) -> bool {
    dashes(row) && row.chars().count() >= cols
}

fn mark<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    let parts: Vec<&str> = parts.into_iter().collect();
    let hash = Sha256::digest(parts.join("\0"));
    hash[..8].iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 第 `top` 行以上都不依据（对话在往上滚）。
fn above(top: usize) -> Vec<[u16; 2]> {
    match top {
        0 => Vec::new(),
        top => vec![[0, top as u16 - 1]],
    }
}

/// 从第几个字起。
fn from_char(text: &str, count: usize) -> &str {
    let at = text.char_indices().nth(count).map(|(at, _)| at);
    at.map_or("", |at| &text[at..])
}

/// 转圈那行括号里的一段时长（`39s`、`1h 2m 3s`、`1d 4h 2m`）是多少秒，没写是 None。
fn seconds(text: &str) -> Option<u64> {
    let span =
        (text.split('·').map(str::trim)).find(|part| re!(r"^(?:\d+[dhms] ?)+$").is_match(part))?;
    let unit = |name: &str| match name {
        "d" => 86400,
        "h" => 3600,
        "m" => 60,
        _ => 1,
    };
    let parts = re!(r"(\d+)([dhms])").captures_iter(span);
    parts
        .map(|part| Some(u64::from(part[1].parse::<u32>().ok()?) * unit(&part[2])))
        .sum()
}

/// 状态行。
struct Foot {
    /// 左边写着什么（`? for shortcuts`）
    left: String,
    status: Status,
}

/// 状态行：左边写着什么，右边的模型、思考深度、权限模式。不是状态行是 None。窄了先省掉右边，有提问时右边再多几段
/// （`⚑ 1 needs you`），再窄只剩这几段。
fn footer(text: &str, names: &Names) -> Option<Foot> {
    let mut chunks: Vec<&str> = re!(r"\s{2,}").split(text.trim()).collect();
    let known =
        re!(r"^(\? for shortcuts|esc to cancel|activated bash mode|press ↑ to edit queued)")
            .is_match(chunks[0]);
    let left = match known || chunks.len() > 1 {
        true => chunks.remove(0),
        false => "",
    };
    let right = chunks.last().copied().unwrap_or_default();
    let mut parts = right.split(" · ").map(str::trim).peekable();
    let mode = parts
        .next_if(|part| mode_of(part).is_some())
        .and_then(mode_of);
    let plans = parts.next_if_eq(&"Orchestrator").is_some();
    let name = parts.next().unwrap_or_default();
    let effort = parts.next().filter(|effort| EFFORTS.contains(effort));
    let crowd = re!(r"^(?:(?:⚑ \d+ needs? you|\d+ subagents?|/agents|alt\+\[ agents)(?: · |$))+$");
    if !known && effort.is_none() && !crowd.is_match(right) {
        return None;
    }
    let status = match name.starts_with(|one: char| one.is_ascii_uppercase()) {
        false => Status::default(),
        true => Status {
            model: Some(match plans {
                true => names.orchestrator(name),
                false => names.id(name),
            }),
            effort: effort.filter(|_| !plans).map(str::to_string),
            mode: Some(mode.unwrap_or("supervised").into()),
            tier: None,
        },
    };
    Some(Foot {
        left: left.into(),
        status,
    })
}

fn status_of(foot: &Option<Foot>) -> Status {
    (foot.as_ref()).map_or_else(Status::default, |foot| foot.status.clone())
}

/// 折成了摘要的：一共几行、几个字，框里另外的字也算上。贴进去的长文字折成的记号：`[Pasted text #1 +40 lines]`、
/// `[Pasted text #3 1098 chars]`。没有折的是 None。
fn folded(text: &str) -> Option<Draft> {
    let (mut lines, mut chars) = (0, 0);
    let folds = re!(r"\[Pasted text #\d+ (?:\+(\d+) lines|(\d+) chars)\]");
    if !folds.is_match(text) {
        return None;
    }
    let open = folds.replace_all(text, |found: &regex_lite::Captures| {
        let number = |nth: usize| found.get(nth).and_then(|n| n.as_str().parse::<u32>().ok());
        chars += u64::from(number(2).unwrap_or(0));
        lines += u64::from(number(1).unwrap_or(0).saturating_sub(1));
        ""
    });
    let (lines, chars) = match chars {
        0 => (Some(lines + open.split('\n').count() as u64), None),
        chars => (None, Some(chars + lines + open.chars().count() as u64)),
    };
    Some(Draft {
        state: DraftState::Folded,
        lines,
        chars,
        ..Draft::default()
    })
}

/// 输入框里的字。`top`、`bottom` 是上下两条横线。
fn draft_of(lines: &[Line], rows: &[&str], top: usize, bottom: usize) -> Draft {
    let first = rows[top + 1];
    let mut typed: Vec<String> = (rows[top + 1..bottom].iter())
        .map(|row| from_char(row, 2).to_string())
        .collect();
    // 占位的提示、补在后面的参数提示都是淡色的
    let faint = lines[top + 1].faint;
    if faint > 0 {
        let kept = first.chars().count().saturating_sub(faint);
        let shown: String = first.chars().take(kept).skip(2).collect();
        typed[0] = shown.trim_end().into();
    }
    // 直接运行命令的那种：`!` 在输入框外面，也算没清空
    if first.starts_with('!') {
        typed[0].insert(0, '!');
    }
    let over = top.checked_sub(1).map_or("", |at| rows[at]);
    let images = (re!(r"^\s*▸ 📎 (\d+) media attached\s+\(").captures(over))
        .and_then(|found| found[1].parse().ok())
        .unwrap_or(0);
    let text = typed.join("\n").trim().to_string();
    if text.is_empty() {
        let state = match images {
            0 => DraftState::Empty,
            _ => DraftState::Text,
        };
        return Draft {
            state,
            images,
            ..Draft::default()
        };
    }
    let hidden = |row: &String| re!(r"^[↑↓] \d+ more lines?$").is_match(row.trim());
    let count = typed.len() as u64;
    if typed.iter().any(hidden) {
        typed.retain(|row| !hidden(row));
        return Draft {
            state: DraftState::Partial,
            text: typed.join("\n").trim().into(),
            images,
            ..Draft::default()
        };
    }
    if let Some(folded) = folded(&text) {
        return Draft { images, ..folded };
    }
    Draft {
        state: DraftState::Text,
        text,
        lines: Some(count),
        images,
        ..Draft::default()
    }
}

/// 输入框上下两条横线：最底下的那一对，中间头一行以 `>` 开头（打了 `!` 的是 `!`）、后面的都缩进。
fn input_box(rows: &[&str], cols: usize) -> Option<(usize, usize)> {
    for bottom in (2..rows.len()).rev().filter(|at| rule(rows[*at], cols)) {
        // 从下往上头一行不是续行的
        let head = (0..bottom)
            .rev()
            .find(|at| !(rows[*at].is_empty() || rows[*at].starts_with("  ")));
        let Some(head) = head.filter(|at| *at > 0) else {
            continue;
        };
        let first = rows[head];
        let opens = ["> ", "! "].iter().any(|open| first.starts_with(open));
        if (opens || first == ">" || first == "!") && rule(rows[head - 1], cols) {
            return Some((head - 1, bottom));
        }
    }
    None
}

/// 现在指着的这一行：`> Gemini Neon       (current)`。
fn model_row(text: &str, names: &Names) -> Option<PanelOption> {
    let found = re!(r"^([> ]) (\S.*?)(\s+\(current\))?$").captures(text)?;
    Some(PanelOption {
        id: names.id(&found[2]),
        label: found[2].into(),
        pointed: &found[1] == ">",
        current: found.get(3).is_some(),
        ..PanelOption::default()
    })
}

/// 一排档位：滑块那一行（`●━━◉──○`）下面写着各档的名字，滑块在哪个名字上面就是哪一档。
fn slider(rows: &[&str]) -> Option<Panel> {
    let at = (rows.iter()).position(|row| re!("[◂●○◉].*◉|◉.*[●○▸]").is_match(row))?;
    let column = rows[at].chars().position(|one| one == '◉')?;
    let under = rows.get(at + 1).copied().unwrap_or_default();
    let names: Vec<(usize, &str)> = (re!("[a-z]+").find_iter(under))
        .filter(|name| EFFORTS.contains(&name.as_str()))
        .map(|name| (under[..name.start()].chars().count(), name.as_str()))
        .collect();
    if names.len() < 2 {
        return None;
    }
    let away = |(from, name): &(usize, &str)| {
        from.saturating_sub(column)
            .max(column.saturating_sub(from + name.len() - 1))
    };
    let near = names.iter().min_by_key(|one| away(one))?.0;
    let options = names.iter().map(|(from, name)| PanelOption {
        id: name.to_string(),
        label: name.to_string(),
        pointed: *from == near,
        ..PanelOption::default()
    });
    Some(Panel {
        id: "effort".into(),
        options: options.collect(),
        prev: "left".into(),
        next: "right".into(),
        apply: "enter".into(),
    })
}

/// 换模型、思考深度的面板。`rows` 是面板的那几行。
fn panels(title: &str, rows: &[&str], names: &Names) -> Vec<Panel> {
    let effort = slider(rows);
    if title == "Set Effort" {
        return effort.into_iter().collect();
    }
    // 窗口矮了看不到标题
    let tuned = |row: &&str| re!(r"^\W*(Effort|Planner|Executor)\b.*◉").is_match(row);
    if title != "Switch Model" && !rows.iter().any(tuned) {
        return Vec::new();
    }
    // 模型的列表：搜索框下面一段连着的行
    let line = |row: &&str| row.starts_with(char::is_whitespace) && dashes(row.trim_start());
    let Some(from) = rows.iter().position(line) else {
        return Vec::new();
    };
    let options: Vec<PanelOption> = (rows[from + 1..].iter())
        .skip_while(|row| row.is_empty())
        .take_while(|row| !row.is_empty())
        .filter_map(|row| model_row(row, names))
        .collect();
    if options.iter().filter(|option| option.pointed).count() != 1 {
        return Vec::new();
    }
    let model = Panel {
        id: "model".into(),
        options,
        prev: "up".into(),
        next: "down".into(),
        apply: "enter".into(),
    };
    std::iter::once(model).chain(effort).collect()
}

fn choice(id: &str, kind: &str, label: &str, key: &str) -> AskChoice {
    AskChoice {
        id: id.into(),
        kind: kind.into(),
        label: label.into(),
        key: key.into(),
        ..AskChoice::default()
    }
}

/// 按 Esc 关掉
fn cancel() -> AskChoice {
    choice("cancel", "cancel", "", "esc")
}

/// 一项项挪
fn nav(toggle: &str) -> Option<Nav> {
    Some(Nav {
        prev: "up".into(),
        next: "down".into(),
        confirm: "enter".into(),
        toggle: toggle.into(),
    })
}

/// 一个面板：能换模型、思考深度的带上它的选项，别的只能到终端操作、在这里只能关掉。`rows` 是面板的那几行，`top` 是它上面
/// 输入框的横线，没有输入框是 None。
fn dialog(top: Option<usize>, rows: &[&str], foot: &Option<Foot>, names: &Names) -> View {
    let heading = (rows.iter()).find(|row| !row.is_empty() && !row.ends_with("(tab to cycle)"));
    let heading = heading.map_or("", |row| row.trim());
    let below = heading.starts_with("└ ");
    let heading = heading.strip_prefix("└ ").unwrap_or(heading);
    let shown = re!(r"\s{2,}").split(heading).next().unwrap_or_default();
    let shown: String = shown.chars().take(80).collect();
    let mut panels = panels(&shown, rows, names).into_iter();
    let panel = panels.next();
    // 人用命令、按键打开的：`/usage`（挂在输入框下面）、`/model`、`/effort`、`/config`、`/resume`、`/rewind`
    let opened = below
        || panel.is_some()
        || re!(r"^(Settings|Conversations|Set Effort|Rewind Conversation\b.*)$").is_match(&shown);
    // 窗口矮了，看得见的头一行不是标题
    let title = match &panel {
        Some(panel) if panel.id == "model" => "Switch Model".to_string(),
        _ if top.is_none() && !shown.starts_with("main › ") => "Antigravity CLI".to_string(),
        _ => shown,
    };
    View {
        noise: above(top.unwrap_or(0)),
        screen: ScreenKind::Terminal,
        ask: AskView {
            state: Presence::Present,
            mark: mark(["dialog", &title]),
            kind: "dialog".into(),
            title,
            opened,
            complete: true,
            choices: vec![cancel()],
            ..AskView::default()
        },
        panel,
        panels: panels.collect(),
        status: status_of(foot),
        hint: rows.last().map_or("", |row| row.trim()).into(),
        ..View::default()
    }
}

/// `/artifact` 里等人过目的那一份：`› □ new implementation_plan.md   open  approve reject`。
fn reviewed<'a>(rows: &[&'a str]) -> Option<&'a str> {
    let first = rows.iter().find(|row| !row.is_empty())?;
    if !re!(r"^Action required\b").is_match(first) {
        return None;
    }
    let one = re!(r"^[›>] \S (?:(?:new|updated|edited) )?(\S.*?)\s+open\s+approve\s+reject\b");
    let found = rows.iter().find_map(|row| one.captures(row))?;
    Some(found.get(1)?.as_str())
}

/// 选项各是什么意思，照程序的写法。
fn meaning(label: &str) -> &'static str {
    if re!(r"^Yes\b").is_match(label) {
        if re!(r"\(Persist to |\balways allow non-workspace").is_match(label) {
            return "always";
        }
        let here =
            re!(r"\bin this conversation\b|\bfor this (conversation|task)\b|\buntil you exit\b");
        return if here.is_match(label) {
            "session"
        } else {
            "allow"
        };
    }
    match re!(r"^No\b").is_match(label) {
        // 「一直拒绝」不只管这一次，照它的原话显示
        true if re!(r"\balways deny\b").is_match(label) => "other",
        true => "deny",
        false => "other",
    }
}

/// 折开的下一截接回去：在空格处折的补上空格，在连字符后面折的不用。
fn rejoin(text: &mut String, more: &str) {
    if !re!(r"\w-$").is_match(text) {
        text.push(' ');
    }
    text.push_str(more);
}

/// 命令照宽度折开了，一行放得下 `room` 格：下一行头一个词放得下的是它自己换的行，放不下的接回去。
fn unfold(rows: &[&str], room: usize) -> Vec<String> {
    let mut body: Vec<String> = Vec::new();
    let mut last = 0;
    for row in rows {
        let first = row.split(' ').next().unwrap_or_default();
        match body.last_mut() {
            None => body.push(row.trim_start().into()),
            Some(_) if row.is_empty() || last + 1 + cells(first) <= room => {
                body.push(row.to_string());
            }
            // 从一个词中间断开的
            Some(text) if last + first.chars().next().map_or(1, width) > room => text.push_str(row),
            Some(text) => rejoin(text, row),
        }
        last = cells(row);
    }
    body
}

/// 批准框里的命令：本来的每一行前面多三个空格，照宽度折下来的几截顶格。一截放得下 `room` 格，占满的是从词中间断开的。
fn command_of(rows: &[&str], room: usize) -> Vec<String> {
    let mut body: Vec<String> = Vec::new();
    let mut last = 0;
    for row in rows {
        match (row.strip_prefix("   "), body.last_mut()) {
            (None, Some(text)) if !row.is_empty() => {
                if last < room {
                    text.push(' ');
                }
                text.push_str(row);
            }
            (line, _) => body.push(line.unwrap_or(row).into()),
        }
        last = cells(row);
    }
    body
}

/// 编了号的一项。
struct Choice {
    number: usize,
    pointed: bool,
    /// 多选的：勾上了没有
    ticked: Option<bool>,
    label: String,
}

fn option_of(row: &str) -> Option<Choice> {
    let found = re!(r"^([>›]| ) (\d+)\. (?:\[([ x✓])\] )?(\S.*)$").captures(row)?;
    Some(Choice {
        number: found[2].parse().ok()?,
        pointed: &found[1] != " ",
        ticked: found.get(3).map(|ticked| ticked.as_str() != " "),
        label: found[4].trim().into(),
    })
}

/// 编了号的选项，从下往上找到第一项；折行的接回上一项。回它从哪一行起、各项。
fn numbered(rows: &[&str], end: usize) -> Option<(usize, Vec<Choice>)> {
    let mut options = Vec::new();
    let mut rest: Vec<&str> = Vec::new();
    for at in (0..=end).rev() {
        let Some(mut found) = option_of(rows[at]) else {
            // 折下来的那半行：顶格或缩进，中间不隔空行
            if rows[at].is_empty() || rest.len() >= FOLDS {
                return None;
            }
            rest.push(rows[at].trim());
            continue;
        };
        (rest.drain(..).rev()).for_each(|more| rejoin(&mut found.label, more));
        let done = found.number == 1;
        options.push(found);
        if done {
            options.reverse();
            return Some((at, options));
        }
    }
    None
}

/// 批准框的选项。「以后不再问」「一直拒绝」的几项照抄着命令开头的八十来个字，原样换行、空行也在，里面还可能有和选项
/// 长得一样的行：`rows` 里每个号只有一行、从 1 挨着往下排的才认，不然点「拒绝」可能按成批准。
fn listed(rows: &[&str]) -> Option<(usize, Vec<Choice>)> {
    let mut options: Vec<Choice> = Vec::new();
    let mut from = 0;
    for (at, row) in rows.iter().enumerate() {
        match (option_of(row), options.last_mut()) {
            (Some(one), last) => {
                if one.number != last.map_or(0, |last| last.number) + 1 {
                    return None;
                }
                if options.is_empty() {
                    from = at;
                }
                options.push(one);
            }
            (None, Some(last)) if !row.is_empty() => rejoin(&mut last.label, row.trim()),
            (None, _) => {}
        }
    }
    Some((from, options))
}

/// 问的是什么 → 要批准的是什么。
fn about_of(question: &str) -> &'static str {
    let starts = |heads: &[&str]| heads.iter().any(|head| question.starts_with(head));
    match () {
        () if starts(&["Run this command", "Allow sandbox bypass"]) => "command",
        () if starts(&["Accept this file edit", "Allow creation of this file"]) => "edit",
        () if starts(&["Allow access to this URL"]) => "web",
        () if starts(&["Allow calling this tool"]) => "tool",
        () => "",
    }
}

/// 要人批准：横线下面是要做的事（命令、改动），再下面一句问话、编了号的选项。`inside` 是横线到选项之间的几行。
fn approve(inside: &[&str], cols: usize, title: &str, options: &[Choice]) -> AskView {
    fn trim(rows: &mut Vec<&str>) {
        while rows.last() == Some(&"") {
            rows.pop();
        }
    }
    let mut inside: Vec<&str> = (inside.iter().copied())
        .filter(|row| !re!(r"^\s+shift\+tab to auto-approve").is_match(row))
        .collect();
    trim(&mut inside);
    let question = inside.pop().unwrap_or_default();
    trim(&mut inside);
    let about = about_of(question);
    let why = match inside.iter().position(|row| row.starts_with("Reason: ")) {
        Some(at) => inside.split_off(at).join(" ").trim().to_string(),
        None => String::new(),
    };
    trim(&mut inside);
    let mut head = question.to_string();
    if about == "edit" {
        // 头一行是文件和改了几行，下面是对比
        head = match inside.is_empty() {
            true => String::new(),
            false => re!(r"  (\+\d+)?( ?-\d+)?$")
                .replace(inside.remove(0), "")
                .into(),
        };
    } else if (inside.first()).is_some_and(|row| row.starts_with("Requesting permission for:")) {
        inside.remove(0);
    }
    let blank = inside.iter().take_while(|row| row.is_empty()).count();
    inside.drain(..blank);
    // 命令多于四行的收起来，写着藏了几行：写成 `…`，全文照记录里的
    let hidden = re!(r"^\s*⋯ \(\d+ lines? hidden\)$");
    let body = match about {
        "edit" => inside.iter().map(|row| row.to_string()).collect(),
        "command" => (inside.split(|row| hidden.is_match(row)))
            .map(|rows| command_of(rows, cols.saturating_sub(6)))
            .collect::<Vec<_>>()
            .join(&"…".to_string()),
        _ => unfold(&inside, cols.saturating_sub(6)),
    };
    let mut choices: Vec<AskChoice> = Vec::new();
    for option in options {
        let seen = |kind: &str| choices.iter().any(|one| one.kind == kind);
        // 第二个「Yes」是没见过的：不当成批准这一次，照原话显示
        let kind = match meaning(&option.label) {
            "allow" if seen("allow") => "other",
            kind => kind,
        };
        let id = match kind == "other" || seen(kind) {
            true => format!("{kind}{}", option.number),
            false => kind.to_string(),
        };
        let scope = match kind {
            "session" | "always" => scope_of(&option.label),
            _ => String::new(),
        };
        choices.push(AskChoice {
            selected: option.pointed,
            scope,
            ..choice(&id, kind, &option.label, &option.number.to_string())
        });
    }
    let title = match (title, about) {
        // 标题刚好滚出去了的，照问话补上
        ("", "command") => "Command",
        ("", "edit") => "Pending edit",
        ("", _) => question,
        _ => title,
    };
    let detail = [&*head, &*why].into_iter().filter(|text| !text.is_empty());
    let cut = |row: &&str| re!(r"^\s*(…|\.\.\.|↑|↓).*\bmore\b").is_match(row);
    AskView {
        kind: "approve".into(),
        title: title.into(),
        detail: detail.collect::<Vec<_>>().join("\n"),
        body,
        // 放不下的，程序写着还有几行
        complete: !inside.iter().any(cut),
        about: about.into(),
        guess: about != "edit" && inside.len() > 1,
        choices,
        ..AskView::default()
    }
}

/// 改文件的框问的是记录里的哪一条：同一个文件，画出来的那几行里面都有，而且只有这一条。框里最多画二十行，全的在记录里。
pub fn recorded(ask: &AskView, calls: &[Item]) -> Option<String> {
    let file = ask.detail.lines().next()?.replace('\\', "/");
    let row = re!(r"^\s*\d+  ([+-])  (.*)$");
    let flat = |text: &str| text.split_whitespace().collect::<String>();
    let drawn = |sign: &str| -> Vec<String> {
        let rows = ask.body.iter().filter_map(|text| row.captures(text));
        (rows.filter(|found| &found[1] == sign))
            .map(|found| flat(found[2].trim_end_matches('…')))
            .collect()
    };
    let shown = ["-", "+"].map(|sign| (sign, drawn(sign)));
    if shown.iter().all(|(_, rows)| rows.is_empty()) {
        return None;
    }
    let same = |one: &FileEdit| {
        let path = one.path.replace('\\', "/");
        // 主目录写成 `~`，窄了只画得下前半截
        let named = match file.strip_prefix('~') {
            Some(rest) => rest.len() > 1 && path.ends_with(rest),
            None => path.starts_with(&file) || path.ends_with(&format!("/{file}")),
        };
        named
            && shown.iter().all(|(sign, rows)| {
                let mut lines = (one.hunks.iter().flat_map(|hunk| &hunk.lines))
                    .filter_map(|line| line.strip_prefix(*sign));
                // 太长的一行只画了前面
                (rows.iter()).all(|row| lines.any(|line| flat(line).starts_with(row.as_str())))
            })
    };
    let mut found = calls.iter().filter(|item| match &item.body {
        Body::Edit { files, .. } => files.iter().any(same),
        _ => false,
    });
    let one = found.next().filter(|_| found.next().is_none())?;
    Some(one.id.clone())
}

/// 以后不再问的，放开到什么范围。
fn scope_of(label: &str) -> String {
    let found = re!(r"\bfor (commands? that .+?)(?: \(Persist to .*)?$").captures(label);
    match found {
        Some(found) => found[1].into(),
        None => re!(r"^Yes, (and )?").replace(label, "").into(),
    }
}

/// 一个子代理要批准的事。
struct Blocked {
    /// 工具名
    tool: String,
    /// 哪个子代理
    who: String,
    body: Vec<String>,
    choices: Vec<AskChoice>,
}

impl Blocked {
    fn view(self, top: usize, foot: &Option<Foot>) -> View {
        let labels = self.choices.iter().map(|one| &*one.label);
        let parts = (["agent", &self.tool, &self.who].into_iter())
            .chain(self.body.iter().map(String::as_str))
            .chain(["\u{1}"])
            .chain(labels);
        View {
            noise: above(top),
            screen: ScreenKind::Ask,
            busy: Tri::No,
            ask: AskView {
                state: Presence::Present,
                mark: mark(parts),
                kind: "approve".into(),
                about: if self.tool == "Bash" { "command" } else { "" }.into(),
                title: self.tool,
                detail: self.who,
                guess: self.body.len() > 1,
                body: self.body,
                complete: true,
                choices: self.choices,
                ..AskView::default()
            },
            status: status_of(foot),
            ..View::default()
        }
    }

    /// 一页放不下，还差 `above` 行。
    fn cut(who: &str, above: u16, foot: &Option<Foot>) -> View {
        View {
            above,
            ..unclear(&format!("main › {who}"), foot)
        }
    }
}

/// 子代理要批准，主代理停在输入框上，写在输入框上面：` ┃ self: Ping Runner needs approval for Bash`，一条横线，空一行
/// 是要做的事，末尾 ` ┃ ctrl+k approve · alt+j manage`。`rule` 是输入框上面那条横线。
fn blocked(rows: &[&str], rule: usize, cols: usize, foot: &Option<Foot>) -> Option<View> {
    let last = rule.checked_sub(1)?;
    if !re!(r"^ ┃ ctrl\+k approve\b").is_match(rows[last]) {
        return None;
    }
    // 从下往上连着的这一段。要做的事里也会有「needs approval for」、横线：只认最上面的
    let mut inside: Vec<&str> = (rows[..last].iter().rev())
        .map_while(|row| row.strip_prefix(" ┃"))
        .map(|row| row.strip_prefix(' ').unwrap_or(row))
        .collect();
    inside.reverse();
    let line = (inside.iter().take(TITLE)).position(|row| dashes(row));
    let title = inside[..line.unwrap_or(0)].join(" ");
    let Some(found) = re!("^(.+?) needs approval for (.+)$").captures(&title) else {
        // 按 Esc 不是答它
        let mut view = short("Approval Required", foot);
        view.ask.choices.clear();
        return Some(view);
    };
    let ask = Blocked {
        tool: found[2].into(),
        who: found[1].into(),
        body: unfold(within(&inside[line? + 1..]), cols.saturating_sub(6)),
        choices: vec![
            choice("allow", "allow", "approve", "ctrl+k"),
            choice("manage", "other", "manage", "alt+j"),
        ],
    };
    Some(ask.view(last - inside.len(), foot))
}

/// 去掉头尾的空行。
fn within<'a, 'b>(rows: &'a [&'b str]) -> &'a [&'b str] {
    let blank = rows.iter().take_while(|row| row.is_empty()).count();
    let last = rows.iter().rposition(|row| !row.is_empty());
    &rows[blank..last.map_or(blank, |last| last + 1)]
}

/// 子代理的一页（`rows` 到按键提示为止）：是哪个子代理、提示上面的几行、提示。窗口窄时提示折成几行，接成一行。
fn paged<'a, 'b>(rows: &'a [&'b str]) -> Option<(&'b str, &'a [&'b str], String)> {
    let who = rows.first()?.trim().strip_prefix("main › ")?;
    let start = re!(r"(?i)^\s*↑/↓ (navigate|scroll)\b");
    let from = (rows.iter()).rposition(|row| start.is_match(row))?;
    let hint = joined(&rows[from..]);
    (rows.len() - from < 5).then(|| (who, &rows[..from], hint))
}

/// 打开了要批准的那个子代理的一页：`⚠ Approval Required`、`> Bash`、要做的事、编了号的选项，一条横线，
/// 再下面是它做过的（`Trajectory — …`）。`rows` 到按键提示为止。
fn managed(rows: &[&str], cols: usize, foot: &Option<Foot>) -> Option<View> {
    let (who, rows, hint) = paged(rows)?;
    if !choosing(&hint) {
        return None;
    }
    // 一页放不下，选项可能还在下面：`(1–29 of 79 lines)`
    let part = re!(r"^\s*\((\d+)–(\d+) of (\d+) lines\)$");
    if let Some(found) = rows.last().and_then(|row| part.captures(row)) {
        let number = |nth: usize| found[nth].parse::<u16>().ok();
        let seen = (number(2)? + 1).checked_sub(number(1)?)?;
        let above = number(3)?.checked_sub(seen).filter(|more| *more > 0)?;
        return Some(Blocked::cut(who, above, foot));
    }
    // 要做的事里也会有编了号的几行、这样的标题：标题只能有一处，选项只认最下面挨着横线的几行
    let only = |from: usize, is: &dyn Fn(&str) -> bool| {
        let mut found = (from..rows.len()).filter(|at| is(rows[*at].trim_start()));
        found.next().filter(|_| found.next().is_none())
    };
    let from = only(0, &|row| row == "⚠ Approval Required")?;
    let tool = rows.get(from + 1)?.trim_start().strip_prefix("> ")?;
    let done = only(from, &|row| row.starts_with("Trajectory — "))?;
    let end = rows[..done].iter().rposition(|row| !row.is_empty())?;
    if tool.starts_with(char::is_whitespace) || !dashes(rows[end].trim_start()) {
        return None;
    }
    let inside: Vec<&str> = (rows.get(from + 2..end)?.iter())
        .map(|row| row.strip_prefix("      ").unwrap_or(row.trim_start()))
        .collect();
    let inside = within(&inside);
    let mut options: Vec<Choice> = Vec::new();
    while options.last().is_none_or(|one| one.number != 1) {
        let row = inside.iter().rev().nth(options.len())?;
        options.push(option_of(row)?);
    }
    options.reverse();
    let in_order = (options.iter().enumerate()).all(|(nth, one)| one.number == nth + 1);
    let pointed = options.iter().filter(|one| one.pointed).count();
    if options.len() < 2 || !in_order || pointed != 1 {
        return None;
    }
    let mut choices: Vec<AskChoice> = (options.iter())
        .map(|one| {
            let (kind, key) = (meaning(&one.label), one.number.to_string());
            AskChoice {
                selected: one.pointed,
                ..choice(&format!("{kind}{key}"), kind, &one.label, &key)
            }
        })
        .collect();
    choices.push(cancel());
    let said = &inside[..inside.len() - options.len()];
    let ask = Blocked {
        tool: tool.into(),
        who: who.into(),
        body: unfold(within(said), cols.saturating_sub(10)),
        choices,
    };
    Some(ask.view(0, foot))
}

/// 一个子代理做到哪了的一页（批准完了还留在上面）：只给人看，盖着输入框。
fn watched(rows: &[&str], foot: &Option<Foot>) -> Option<View> {
    let (_, rows, hint) = paged(rows).filter(|(.., hint)| hint.ends_with(" · esc back"))?;
    Some(View {
        noise: above(rows.len()),
        screen: ScreenKind::Terminal,
        ask: AskView {
            state: Presence::None,
            ..AskView::default()
        },
        leave: "esc".into(),
        status: status_of(foot),
        hint,
        ..View::default()
    })
}

/// 满意度调查（`How's the CLI experience so far? …`、`[1] Good  [2] Fine  [3] Bad  [0] Skip`）：换掉了输入框，
/// 不替人评分，要用输入框时按 0 跳过。
fn surveyed(rows: &[&str], foot: &Option<Foot>) -> Option<View> {
    let (options, said) = rows.split_last()?;
    if !re!(r"^\s*\[1\] .*\[0\] Skip$").is_match(options) {
        return None;
    }
    Some(View {
        noise: above(said.len()),
        screen: ScreenKind::Terminal,
        ask: AskView {
            state: Presence::None,
            ..AskView::default()
        },
        leave: "0".into(),
        status: status_of(foot),
        hint: options.trim().into(),
        ..View::default()
    })
}

/// `Question 1/2: 题` → 题、第几题。题的下面空一行才是选项。
fn posed(rows: &[&str]) -> (String, String) {
    let text = rows.join("\n");
    let text = text.trim();
    match re!(r"^Question(?: (\d+/\d+))?: ((?s:.+))$").captures(text) {
        Some(found) => {
            let nth = found.get(1).map_or("", |nth| nth.as_str());
            (found[2].into(), nth.into())
        }
        None => (text.into(), String::new()),
    }
}

/// 程序问人：`Question 1/2: 题`，单选的 `1. 苹果`，多选的 `1. [ ] 奶酪`，末尾一项 `Write-in...` 自己写。
/// `said` 是选项上面的几行。
fn question(said: &[&str], options: &[Choice]) -> AskView {
    let many = options.iter().any(|option| option.ticked.is_some());
    let mut choices = Vec::new();
    let mut own = false;
    for option in options {
        // 自己写的那一项要另开一屏；多选的写完连同勾上的一起交
        let write = option.ticked.is_none() && re!(r"^Write-in\b").is_match(&option.label);
        own |= write && option.pointed;
        choices.push(AskChoice {
            selected: option.pointed,
            checked: option.ticked == Some(true),
            write,
            ..choice(&format!("o{}", option.number), "other", &option.label, "")
        });
    }
    if many {
        // 指着「自己写」时回车是打开它，不是交
        choices.push(choice(
            "submit",
            "submit",
            "",
            if own { "" } else { "enter" },
        ));
    }
    choices.push(cancel());
    let (title, detail) = posed(said);
    AskView {
        kind: "question".into(),
        title,
        detail,
        complete: true,
        choices,
        nav: nav(if many { "space" } else { "" }),
        ..AskView::default()
    }
}

/// 提问里自己写的那一屏：`Your answer:` 下面写字。`from` 是那一行，`start` 是题从哪一行起。
fn writing(rows: &[&str], start: usize, from: usize) -> AskView {
    // 选项还画在上面
    let mut last = from.saturating_sub(1);
    while last > start && rows[last].is_empty() {
        last -= 1;
    }
    let label = rows[from + 1..].iter().map(|row| row.trim());
    let label = label.collect::<Vec<_>>().join(" ");
    let label = match label.strip_prefix('>') {
        Some(label) => label.strip_prefix(' ').unwrap_or(label),
        None => &label,
    };
    let until = numbered(rows, last).map_or(from, |(at, _)| at);
    let (title, detail) = posed(rows.get(start..until).unwrap_or_default());
    AskView {
        kind: "question".into(),
        title,
        detail,
        complete: true,
        choices: vec![
            AskChoice {
                selected: true,
                ..choice("text", "text", label.trim(), "")
            },
            cancel(),
        ],
        nav: nav(""),
        ..AskView::default()
    }
}

/// 有个框要人答，只能到终端答：看不全、认不准。
fn unclear(title: &str, foot: &Option<Foot>) -> View {
    View {
        screen: ScreenKind::Terminal,
        busy: Tri::No,
        ask: AskView {
            state: Presence::Present,
            mark: mark(["dialog", title]),
            kind: "dialog".into(),
            title: title.into(),
            complete: true,
            choices: vec![cancel()],
            ..AskView::default()
        },
        status: status_of(foot),
        ..View::default()
    }
}

/// 比屏幕高：程序只画最下面一屏，上面的在往回翻的记录里也没有。它改大小时整个重画，临时改高就看得全。
fn short(title: &str, foot: &Option<Foot>) -> View {
    View {
        folded: true,
        stretch: true,
        ..unclear(title, foot)
    }
}

/// 要人确认、问人的那一屏：`hint` 是按键提示从哪一行起、写着什么。不是的是 None。
fn asked(
    rows: &[&str],
    cols: usize,
    (hint, keys): (usize, &str),
    foot: &Option<Foot>,
) -> Option<View> {
    let (tall, rows) = (rows.len(), &rows[..hint]);
    let end = rows.iter().rposition(|row| !row.is_empty())?;
    if !rows.iter().any(|row| option_of(row).is_some())
        && !rows
            .iter()
            .any(|row| row.trim_start().starts_with("Your answer:"))
    {
        return None;
    }
    // 是哪种框照按键提示认：它在最底下，命令里的字到不了
    let command = re!(r"(?i)· (tab Amend|ctrl\+g )").is_match(keys);
    // 标题和它下面的横线
    let line = rows.iter().rposition(|row| rule(row, cols));
    let start = line.map_or(0, |line| line + 1);
    let start = start + (rows[start..=end].iter().take_while(|row| row.is_empty())).count();
    let first = rows.get(start).copied().unwrap_or_default();
    // 横线下面头一行的样子
    let opening = match command {
        true => first == "Requesting permission for:",
        false => re!(r"^Question\b|^\S.*  (\+\d+|-\d+)").is_match(first),
    };
    let known = match line {
        Some(line) => opening || (!command && line > 0),
        // 只差标题
        None => opening && tall >= COPIED,
    };
    let named = if command {
        "Command"
    } else {
        "Antigravity CLI"
    };
    if !known {
        return Some(short(named, foot));
    }
    let title = (line.and_then(|line| line.checked_sub(1))).map_or("", |at| rows[at].trim());
    let heading = if title.is_empty() { first } else { title };
    let answer = (start..=end).find(|at| rows[*at].trim_start().starts_with("Your answer:"));
    let ask = if let Some(answer) = answer {
        writing(&rows[..=end], start, answer)
    } else {
        let questions = !command && re!(r"^Question\b").is_match(heading);
        let found = match questions {
            true => numbered(rows, end),
            false => listed(&rows[start..=end]).map(|(from, options)| (start + from, options)),
        };
        // 命令里有和选项长得一样的行：分不清
        let Some((from, options)) = found else {
            return Some(unclear(named, foot));
        };
        let pointed = options.iter().filter(|one| one.pointed).count();
        if from <= start || options.len() < 2 || pointed != 1 {
            return None;
        }
        let said = &rows[start..from];
        match questions {
            true => question(said, &options),
            false => approve(said, cols, title, &options),
        }
    };
    if command && ask.about != "command" {
        return Some(unclear(named, foot));
    }
    let how = if answer.is_some() { "text" } else { "" };
    let labels = ask.choices.iter().filter(|choice| choice.kind != "text");
    let parts = ([&*ask.kind, how, &*ask.title, &*ask.detail].into_iter())
        .chain(ask.body.iter().map(String::as_str))
        .chain(["\u{1}"])
        .chain(labels.map(|choice| &*choice.label));
    Some(View {
        noise: above(line.map_or(0, |line| line.saturating_sub(1))),
        screen: ScreenKind::Ask,
        busy: Tri::No,
        ask: AskView {
            state: Presence::Present,
            mark: mark(parts),
            ..ask
        },
        status: status_of(foot),
        ..View::default()
    })
}

/// 占着整屏的几选一：信任目录、选登录方式。`hint` 是按键提示那一行。不是的是 None。
fn picking(rows: &[&str], hint: usize, foot: &Option<Foot>) -> Option<View> {
    let end = rows[..hint].iter().rposition(|row| !row.is_empty())?;
    let one = re!(r"^ ?([> ]) (?:\d+\. )?(\S.*)$");
    let mut options: Vec<(String, bool)> = (rows[..=end].iter().rev())
        .map_while(|row| one.captures(row))
        .map(|found| (found[2].to_string(), &found[1] == ">"))
        .collect();
    options.reverse();
    if options.len() < 2 || options.iter().filter(|(_, pointed)| *pointed).count() != 1 {
        return None;
    }
    // 上面的几段话，到程序的标志、别的程序的字为止
    let mut top = end + 1 - options.len();
    let adjacent = top > 0 && !rows[top - 1].is_empty();
    let mut said: Vec<String> = Vec::new();
    let mut words: Vec<&str> = Vec::new();
    // 折开的接回去；折开的路径中间没有空格
    let cut = |words: &mut Vec<&str>, said: &mut Vec<String>| {
        if let Some(first) = words.last() {
            let between = if first.contains(' ') { " " } else { "" };
            words.reverse();
            said.push(words.join(between));
            words.clear();
        }
    };
    while top > 0 && said.len() < 5 && !rows[top - 1].contains(['▀', '▄', '─', '>']) {
        top -= 1;
        match rows[top] {
            "" => cut(&mut words, &mut said),
            row => words.push(row.trim()),
        }
    }
    cut(&mut words, &mut said);
    said.reverse();
    let at = match adjacent {
        true => said.len().checked_sub(1)?,
        false => said.iter().rposition(|text| text.ends_with('?'))?,
    };
    let title = said.remove(at);
    let labels = options.iter().map(|(label, _)| &**label);
    let parts = (["menu", &*title].into_iter())
        .chain(said.iter().map(String::as_str))
        .chain(labels);
    Some(View {
        noise: above(top),
        screen: ScreenKind::Ask,
        busy: Tri::No,
        ask: AskView {
            state: Presence::Present,
            mark: mark(parts),
            kind: "menu".into(),
            detail: said.join("\n"),
            title,
            complete: true,
            choices: (options.iter().enumerate())
                .map(|(nth, (label, pointed))| AskChoice {
                    selected: *pointed,
                    ..choice(&format!("o{}", nth + 1), "other", label, "")
                })
                .collect(),
            nav: nav(""),
            ..AskView::default()
        },
        status: status_of(foot),
        ..View::default()
    })
}

/// 等人过目的计划：在哪个文件、写着什么。
pub struct Document {
    pub file: String,
    pub body: Vec<String>,
}

/// 屏幕上的一行：状态行、提示里有制表符。
fn plain(line: &Line) -> String {
    line.text.replace('\t', " ").trim_end().to_string()
}

/// `read` 按名字读一份等人过目的计划，读不到是 None。
pub fn view(screen: &Screen, names: &Names, read: impl Fn(&str) -> Option<Document>) -> View {
    let texts: Vec<String> = screen.lines.iter().map(plain).collect();
    let rows: Vec<&str> = texts.iter().map(String::as_str).collect();
    let cols = usize::from(screen.cols);
    let starting = || View {
        screen: ScreenKind::Starting,
        ..View::default()
    };
    let Some(end) = rows.iter().rposition(|row| !row.is_empty()) else {
        return starting();
    };
    let foot = footer(&screen.lines[end].text.replace('\t', "  "), names);
    // 状态行上面最后有字的那一行；没有的是头一行
    let last = match &foot {
        Some(_) => rows[..end]
            .iter()
            .rposition(|row| !row.is_empty())
            .unwrap_or(0),
        None => end,
    };
    // 只有状态行的一屏，那一行不拿来认别的
    let under = if foot.is_some() && end == 0 {
        ""
    } else {
        rows[last]
    };

    let (from, hint) = match under {
        "" => (last, String::new()),
        _ => hinted(&rows, last),
    };
    if asking(&hint)
        && let Some(found) = asked(&rows, cols, (from, &hint), &foot)
    {
        return found;
    }
    if picks(&hint)
        && let Some(found) = picking(&rows, from, &foot)
    {
        return found;
    }
    if let Some((top, bottom)) = input_box(&rows[..=end], cols) {
        let seen = typing(screen, &rows, (top, bottom, last), &foot, names, read);
        return aside(&rows[..top], seen);
    }
    if keys(under) {
        let rows = &rows[..=last];
        return (managed(rows, cols, &foot).or_else(|| watched(rows, &foot)))
            .unwrap_or_else(|| dialog(None, rows, &foot, names));
    }
    if let Some(found) = surveyed(&rows[..=last], &foot) {
        return found;
    }
    // 开头那几行在、输入框还没画出来
    match rows
        .iter()
        .any(|row| re!(r"Antigravity CLI \d+\.\d+").is_match(row))
    {
        true => starting(),
        false => View::default(),
    }
}

/// 旁问（`/btw`）画在输入框上面，左边一道竖线；开着时回车是关掉它，发不了话。`rows`：输入框以上的几行，
/// `seen`：照没有它认的。
///
/// ```text
///  ┃ /btw 刚才用的是哪个函数？
///  ┃
///  ┃   用的是 bucket()。
///  ┃ Tab to expand · Enter/Esc to dismiss
/// ```
fn aside(rows: &[&str], seen: View) -> View {
    let barred = |at: &usize| rows[*at].trim_start().starts_with('┃');
    let text = |at: usize| rows[at].trim_start().trim_start_matches('┃').trim();
    let Some(end) = rows.iter().rposition(|row| !row.is_empty()).filter(barred) else {
        return seen;
    };
    let top = (0..=end).rev().take_while(barred).last().unwrap_or(end);
    if !text(top).starts_with("/btw") {
        return seen;
    }
    let head = (top..=end).find(|at| text(*at).is_empty()).unwrap_or(end);
    let keys = text(end);
    let busy = keys.contains("Working...");
    let inside = (head..end).filter(|at| !text(*at).is_empty());
    let span = inside.fold(None::<[u16; 2]>, |span, at| match span {
        None => Some([at as u16; 2]),
        Some([from, _]) => Some([from, at as u16]),
    });
    let known = busy || keys.contains("to dismiss") && span.is_some();
    if !known || head == end {
        return seen;
    }
    let ask = (top..head).map(text).collect::<Vec<_>>().join(" ");
    View {
        screen: ScreenKind::Terminal,
        can_send: false,
        draft: Draft::default(),
        hint: "终端里开着旁问".into(),
        leave: "esc".into(),
        aside: Some(AsideView {
            ask: ask.trim_start_matches("/btw").trim().to_string(),
            busy,
            rows: span.filter(|_| !busy),
            left: 5,
            folded: keys.contains("to scroll"),
            expand: match keys.contains("(truncated)") {
                true => "tab".into(),
                false => String::new(),
            },
            ..AsideView::default()
        }),
        // 它上面的照旧不依据
        noise: (top.checked_sub(1).map(|last| [0, last as u16]).into_iter())
            .chain(
                seen.noise
                    .iter()
                    .copied()
                    .filter(|[from, _]| usize::from(*from) > end),
            )
            .collect(),
        ..seen
    }
}

/// 排着的话列在输入框上面（`▸ …`），从第几行起；没有的是 `top`（输入框上面那条横线）。
fn queued(rows: &[&str], top: usize) -> usize {
    (rows[..top].iter().enumerate().rev())
        .take_while(|(_, row)| !row.is_empty())
        .filter(|(_, row)| row.starts_with("▸ ") && !row.starts_with("▸ 📎"))
        .last()
        .map_or(top, |(at, _)| at)
}

/// 排着的话按什么键马上交出去，最后一句后面写着：`▸ … (alt+m to send immediately)`，窄了会折行。
fn push(rows: &[&str]) -> String {
    let said: String = rows.iter().flat_map(|row| row.split_whitespace()).collect();
    (re!(r"\(([a-z0-9+]+?)tosendimmediately\)$").captures(&said))
        .map_or_else(String::new, |found| found[1].to_string())
}

/// 输入框上面转圈的那一行写着什么（`⣾ Generating...`），没在转的是空的。`top` 是它下面头一行。模型列了步骤的，中间
/// 还隔着清单，紧挨着往下排：
///
/// ```text
/// ⣟ 4/11 steps · 1 skipped · 1 failed · Running command... 2s
///   ⎿  ⋮ 4 earlier
///      ✗ 第五步
///      ● 第六步
///      ⋮ 5 more
/// ```
fn spinning<'a>(rows: &[&'a str], top: usize) -> Option<&'a str> {
    (rows[..top].iter().rev().enumerate())
        .take_while(|(nth, row)| *nth < NEAR || (*nth < LISTED && !row.is_empty()))
        .find_map(|(_, row)| {
            let (first, text) = row.split_once(' ')?;
            let mut first = first.chars();
            let spins = matches!(first.next(), Some('\u{2801}'..='\u{28ff}'));
            (spins && first.next().is_none() && !text.is_empty()).then_some(text)
        })
}

/// 看得到输入框的一屏。`top`、`bottom` 是输入框的两条横线，`last` 是状态行上面最后有字的那一行。
fn typing(
    screen: &Screen,
    rows: &[&str],
    (top, bottom, last): (usize, usize, usize),
    foot: &Option<Foot>,
    names: &Names,
    read: impl Fn(&str) -> Option<Document>,
) -> View {
    let under = rows.get(bottom + 1..=last).unwrap_or_default();
    let menu = completing(rows[last]);
    if last > bottom && !menu && keys(rows[last]) {
        let seen = dialog(Some(top), under, foot, names);
        // 等人过目的计划：全文读得到的才出成批准计划，按的键管指着的那一份
        let Some((name, plan)) = reviewed(under).and_then(|name| Some((name, read(name)?))) else {
            return seen;
        };
        return View {
            screen: ScreenKind::Ask,
            ask: AskView {
                state: Presence::Present,
                mark: mark(["plan", &plan.file]),
                kind: "plan".into(),
                title: name.into(),
                body: plan.body,
                file: plan.file,
                complete: true,
                choices: vec![
                    choice("allow", "allow", "Approve", "y"),
                    choice("deny", "deny", "Reject", "n"),
                    cancel(),
                ],
                ..AskView::default()
            },
            ..seen
        };
    }
    // 在跑的子代理列在输入框下面，再一条横线；临时的提示（`press esc again to rewind`）一两行。别的没见过
    let agents = under
        .iter()
        .position(|row| dashes(row))
        .map_or(0, |at| at + 1);
    let notes = under[agents..].iter().filter(|row| !row.is_empty());
    if !menu && notes.count() > 2 {
        return View::default();
    }
    // 它们在跑，主代理停在输入框上：回话来了接着干，这一轮没完。人打断了的不算
    let said = rows[..top].iter().rfind(|row| !row.is_empty());
    let helping = (under[..agents].iter()).any(|row| row.trim_start().starts_with("● Agent("))
        && !said.is_some_and(|row| interrupted(row));
    let below = (!menu && last > bottom).then_some([bottom as u16 + 1, last as u16]);
    if let Some(mut waits) = blocked(rows, top, usize::from(screen.cols), foot) {
        // 输入框下面写着它等了几秒
        waits.noise.extend(below);
        return waits;
    }
    let queue = queued(rows, top);
    let spinning = spinning(rows, queue).unwrap_or_default();
    // 框里有字时左边是空的，只看得到转圈。排着话的，手上的活没完
    let held = |left: &str| left == "esc to cancel" || left.starts_with("press ↑ to edit queued");
    let own = !spinning.is_empty() || (!menu && foot.as_ref().is_some_and(|foot| held(&foot.left)));
    let busy = own || helping;
    let compact = spinning.starts_with("Compacting conversation");
    let secs = (spinning.split_once('('))
        .filter(|_| compact)
        .and_then(|(_, rest)| seconds(rest.split(')').next().unwrap_or_default()));
    View {
        noise: above(top).into_iter().chain(below).collect(),
        screen: ScreenKind::Input,
        busy: if busy { Tri::Yes } else { Tri::No },
        // 这时按 Esc 停不了它们，按两下还会打开回退面板
        only_subtasks: busy && !own,
        // 干活时也收：排着，这一步做完交给模型
        can_send: true,
        draft: draft_of(&screen.lines, rows, top, bottom),
        push: push(&rows[queue..top]),
        progress: busy.then(|| Progress {
            secs,
            why: if compact { "compact" } else { "work" }.into(),
            ..Progress::default()
        }),
        ask: AskView {
            state: Presence::None,
            ..AskView::default()
        },
        status: status_of(foot),
        ..View::default()
    }
}

/// 输入框下面列着在后台跑的命令（`● [17:42:11] npm run dev running`），或者状态行上写着有几条。
pub fn jobs(screen: &Screen) -> bool {
    let rows: Vec<&str> = (screen.lines.iter())
        .map(|line| line.text.trim_end())
        .collect();
    let Some((_, bottom)) = input_box(&rows, usize::from(screen.cols)) else {
        return false;
    };
    let job = re!(r"^\s*\S \[\d+:\d+:\d+\] |\b\d+ task\(s\)");
    rows[bottom + 1..].iter().any(|row| job.is_match(row))
}

/// 这一轮是怎么停的。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stopped {
    /// 出错的原话；打断的是空的
    pub text: String,
    /// 错误号那一行；打断的是空的
    pub id: String,
}

/// 输入框上面最后写着这一轮是怎么停的：打断了、出错了，这两样记录里都不写。都不是的是 None。
pub fn stopped(screen: &Screen) -> Option<Stopped> {
    let rows: Vec<&str> = (screen.lines.iter())
        .map(|line| line.text.trim_end())
        .collect();
    let (top, _) = input_box(&rows, usize::from(screen.cols))?;
    let at = rows[..top].iter().rposition(|row| !row.is_empty())?;
    if interrupted(rows[at]) {
        return Some(Stopped {
            text: String::new(),
            id: String::new(),
        });
    }
    // `⚠ agent executor error: …`，折成几行，末尾是错误号
    if !rows[at].starts_with("Error ID: ") {
        return None;
    }
    let mut text = String::new();
    for row in rows[..at].iter().rev().take_while(|row| !row.is_empty()) {
        let tight = text.is_empty() || row.ends_with(['-', '/']);
        text = format!("{row}{}{text}", if tight { "" } else { " " });
        if let Some(text) = text.strip_prefix("⚠ ") {
            return Some(Stopped {
                text: text.into(),
                id: rows[at].into(),
            });
        }
    }
    None
}
