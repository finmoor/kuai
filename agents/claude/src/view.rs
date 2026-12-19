//! 认画面：一屏字 → 是哪种界面、在不在干活、输入框里的字、提问、状态行。纯函数；认不出就说认不出。
//!
//! 画面的规则在 `fr_core::term_text` 的 `claude_*`（确认框、转圈的那一行、输入框、状态行），这里把
//! 它们的结果拼成协议里的回答。

use fr_core::term_text::{self, Prompt, Row};
use fr_plugin::proto::{
    AskChoice, AskView, Draft, DraftState, Presence, Progress, Screen, ScreenKind, Status, Tri,
    View,
};
use sha2::{Digest, Sha256};

use crate::launch::unified_mode;

/// 压缩对话时转圈那一行写的
const COMPACTING: &str = "Compacting conversation";
/// 干活时底下写的（能打断）
const INTERRUPT: &str = "esc to interrupt";

pub fn view(screen: &Screen) -> View {
    let rows: Vec<Row> = (screen.lines.iter())
        .map(|line| Row {
            text: line.text.clone(),
            wraps: line.wraps,
            faint: line.faint,
        })
        .collect();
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
    let spinner = spinner_row.and_then(|at| term_text::claude_spinner(&rows[at..=at]));
    let interruptible = (rows[end.saturating_sub(12)..end].iter())
        .any(|row| row.text.to_lowercase().contains(INTERRUPT));

    if let Some(prompt) = term_text::claude_prompt(&rows) {
        view.screen = ScreenKind::Ask;
        view.busy = Tri::No;
        view.ask = ask(&prompt);
        // 框顶的实线以上：对话、别人画的行
        let question = rows
            .iter()
            .rposition(|row| row.text.trim() == prompt.question);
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
            let top = (0..end.saturating_sub(1))
                .rev()
                .find(|&at| rule(&rows[at].text) && rows[at + 1].text.starts_with('❯'));
            if let Some(top) = top {
                above(&mut view, top);
            }
            view.draft = draft(text);
            view.busy = match spinner.is_some() || interruptible {
                true => Tri::Yes,
                false => Tri::No,
            };
            if view.busy == Tri::Yes {
                let compacting = spinner_row.is_some_and(|at| rows[at].text.contains(COMPACTING));
                view.progress = Some(Progress {
                    secs: spinner.map(|spinner| spinner.secs),
                    tokens: spinner.and_then(|spinner| spinner.tokens),
                    why: match compacting {
                        true => "compact".into(),
                        false => "work".into(),
                    },
                    retry: serde_json::Value::Null,
                });
            }
            view.status = Status {
                state: Presence::Present,
                model: banner_model(&rows),
                effort: term_text::claude_effort(&rows).map(str::to_string),
                // 对不上统一的五个的不给
                mode: (term_text::claude_mode(&rows))
                    .and_then(unified_mode)
                    .map(str::to_string),
            };
        }
        None => {
            view.ask.state = Presence::Unknown;
            let lower: Vec<String> = (rows[end.saturating_sub(12)..end].iter())
                .map(|row| row.text.to_lowercase())
                .collect();
            let menu = [
                "esc to cancel",
                "enter to confirm",
                "esc to exit",
                "enter to select",
            ];
            if lower
                .iter()
                .any(|text| menu.iter().any(|hint| text.contains(hint)))
            {
                view.screen = ScreenKind::Terminal;
                view.hint = "终端里开着菜单或对话框".into();
            } else if banner_model(&rows).is_some() {
                // 开头那几行在、输入框还没画出来
                view.screen = ScreenKind::Starting;
            }
        }
    }
    view
}

/// 一整行的横线：输入框上下、确认框顶上的边。
fn rule(text: &str) -> bool {
    let text = text.trim();
    text.chars().count() >= 20 && text.chars().all(|c| c == '─')
}

/// 第 `top` 行以上都不依据。
fn above(view: &mut View, top: usize) {
    view.noise.clear();
    if top > 0 {
        view.noise.push([0, (top - 1) as u16]);
    }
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
    let at = rows
        .iter()
        .position(|row| row.text.contains("Claude Code v"))?;
    term_text::claude_model(rows.get(at + 1..at + 2)?)
}

/// 输入框里的字。程序把贴进去的长文字折成一行摘要（`[Pasted text #1 +12 lines]`）的，读不到原文。
fn draft(text: String) -> Draft {
    if text.is_empty() {
        return Draft {
            state: DraftState::Empty,
            ..Draft::default()
        };
    }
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
            chars: None,
            lines,
        };
    }
    Draft {
        state: DraftState::Text,
        text,
        chars: None,
        lines: None,
    }
}

fn ask(prompt: &Prompt) -> AskView {
    let question = prompt.question.to_lowercase();
    let kind = match question.contains("trust") {
        true => "trust",
        false => "approve",
    };
    let mut choices: Vec<AskChoice> = Vec::new();
    for option in &prompt.options {
        let lower = option.label.to_lowercase();
        let (kind, scoped) = if lower.starts_with("yes") {
            if lower.contains("this session") || lower.contains("during this") {
                ("session", true)
            } else if lower.contains("always") || lower.contains("don't ask again") {
                ("always", true)
            } else if lower.contains("allow all") {
                ("session", true)
            } else {
                ("allow", false)
            }
        } else if lower.starts_with("no") {
            ("deny", false)
        } else {
            ("other", false)
        };
        // 编号按意思起；同一种有几项的在后面加序号
        let same = choices.iter().filter(|choice| choice.kind == kind).count();
        choices.push(AskChoice {
            id: match same {
                0 => kind.to_string(),
                more => format!("{kind}{}", more + 1),
            },
            kind: kind.to_string(),
            label: option.label.clone(),
            key: option.key.to_string(),
            selected: option.selected,
            scope: match scoped {
                true => option.label.clone(),
                false => String::new(),
            },
        });
    }
    // 框顶上的实线在屏幕上才读得到要做的事；它滚出去了就是没读全，不出记号
    let complete = !prompt.head.is_empty();
    AskView {
        state: match complete {
            true => Presence::Present,
            false => Presence::Unknown,
        },
        mark: match complete {
            true => mark(prompt),
            false => String::new(),
        },
        kind: kind.to_string(),
        title: prompt.head.first().cloned().unwrap_or_default(),
        detail: match prompt.head.len() {
            0 | 1 => prompt.question.clone(),
            _ => prompt.head[1..].join("\n"),
        },
        body: prompt.body.clone(),
        complete,
        call: None,
        choices,
        note: "after".into(),
        ..AskView::default()
    }
}

/// 提问的记号：按问话、要做的事、每个选项的字算。选中项移到哪、排版不算进去。
fn mark(prompt: &Prompt) -> String {
    let mut hash = Sha256::new();
    let mut add = |text: &str| {
        hash.update(text.as_bytes());
        hash.update([0]);
    };
    add(&prompt.question);
    for line in prompt.head.iter().chain(&prompt.body) {
        add(line);
    }
    add("\u{1}");
    for option in &prompt.options {
        add(&option.label);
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
        assert_eq!((progress.secs, progress.tokens), (Some(65), Some(2300)));
        assert_eq!(progress.why, "work");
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
