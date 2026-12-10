//! 转交（`chat.open` 带 [`fr_core::agent::Open::from`]）：对话中途换一家程序接着做。
//!
//! 新会话带上原会话的对话：原来的条目照搬（编号前面加 [`CARRIED`]，界面淡着画），后面一条提示写
//! 从哪家转来、带了多少。交给新程序的第一句话前面垫上原来的对话（[`Carried::preface`]）：最近
//! [`FULL`] 条消息的原文，更早的只列要点（用户说过的话、改过的文件），要全文时用 `kuai session
//! capture` 读原会话。原会话的程序结束、标「已转交」（`Session::retire`）。

use fr_core::agent::{Agent, Body, CARRIED, Item, ItemStatus};
use fr_core::i18n::{tr, trc};
use fr_core::tf;

/// 带原文的消息最多几条
pub(super) const FULL: usize = 20;
/// 一条消息最多带这么多字，再多截掉（全文用 kuai 读）
const MESSAGE_MAX: usize = 8000;
/// 更早的要点里，用户的话列开头几条、最后几条；改过的文件最多列几个
const EARLIER_HEAD: usize = 5;
const EARLIER_TAIL: usize = 25;
const FILES_MAX: usize = 30;
/// 更早的用户的话每条最多这么多字（只取第一行）
const LINE_MAX: usize = 200;

/// 转交时带过去的。
pub(super) struct Carried {
    /// 照搬的条目（编号已加 [`CARRIED`]，在跑的按停下收尾）
    pub items: Vec<Item>,
    /// 交给新程序的第一句话前面垫的
    pub preface: String,
    /// 一共几条消息、其中几条带原文
    pub messages: usize,
    pub full: usize,
}

/// 消息的字：用户的话（附了图写上几张）、回复、计划。别的条目（工具、命令）不算消息。
fn message(item: &Item) -> Option<String> {
    let text = match &item.body {
        Body::User { text, images } if !text.trim().is_empty() || !images.is_empty() => {
            match images.len() {
                0 => text.clone(),
                n => format!("{text}\n{}", tf!("（附图 {n} 张）", n)),
            }
        }
        Body::Assistant { text } if !text.trim().is_empty() => text.clone(),
        Body::Plan { text } if !text.trim().is_empty() => text.clone(),
        _ => return None,
    };
    Some(text.trim().to_string())
}

/// 最多 `max` 个字，截掉的写上。
fn cut(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…{}", &text[..at], tr("（已截断）")),
        None => text.to_string(),
    }
}

/// 从原会话（`from` 家的程序，Kuai 的编号 `id`）的条目里算出要带过去的。
pub(super) fn carry(items: &[Item], from: Agent, id: &str) -> Carried {
    let picked: Vec<(&Item, String)> = (items.iter())
        .filter_map(|item| Some((item, message(item)?)))
        .collect();
    let full = picked.len().min(FULL);
    let (earlier, recent) = picked.split_at(picked.len() - full);
    let mut out = tf!(
        "以下是此前在 {program} 中的对话（共 {n} 条消息），请接着做。",
        program = from.label(),
        n = picked.len()
    );
    out.push('\n');
    if !earlier.is_empty() {
        out.push_str(&tf!("最近 {full} 条是原文，更早的只列要点。", full));
        out.push_str(&tf!(
            "需要全文时运行：{command}",
            command = format!("kuai session capture {id} -n 1000")
        ));
        out.push_str("\n\n");
        out.push_str(tr("更早的要点："));
        out.push('\n');
        let said: Vec<String> = (earlier.iter())
            .filter(|(item, _)| matches!(item.body, Body::User { .. }))
            .map(|(_, text)| cut(text.lines().next().unwrap_or_default(), LINE_MAX))
            .collect();
        if !said.is_empty() {
            out.push_str(tr("用户说过："));
            out.push('\n');
            let skipped = said.len().saturating_sub(EARLIER_HEAD + EARLIER_TAIL);
            for (n, line) in said.iter().enumerate() {
                if skipped > 0 && n == EARLIER_HEAD {
                    out.push_str(&tf!("- …（省略 {n} 条）", n = skipped));
                    out.push('\n');
                }
                if skipped == 0 || n < EARLIER_HEAD || n >= EARLIER_HEAD + skipped {
                    out.push_str(&format!("- {line}\n"));
                }
            }
        }
        let last = earlier.last().map(|(item, _)| item.at).unwrap_or_default();
        let mut files: Vec<&str> = Vec::new();
        for item in items.iter().filter(|item| item.at <= last) {
            if let Body::Edit { files: edits, .. } = &item.body {
                for edit in edits {
                    if !files.contains(&edit.path.as_str()) {
                        files.push(&edit.path);
                    }
                }
            }
        }
        if !files.is_empty() {
            let shown = files.len().min(FILES_MAX);
            out.push_str(tr("改过的文件："));
            out.push_str(&files[..shown].join(tr("、")));
            if files.len() > shown {
                out.push_str(&tf!(" 等 {n} 个", n = files.len()));
            }
            out.push('\n');
        }
        out.push('\n');
        out.push_str(tr("最近的消息："));
        out.push('\n');
    }
    for (item, text) in recent {
        let who = match item.body {
            Body::User { .. } => trc("转交", "用户"),
            _ => from.label(),
        };
        out.push_str(&format!("【{who}】\n{}\n\n", cut(text, MESSAGE_MAX)));
    }
    out.push_str(tr("新的请求："));
    let items = items.iter().map(carried_item).collect();
    Carried {
        items,
        preface: out,
        messages: picked.len(),
        full,
    }
}

/// 搬过来的一条：编号加 [`CARRIED`]，还在跑的按停下收尾。
fn carried_item(item: &Item) -> Item {
    let mut item = item.clone();
    item.id = format!("{CARRIED}{}", item.id);
    if item.running() {
        item.status = ItemStatus::Stopped;
        item.end = Some(item.end.unwrap_or(item.at));
    }
    item
}

/// 新会话开头那条提示：从哪家转来、带了多少。
pub(super) fn divider(from: Agent, messages: usize, full: usize) -> String {
    match messages > full {
        true => tf!(
            "已从 {program} 转交 · 带上 {n} 条消息（{full} 条完整）",
            program = from.label(),
            n = messages,
            full
        ),
        false => tf!(
            "已从 {program} 转交 · 带上 {n} 条消息",
            program = from.label(),
            n = messages
        ),
    }
}

/// 照搬的条目里用到的图（原会话 `img/` 下的文件名）。
pub(super) fn images(items: &[Item]) -> Vec<String> {
    (items.iter())
        .filter_map(|item| match &item.body {
            Body::User { images, .. } => Some(images.iter().map(|image| image.id.clone())),
            _ => None,
        })
        .flatten()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::agent::{EditOp, FileEdit};

    fn item(id: &str, at: u64, body: Body) -> Item {
        Item {
            id: id.into(),
            turn: 1,
            at,
            end: Some(at),
            status: ItemStatus::Done,
            body,
        }
    }

    fn user(id: &str, at: u64, text: &str) -> Item {
        item(
            id,
            at,
            Body::User {
                text: text.into(),
                images: Vec::new(),
            },
        )
    }

    fn reply(id: &str, at: u64, text: &str) -> Item {
        item(id, at, Body::Assistant { text: text.into() })
    }

    #[test]
    fn 几条消息全带原文() {
        let items = vec![user("u1", 1, "修一下合计"), reply("m1", 2, "已修改")];
        let carried = carry(&items, Agent::Claude, "a1");
        assert_eq!((carried.messages, carried.full), (2, 2));
        let text = &carried.preface;
        assert!(text.starts_with("以下是此前在 Claude 中的对话（共 2 条消息），请接着做。"));
        assert!(!text.contains("更早的要点"), "{text}");
        assert!(
            text.contains("【用户】\n修一下合计\n\n【Claude】\n已修改\n\n"),
            "{text}"
        );
        assert!(text.ends_with("新的请求："), "{text}");
        assert_eq!(carried.items[0].id, "h-u1");
        assert!(carried.items.iter().all(Item::carried));
        assert_eq!(
            divider(Agent::Claude, 2, 2),
            "已从 Claude 转交 · 带上 2 条消息"
        );
    }

    #[test]
    fn 多了只带最近_20_条原文_更早的列要点() {
        let mut items = Vec::new();
        for n in 0..30u64 {
            items.push(user(
                &format!("u{n}"),
                n * 10,
                &format!("第 {n} 句\n第二行"),
            ));
            items.push(reply(&format!("m{n}"), n * 10 + 1, &format!("回复 {n}")));
            if n == 2 {
                let edit = FileEdit::new("src/cart.ts", EditOp::Update, Vec::new());
                items.push(item(
                    &format!("e{n}"),
                    n * 10 + 2,
                    Body::Edit {
                        files: vec![edit],
                        output: String::new(),
                    },
                ));
            }
        }
        let carried = carry(&items, Agent::Codex, "a9");
        assert_eq!((carried.messages, carried.full), (60, 20));
        let text = &carried.preface;
        assert!(
            text.contains("最近 20 条是原文，更早的只列要点。"),
            "{text}"
        );
        assert!(text.contains("kuai session capture a9 -n 1000"), "{text}");
        // 更早的用户的话只取第一行
        assert!(text.contains("- 第 0 句\n"), "{text}");
        assert!(!text.contains("第 0 句\n第二行"), "{text}");
        assert!(text.contains("改过的文件：src/cart.ts\n"), "{text}");
        // 最近 20 条：第 20 句起
        assert!(text.contains("【用户】\n第 20 句\n第二行"), "{text}");
        assert!(text.contains("【Codex】\n回复 29"), "{text}");
        assert!(!text.contains("【用户】\n第 19 句"), "{text}");
        assert_eq!(
            divider(Agent::Codex, 60, 20),
            "已从 Codex 转交 · 带上 60 条消息（20 条完整）"
        );
    }

    #[test]
    fn 在跑的条目按停下收尾_长消息截断() {
        let mut running = reply("m1", 5, &"字".repeat(MESSAGE_MAX + 10));
        running.status = ItemStatus::Running;
        running.end = None;
        let carried = carry(&[running], Agent::Claude, "a1");
        assert_eq!(carried.items[0].status, ItemStatus::Stopped);
        assert_eq!(carried.items[0].end, Some(5));
        assert!(carried.preface.contains("…（已截断）"));
    }
}
