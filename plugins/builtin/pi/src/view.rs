//! 认画面：一屏字 → 现在是哪种界面。纯函数，样本在插件库的 `samples/` 里。
//!
//! pi 的界面从下往上：状态行（花费、上下文、模型 • 思考深度）、目录行、横线、输入框、横线。干活时输入框上面
//! 那条横线里带着转圈和「Working」。选模型这类面板把输入框换掉，下面那条横线还在。输入框最高占屏幕的三成
//! （至少五行），放不下的滚出去，横线中间写着「↑ 3 more」「↓ 1 more」。

use fr_plugin::proto::{
    AskChoice, AskView, Draft, DraftState, Nav, Panel, PanelOption, Presence, Progress, Screen,
    ScreenKind, Status, Tri, View,
};
use sha2::{Digest, Sha256};

use crate::re;

/// 标题最多写这么多字
const TITLE_MAX: usize = 80;

fn rule(row: &str) -> bool {
    re!(r"^─+(?: [↑↓] \d+ more ─+)?$").is_match(row)
}

/// 干活时的上横线写着在做什么：`── ⠋ Working ─────`，滚出去几行的后面写着；窗口窄得写不下的只剩转圈（空的）。
fn working(row: &str) -> Option<String> {
    let found =
        re!(r"^(?:── (\S) (.+?) ─{3,}(?: ↑ \d+ more ─+)?|─{0,3}[⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏]─+)$").captures(row)?;
    Some(
        found
            .get(2)
            .map_or(String::new(), |doing| doing.as_str().into()),
    )
}

/// 有几行滚出去了
fn clipped(row: &str) -> bool {
    re!(r" [↑↓] \d+ more ─").is_match(row)
}

/// 状态行右边写着的思考深度：`gpt-6.1-sol • low`
fn effort(row: &str) -> Option<String> {
    let found = re!(r"\S+ • (off|minimal|low|medium|high|xhigh|max)$").captures(row)?;
    Some(found[1].into())
}

/// 没登录、没选模型时，状态行上的模型是它的占位：`0.0%/0 (auto)  …  unknown`
fn modelless(row: &str) -> bool {
    re!(r"%/0(?: \(auto\))?\s+unknown$").is_match(row)
}

/// 没登录：发的话只换来屏幕上一行报错，记录里什么都没有。当成一个要到终端里办的框，话先不发，登录好了接着发。
/// 标题是它自己的话（报错滚出去了也一样）
fn login(bottom: usize, status: Status) -> View {
    let title = "No models available. Use /login to log into a provider via OAuth or API key.";
    View {
        noise: vec![[0, bottom as u16]],
        screen: ScreenKind::Terminal,
        busy: Tri::No,
        ask: AskView {
            state: Presence::Present,
            mark: mark(&["dialog", title]),
            kind: "dialog".into(),
            title: title.into(),
            complete: true,
            ..AskView::default()
        },
        status,
        ..View::default()
    }
}

/// 在程序里新开了对话（`/new`）：清屏以后只有这一行
fn fresh(row: &str) -> bool {
    re!(r"^ ✓ New session started$").is_match(row)
}

/// 在程序里换到了别的对话（`/resume`）：重画那个对话，最后是这一行
fn resumed(row: &str) -> bool {
    row == " Resumed session"
}

fn width(row: &str) -> usize {
    row.chars().count()
}

fn blank(row: &str) -> bool {
    row.trim().is_empty()
}

fn cut(text: &str) -> String {
    text.chars().take(TITLE_MAX).collect()
}

/// 满宽的横线：话里也会有一行横线，没有这么宽。
fn ruled(row: &str, cols: usize) -> bool {
    width(row) >= cols && rule(row)
}

/// 输入框、面板的上边。
fn edge(row: &str, cols: usize) -> bool {
    ruled(row, cols) || working(row).is_some()
}

fn mark(parts: &[&str]) -> String {
    let hash = Sha256::digest(parts.join("\n"));
    hash[..6].iter().map(|byte| format!("{byte:02x}")).collect()
}

fn escape() -> AskChoice {
    AskChoice {
        id: "cancel".into(),
        kind: "cancel".into(),
        key: "esc".into(),
        ..AskChoice::default()
    }
}

/// 一列选项选一个（启动时问信不信任这个目录）：两条横线之间是标题、说明、选项，`→` 指着一项，最底下一行淡色的
/// 按键提示。带搜索、会滚动的面板（选模型）提示行写法不同，不算。
fn menu(screen: &Screen, rows: &[&str], bottom: usize) -> Option<View> {
    let cols = usize::from(screen.cols);
    let at = rows[..bottom].iter().rposition(|row| !blank(row))?;
    let hint = &screen.lines[at];
    let words = hint.text.trim();
    if hint.faint < width(words) || !re!(r"(?i)navigate\s+enter select").is_match(words) {
        return None;
    }
    // 上面那条横线滚出去了：没读全
    let top = rows[..at].iter().rposition(|row| edge(row, cols))? + 1;
    let end = top + rows[top..at].iter().rposition(|row| !blank(row))? + 1;
    let start = (rows[top..end].iter())
        .rposition(|row| blank(row))
        .map_or(top, |row| top + row + 1);
    let mut pointed = (rows[start..end].iter()).filter(|row| re!(r"^\s*→ \S").is_match(row));
    let (Some(pointed), None) = (pointed.next(), pointed.next()) else {
        return None;
    };
    // 选项的字从这一列开始；更靠左的是上一项折下来的
    let col = pointed.chars().position(|one| one == '→')? + 2;
    let mut options: Vec<(String, bool)> = Vec::new();
    for row in &rows[start..end] {
        let from = row.chars().take_while(|one| one.is_whitespace()).count();
        if row == pointed {
            let label: String = row.chars().skip(col).collect();
            options.push((label.trim().into(), true));
        } else if from == col {
            options.push((row.trim().into(), false));
        } else {
            let (last, _) = options.last_mut().filter(|_| from < col)?;
            *last = format!("{last} {}", row.trim());
        }
    }
    let heading: Vec<&str> = (rows[top..start].iter().map(|row| row.trim()))
        .filter(|row| !row.is_empty())
        .collect();
    let (title, detail) = heading.split_first()?;
    if options.len() < 2 {
        return None;
    }
    let labels = options.iter().map(|(label, _)| &**label);
    let parts: Vec<&str> = (["menu"].into_iter().chain(heading.iter().copied()))
        .chain(["\u{1}"])
        .chain(labels)
        .collect();
    let mark = mark(&parts);
    let choices = options.into_iter().enumerate();
    let mut choices: Vec<AskChoice> = choices
        .map(|(at, (label, selected))| AskChoice {
            id: format!("o{}", at + 1),
            kind: "other".into(),
            label,
            selected,
            ..AskChoice::default()
        })
        .collect();
    if re!(r"(?i)cancel").is_match(words) {
        choices.push(escape());
    }
    let mut noise = vec![[0, top as u16 - 1]];
    if bottom + 1 < rows.len() {
        noise.push([bottom as u16 + 1, rows.len() as u16 - 1]);
    }
    Some(View {
        noise,
        screen: ScreenKind::Ask,
        busy: Tri::No,
        ask: AskView {
            state: Presence::Present,
            mark,
            kind: "menu".into(),
            title: cut(title),
            detail: detail.join("\n"),
            complete: true,
            choices,
            nav: Some(Nav {
                prev: "up".into(),
                next: "down".into(),
                confirm: "enter".into(),
                ..Nav::default()
            }),
            ..AskView::default()
        },
        hint: words.into(),
        ..View::default()
    })
}

/// 选模型的面板（`/model`）：一行一个 `名字 [提供方]`，`→` 指着一项。kuaid 替人换模型时照它挪、按回车（只管这一个
/// 会话；Ctrl+S 才是存成默认）。
fn models(rows: &[&str], hint: &str) -> Option<Panel> {
    if !re!(r"(?i)enter to select").is_match(hint) {
        return None;
    }
    let options: Vec<PanelOption> = (rows.iter())
        .filter_map(|row| {
            let found = re!(r"^(→|\s)\s+(✓\s+)?(\S+) \[([^\]]+)\]").captures(row)?;
            Some(PanelOption {
                id: format!("{}/{}", &found[4], &found[3]),
                label: found[3].into(),
                pointed: &found[1] == "→",
                current: found.get(2).is_some(),
                ..PanelOption::default()
            })
        })
        .collect();
    let pointed = options.iter().filter(|option| option.pointed).count();
    (options.len() >= 2 && pointed == 1).then(|| Panel {
        id: "model".into(),
        options,
        prev: "up".into(),
        next: "down".into(),
        apply: "enter".into(),
    })
}

/// 输入框里的字：`typed` 是两条横线之间的几行。
fn draft(typed: &[&str], clipped: bool) -> Draft {
    // 程序把贴进去的长文字折成的记号：`[paste #1 +12 lines]`、`[paste #2 1234 chars]`
    let folded = re!(r"\[paste #\d+ (?:\+(\d+) lines|(\d+) chars)\]");
    let text = typed.join("\n").trim().to_string();
    if clipped {
        return Draft {
            state: DraftState::Partial,
            text,
            ..Draft::default()
        };
    }
    if text.is_empty() {
        return Draft {
            state: DraftState::Empty,
            ..Draft::default()
        };
    }
    if let Some(found) = folded.captures(&text) {
        let count = |nth: usize| found.get(nth)?.as_str().parse().ok();
        return Draft {
            state: DraftState::Folded,
            lines: count(1),
            chars: count(2),
            ..Draft::default()
        };
    }
    Draft {
        state: DraftState::Text,
        text,
        lines: Some(typed.len() as u64),
        ..Draft::default()
    }
}

/// 转圈后面写着的 → 在做什么。
fn progress(doing: &str) -> Progress {
    // 重试时写的，后面跟着倒数：`Retrying (1/3) in 2s... (escape to cancel)`
    let retry = re!(r"^Retrying \(\d+/\d+\)").find(doing);
    Progress {
        why: match re!(r"(?i)compact").is_match(doing) {
            true => "compact".into(),
            false => "work".into(),
        },
        what: retry.map_or(String::new(), |retry| format!("{}…", retry.as_str())),
        ..Progress::default()
    }
}

pub fn view(screen: &Screen) -> View {
    let rows: Vec<&str> = screen.lines.iter().map(|line| &*line.text).collect();
    let cols = usize::from(screen.cols);
    // 最后一条横线：它下面是目录行、状态行
    let bottom = rows.iter().rposition(|row| ruled(row, cols));
    if let Some(asked) = bottom.and_then(|bottom| menu(screen, &rows, bottom)) {
        return asked;
    }
    let below = bottom.map_or(&[][..], |bottom| &rows[bottom + 1..]);
    let footer: Vec<&str> = below.iter().copied().filter(|row| !blank(row)).collect();
    // 敲 `/`、`@` 时输入框下面弹出候选（一行一项，`→` 指着一项），排在目录行上面：还是输入框
    let suggesting = |footer: &[&str]| {
        let item = |row: &&str| re!(r"^(→ | {2})\S").is_match(row);
        effort(footer[footer.len() - 1]).is_some() && footer[..footer.len() - 2].iter().all(item)
    };
    let bottom = bottom.filter(|_| match footer.len() {
        0 => false,
        1..=3 => true,
        _ => suggesting(&footer),
    });
    let Some(bottom) = bottom else {
        // 刚起来：横线和状态行还没画出来
        let logo = |row: &&str| re!(r"^ [▀█ ]+ v\d").is_match(row);
        let starting = rows.iter().all(|row| blank(row)) || rows.iter().any(logo);
        return View {
            screen: match starting {
                true => ScreenKind::Starting,
                false => ScreenKind::Unknown,
            },
            ..View::default()
        };
    };
    let status = Status {
        effort: effort(footer[footer.len() - 1]),
        ..Status::default()
    };

    // 输入框上面那条横线
    let top = rows[..bottom].iter().rposition(|row| edge(row, cols));
    // 面板（选模型、恢复会话、设置）把输入框换掉：里面有整行淡色的按键提示（人敲的字不是淡色的）。提示在最底下
    // （选模型）或在标题下面（恢复会话）；上面那条横线滚出去了的只看最底下一行
    let last = rows[..bottom].iter().rposition(|row| !blank(row));
    let from = top.map_or(last.unwrap_or(0), |top| top + 1);
    let hinted = |row: &usize| {
        let (words, faint) = (rows[*row].trim(), screen.lines[*row].faint);
        !words.is_empty()
            && faint >= width(words)
            && re!(r"(?i)cancel|close|esc|ctrl\+|enter to").is_match(words)
    };
    if let Some(hint) = (from..last.map_or(0, |last| last + 1)).rev().find(hinted) {
        return panel(&rows, hint, bottom, cols, status);
    }
    // 比输入框最高的还高：不是输入框
    let most = 5.max(usize::from(screen.rows) * 3 / 10);
    let Some(top) = top.filter(|top| bottom - top - 1 <= most) else {
        return View {
            status,
            ..View::default()
        };
    };

    let working = working(rows[top]);
    if working.is_none() && modelless(footer[footer.len() - 1]) {
        return login(bottom, status);
    }
    let draft = draft(
        &rows[top + 1..bottom],
        clipped(rows[top]) || clipped(rows[bottom]),
    );
    // 有话排着：最后一行说怎么改它们。按 Esc 停下，它们回到输入框里，kuaid 接着按回车。框里有别的字时会混在一起，
    // 不做
    let above = rows[..top].iter().rfind(|row| !blank(row));
    let queued = working.is_some()
        && draft.state == DraftState::Empty
        && above.is_some_and(|row| re!(r"^ ↳ .+ to edit all queued messages$").is_match(row));
    View {
        // 输入框以上的不依据（回答在往上滚、转圈在变）；状态行里的用量也在变
        noise: vec![[0, top as u16], [bottom as u16 + 1, rows.len() as u16 - 1]],
        screen: ScreenKind::Input,
        busy: match working {
            Some(_) => Tri::Yes,
            None => Tri::No,
        },
        // 干活时也收：排着，这一步做完交给模型
        can_send: true,
        draft,
        progress: working.as_deref().map(progress),
        push: if queued { "esc".into() } else { String::new() },
        ask: AskView {
            state: Presence::None,
            ..AskView::default()
        },
        status,
        rebind: (rows[..top].iter()).any(|row| fresh(row) || resumed(row)),
        ..View::default()
    }
}

/// 面板：到终端里操作，给一个「关掉」。
fn panel(rows: &[&str], hint: usize, bottom: usize, cols: usize, status: Status) -> View {
    let start = (rows[..hint].iter())
        .rposition(|row| edge(row, cols))
        .map_or(0, |row| row + 1);
    let picker = models(&rows[start..hint], rows[hint]);
    // 选模型的面板没有标题（第一行是一句提醒）。标题那一行右边可能还有别的（恢复会话的筛选条件）
    let title = match picker {
        Some(_) => "Select model".to_string(),
        None => {
            let first = rows[start..bottom].iter().find(|row| !blank(row));
            let first = first.map_or("", |row| row.trim());
            cut(re!(r"\s{2,}").split(first).next().unwrap_or_default())
        }
    };
    View {
        noise: match start {
            0 => Vec::new(),
            start => vec![[0, start as u16 - 1]],
        },
        screen: ScreenKind::Terminal,
        ask: AskView {
            state: Presence::Present,
            mark: mark(&["dialog", &title]),
            kind: "dialog".into(),
            title,
            complete: true,
            choices: vec![escape()],
            ..AskView::default()
        },
        status,
        panel: picker,
        hint: rows[hint].trim().into(),
        ..View::default()
    }
}

/// 在程序里换了对话。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turned {
    /// `/new`
    Fresh,
    /// `/resume`
    Resumed,
}

/// 屏幕上最后一个「换了对话」的记号，和它上面各行的字。`seen` 是这一屏的判断。认会话时用：`/new` 之后等新文件，
/// `/resume` 之后照屏幕上重画的对话找是哪个。
pub fn turned<'a>(screen: &'a Screen, seen: &View) -> Option<(Turned, Vec<&'a str>)> {
    if !seen.rebind {
        return None;
    }
    let top = usize::from(seen.noise.first()?[1]);
    let rows: Vec<&str> = screen.lines[..top].iter().map(|line| &*line.text).collect();
    let at = (rows.iter()).rposition(|row| fresh(row) || resumed(row))?;
    let kind = match fresh(rows[at]) {
        true => Turned::Fresh,
        false => Turned::Resumed,
    };
    Some((kind, rows[..at].to_vec()))
}

/// 上下文一共多大：状态行上写着 `2.7%/272k`、`?/1.0M`。没写的是 0。
pub fn room_of(screen: &Screen) -> u64 {
    let last = screen.lines.iter().rfind(|line| !blank(&line.text));
    let found = last.and_then(|line| re!(r"(?:\?|\d%)/([\d.]+)([kM]?)").captures(&line.text));
    let Some(found) = found else {
        return 0;
    };
    let unit: f64 = match &found[2] {
        "k" => 1e3,
        "M" => 1e6,
        _ => 1.,
    };
    (found[1].parse::<f64>().unwrap_or(0.) * unit).round() as u64
}
