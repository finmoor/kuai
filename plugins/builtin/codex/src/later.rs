//! 问了接着干活的提问（`request_user_input_async`，0.179 起）：屏幕上什么样，记录里怎么写。
//!
//! - **还没打开**：输入框上面写着 `• Queued follow-up inputs`，底下 `  ? 3 questions`、`    shift+← to answer`。
//!   问了 10 秒没打开，题数后面写 20 秒倒计时（`? 1 question · 15s`），数完照旧列着。
//! - **开着一题**：换下输入框。头一行 `  1 of 3`（只剩一题的没有），题目，一列编号的选项，末尾一项 `Other`
//!   指着它就能打字；没有选项的只有一栏打字的地方。最后是按键的提示，窗口窄的折成几行。交了、跳过了自己翻到
//!   下一题，都没了回到输入框。窗口矮的选项在里面滚，提示里写着 `option 1/4`。
//! - 答一题交一题，当场交给模型。一轮做完时没答的就没了，屏幕上只剩对话里的题目。
//!
//! 记录里，问的是一条 `AgentMessage`，带着 `questions`；答的是用户的一句话，写在
//! `<send_user_message_question_reply>` 里。跳过的不写。

use fr_core::agent::{Question, QuestionOption};
use fr_core::term_text::rejoin;
use fr_plugin::proto::{Draft, DraftState, Later, LaterPage, Line, Nav, Screen};
use serde_json::Value;

use crate::view::folded;

/// 记录里，答的话的头尾
const REPLY: &str = "<send_user_message_question_reply>";
const REPLY_END: &str = "</send_user_message_question_reply>";
/// 记录里，调的是哪个工具
const TOOL: &str = "request_user_input_async";
/// 输入框上面最多往上找这么多行
const QUEUE_ROWS: usize = 12;
/// 按键的提示最多折成几行
const HINT_ROWS: usize = 5;
/// 打字的地方空着时的占位字
const EMPTY: &str = "Type your answer";
const OTHER: &str = "Other";

fn blank(row: &Line) -> bool {
    row.text.trim().is_empty()
}

/// 屏幕上写的键（`shift+←`）→ 我们的写法。
fn key(shown: &str) -> String {
    let arrows = [("←", "left"), ("→", "right"), ("↑", "up"), ("↓", "down")];
    (arrows.iter()).fold(shown.to_string(), |text, (arrow, name)| {
        text.replace(arrow, name)
    })
}

/// 输入框上面（第 `top` 行往上）写着还有几题没答。
pub fn queued(rows: &[Line], top: usize) -> Option<Later> {
    let from = top.saturating_sub(QUEUE_ROWS);
    (from..top).rev().find_map(|at| {
        let count = rows[at].text.trim().strip_prefix("? ")?;
        let (count, what) = count.split_once(' ')?;
        let what = what.split_once(" · ").map_or(what, |(what, _)| what);
        let next = rows.get(at + 1)?.text.trim().strip_suffix(" to answer")?;
        matches!(what, "question" | "questions").then_some(Later {
            left: count.parse().ok()?,
            next: key(next),
            page: None,
        })
    })
}

/// 一行提示里的一样样：按什么键、做什么。
fn hints(rows: &[Line]) -> impl Iterator<Item = (&str, &str)> {
    (rows.iter())
        .flat_map(|row| row.text.split("  "))
        .filter_map(|part| part.trim().split_once(' '))
}

/// 选项 `  › 2. 网络硬盘`：指着没有，编号，写的字。
fn option(text: &str) -> Option<(bool, usize, &str)> {
    let (pointed, rest) = match text.strip_prefix("  › ") {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix("    ")?),
    };
    let (number, name) = rest.split_once(". ")?;
    let number = number.parse().ok().filter(|number| *number > 0)?;
    Some((pointed, number, name))
}

/// 几行接回一段。
fn joined<'a>(rows: impl Iterator<Item = &'a Line>, cols: u16) -> String {
    let edge = usize::from(cols).saturating_sub(2);
    let mut out = String::new();
    let mut full = false;
    for row in rows {
        rejoin(&mut out, row.text.trim(), full, edge.saturating_sub(5));
        full = fr_core::term_text::cells(row.text.trim_end()) >= edge;
    }
    out
}

/// 自己写的那一栏有这么多行，前面的可能滚出去了
const TALL: usize = 3;

/// 自己写的那一栏里的字，一行一行照屏幕上的（折下来的分不清）。这一题从第 `top` 行起：占满了整个屏幕的、写了好几行
/// 的，可能在里面滚，只看得见一截。
fn draft(text: String, top: usize) -> Draft {
    let chars = folded(&text);
    Draft {
        state: match chars {
            _ if text.is_empty() => DraftState::Empty,
            Some(_) => DraftState::Folded,
            None if top == 0 || text.lines().count() >= TALL => DraftState::Partial,
            None => DraftState::Text,
        },
        text,
        chars,
        ..Draft::default()
    }
}

/// 屏幕末尾（写着字的有 `end` 行）开着一题：从第几行起、什么样、按什么键退回去。
pub fn page(screen: &Screen, end: usize) -> Option<(usize, Later, String)> {
    let rows = &screen.lines[..end];
    let foot = (end.saturating_sub(HINT_ROWS)..end)
        .rev()
        .take_while(|&at| !blank(&rows[at]))
        .last()?;
    let find = |what: &str| {
        (hints(&rows[foot..]).find(|(_, does)| *does == what)).map(|(shown, _)| key(shown))
    };
    let (confirm, skip) = (find("submit")?, find("skip")?);
    let back = find("main prompt").or_else(|| find("prev question"))?;
    // 往上到顶格的字（对话里的一条、`• Queued …`）为止
    let top = (0..foot)
        .rev()
        .find(|&at| rows[at].text.starts_with(|c: char| c != ' '))
        .map_or(0, |at| at + 1);
    let mut from = (top..foot).find(|&at| !blank(&rows[at]))?;
    let count = |text: &str| -> Option<usize> {
        let (at, all) = text.trim().split_once(" of ")?;
        at.parse::<usize>().ok()?;
        all.parse().ok()
    };
    let left = count(&rows[from].text);
    if left.is_some() {
        from = (from + 1..foot).find(|&at| !blank(&rows[at]))?;
    }
    let first = (from..foot).find(|&at| option(&rows[at].text).is_some());
    let mut page = LaterPage {
        nav: Nav {
            prev: "up".into(),
            next: "down".into(),
            confirm,
            ..Nav::default()
        },
        skip,
        ..LaterPage::default()
    };
    let last = (from..foot).rfind(|&at| !blank(&rows[at]))?;
    let body = match first {
        Some(first) => {
            let listed = |at: usize| option(&rows[at].text);
            let at = (first..=last).find(|&at| listed(at).is_some_and(|(on, ..)| on))?;
            let (_, number, name) = listed(at)?;
            let total = (hints(&rows[foot..]))
                .find(|(shown, _)| *shown == "option")
                .and_then(|(_, at)| at.split_once('/')?.1.parse().ok())
                .or_else(|| (first..=last).rev().find_map(|at| Some(listed(at)?.1)))?;
            page.at = Some(number - 1);
            if number == total {
                let more = (at + 1..=last).take_while(|&at| listed(at).is_none());
                let typed = match name == OTHER && more.clone().next().is_none() {
                    true => String::new(),
                    false => {
                        let all: Vec<&str> = (std::iter::once(name))
                            .chain(more.map(|at| rows[at].text.trim()))
                            .collect();
                        all.join("\n")
                    }
                };
                page.typed = Some(draft(typed, top));
            }
            first
        }
        None => {
            // 光标在打字的地方：它和题目之间隔着空行
            let cursor = usize::from(screen.cursor.row).clamp(from, last);
            let start = (from..=cursor).rev().find(|&at| blank(&rows[at]))? + 1;
            let typed: Vec<&str> = (start..=last).map(|at| rows[at].text.trim()).collect();
            let typed = match typed.as_slice() {
                [EMPTY] => String::new(),
                lines => lines.join("\n"),
            };
            page.typed = Some(draft(typed, top));
            start
        }
    };
    page.title = joined(
        rows[from..body].iter().filter(|row| !blank(row)),
        screen.cols,
    );
    let later = Later {
        left: left.unwrap_or(1),
        next: find("next question").unwrap_or_default(),
        page: Some(page),
    };
    Some((top, later, back))
}

/// 记录里的一条 `AgentMessage` 问了几题的：每题的编号照答的话里写的（`questionItemId`）。
pub fn asked(item: &Value) -> Vec<Question> {
    let call = item["id"].as_str().unwrap_or_default();
    let list = (item["questions"].as_array().into_iter().flatten()).enumerate();
    list.filter_map(|(at, one)| {
        let text = one["title"].as_str()?.trim();
        let options: Vec<QuestionOption> = (one["options"].as_array().into_iter().flatten())
            .filter_map(|option| {
                let label = option.as_str().or_else(|| option["label"].as_str())?;
                Some(QuestionOption {
                    label: label.trim().to_string(),
                    detail: String::new(),
                })
            })
            .collect();
        Some(Question {
            id: format!("{call}:{at}"),
            text: text.to_string(),
            other: true,
            options,
            ..Question::default()
        })
    })
    .collect()
}

/// 用户的一句话是答的几题：每题的编号（同 [`asked`]），写成给人看的。别的话是 None。
pub fn replied(text: &str) -> Option<(Vec<String>, String)> {
    let inside = text.trim().strip_prefix(REPLY)?.strip_suffix(REPLY_END)?;
    let all: Vec<Value> = serde_json::from_str(inside.trim()).ok()?;
    let mut ids = Vec::new();
    let mut said = Vec::new();
    for one in &all {
        let id = one["questionItemId"].as_str().unwrap_or_default();
        if let Ok((tool, call, at)) = serde_json::from_str::<(String, String, usize)>(id)
            && tool == TOOL
        {
            ids.push(format!("{call}:{at}"));
        }
        let word = |key: &str| one[key].as_str().unwrap_or_default().trim().to_string();
        said.push((word("question"), word("answer")));
    }
    Some((ids, fr_core::agent::answered(&said)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn 答的话_认出是哪几题_写成题目和回答() {
        let text = "<send_user_message_question_reply>\n[{\"answer\":\"网络硬盘\",\"question\":\"备份存到哪里？\",\"questionItemId\":\"[\\\"request_user_input_async\\\",\\\"call_1\\\",0]\"}]\n</send_user_message_question_reply>";
        let (ids, said) = replied(text).unwrap();
        assert_eq!(ids, ["call_1:0"]);
        assert_eq!(said, "备份存到哪里？\n网络硬盘");
        assert_eq!(replied("网络硬盘"), None);
        assert_eq!(replied("<send_user_message_question_reply>坏的"), None);
    }

    #[test]
    fn 还有几题没答_写着倒计时的也认() {
        for (shown, left) in [
            ("  ? 1 question", Some(1)),
            ("  ? 1 question · 15s", Some(1)),
            ("  ? 3 questions · 1s", Some(3)),
            ("  ? 1 answer", None),
        ] {
            let rows = ["• Queued follow-up inputs", shown, "    shift+← to answer"];
            let rows = rows.map(|text| Line {
                text: text.into(),
                ..Line::default()
            });
            let later = queued(&rows, rows.len());
            assert_eq!(later.map(|later| later.left), left, "{shown}");
        }
    }

    #[test]
    fn 问的几题_没有选项的只能自己写() {
        let item = json!({"type": "AgentMessage", "id": "call_1", "delivery": "async", "questions": [
            {"title": "备份存到哪里？", "options": ["另一块磁盘", "网络硬盘"]},
            {"title": "保留几天？", "options": null},
        ]});
        let all = asked(&item);
        let ids: Vec<&str> = all.iter().map(|one| one.id.as_str()).collect();
        assert_eq!(ids, ["call_1:0", "call_1:1"]);
        assert_eq!(all[0].options[1].label, "网络硬盘");
        assert!(all[1].options.is_empty() && all[1].other);
        assert!(asked(&json!({"type": "AgentMessage", "id": "m1"})).is_empty());
    }
}
