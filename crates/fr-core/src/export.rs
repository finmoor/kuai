//! 导出对话：把一段对话的条目写成一个文件。Markdown 是 Kuai 自己写的；别的格式由插件做（清单的
//! `[[export]]`，`export.render`）。
//!
//! Markdown 的样子：开头是标题和几行说明，之后照先后一段段写。用户的话、回复照原文；命令是代码块连
//! 输出（长的只留头尾）；改文件写路径和对比；别的工具一行一个；思考折起来。

use serde::{Deserialize, Serialize};

use crate::agent::{Body, EditOp, Item, TodoState, ToolClass, TurnEnd};
use crate::i18n::tr;
use crate::tf;

/// 导出一个会话（`id` 是终端的编号，`format` 是 [`Format::id`]，空着是 Markdown）。回 [`Exported`]。
pub const METHOD: &str = "chat.export";
/// 能导出成哪些格式（回 `{ "formats": [Format] }`）。
pub const FORMATS: &str = "chat.formats";
/// 内置的那一种
pub const MARKDOWN: &str = "markdown";

/// 命令、工具的输出最多写这么多行（多的留头尾）
const OUTPUT_LINES: usize = 40;

/// 一种导出的格式。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Format {
    /// `markdown`，插件做的是 `插件名/编号`
    pub id: String,
    pub name: String,
    /// 文件的扩展名（不带点）
    pub extension: String,
}

impl Format {
    /// 内置的那一种。
    pub fn markdown() -> Format {
        Format {
            id: MARKDOWN.to_string(),
            name: "Markdown".to_string(),
            extension: "md".to_string(),
        }
    }

    /// 选格式时写的：「Markdown（.md）」，插件做的后面写是哪个插件。
    pub fn label(&self) -> String {
        let name = tf!(
            "{name}（.{extension}）",
            name = self.name,
            extension = self.extension
        );
        match self.id.split_once('/') {
            Some((plugin, _)) => format!("{name} · {plugin}"),
            None => name,
        }
    }
}

/// 会话的对话能导出：连着对话的（`talk`），休眠了而程序存的对话读得出的。
pub fn exportable(talk: bool, slept: Option<&crate::protocol::TermSlept>) -> bool {
    talk || slept.is_some_and(|slept| slept.talk().is_some())
}

/// 导出的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exported {
    /// 建议的文件名
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub text: String,
}

/// 开头那几行说明用的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meta {
    pub title: String,
    /// 程序的名字
    #[serde(default)]
    pub program: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub host: String,
    /// 导出的时刻，写好的（`2026-12-22 10:30`）
    #[serde(default)]
    pub when: String,
}

/// 建议的文件名：标题里不能当文件名的字换掉，太长的截短。
pub fn file_name(title: &str, extension: &str) -> String {
    let mut name: String = (title.trim().chars())
        .map(|ch| match ch {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            ch if ch.is_control() => ' ',
            ch => ch,
        })
        .take(60)
        .collect();
    name = name.trim().trim_matches('.').to_string();
    if name.is_empty() {
        name = "chat".to_string();
    }
    format!("{name}.{extension}")
}

/// 换了格式：文件名的扩展名跟着换（`old` 换成 `new`）。扩展名自己改过的不动。
pub fn with_extension(name: &str, old: &str, new: &str) -> String {
    match name.strip_suffix(&format!(".{old}")) {
        Some(stem) => format!("{stem}.{new}"),
        None => name.to_string(),
    }
}

/// 长的输出留头尾。
fn clip(text: &str) -> String {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    if lines.len() <= OUTPUT_LINES {
        return lines.join("\n");
    }
    let (head, tail) = (OUTPUT_LINES * 3 / 4, OUTPUT_LINES / 4);
    let cut = lines.len() - head - tail;
    let mut out = lines[..head].join("\n");
    out.push_str(&format!(
        "\n… ({})\n",
        tf!("省略 {n} 行", n = cut.to_string())
    ));
    out.push_str(&lines[lines.len() - tail..].join("\n"));
    out
}

/// 一段代码块：围栏比里面最长的一串反引号多一个。
fn fenced(lang: &str, text: &str) -> String {
    let longest = (text.split(|ch| ch != '`'))
        .map(str::len)
        .max()
        .unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}{lang}\n{}\n{fence}", text.trim_end_matches('\n'))
}

/// 行内的代码。
fn code(text: &str) -> String {
    match text.contains('`') {
        true => format!("`` {text} ``"),
        false => format!("`{text}`"),
    }
}

/// 一个工具调用写成一行。
fn tool_line(class: ToolClass, name: &str, target: &str, detail: &str) -> String {
    let what = match class {
        ToolClass::Read => tr("读取"),
        ToolClass::List => tr("列出"),
        ToolClass::Search => tr("搜索"),
        ToolClass::Web => tr("搜索网页"),
        ToolClass::Fetch => tr("打开网页"),
        ToolClass::Agent => tr("子任务"),
        ToolClass::Mcp | ToolClass::Other => name,
    };
    let mut line = format!("- {what}");
    if !target.is_empty() {
        line.push(' ');
        line.push_str(&code(target.lines().next().unwrap_or_default()));
    }
    if !detail.is_empty() {
        line.push_str(&format!(
            "（{}）",
            detail.lines().next().unwrap_or_default()
        ));
    }
    line
}

/// 一段对话写成 Markdown。
pub fn markdown(items: &[Item], meta: &Meta) -> String {
    let mut out = format!("# {}\n\n", meta.title.trim());
    let mut facts: Vec<String> = Vec::new();
    let program = match (meta.program.is_empty(), meta.model.is_empty()) {
        (false, false) => format!("{} · {}", meta.program, meta.model),
        (false, true) => meta.program.clone(),
        _ => String::new(),
    };
    for (label, value) in [
        (tr("程序"), program.as_str()),
        (tr("目录"), meta.cwd.as_str()),
        (tr("主机"), meta.host.as_str()),
        (tr("导出时间"), meta.when.as_str()),
    ] {
        if !value.is_empty() {
            facts.push(format!("- {label}{}{value}", tr("：")));
        }
    }
    if !facts.is_empty() {
        out.push_str(&facts.join("\n"));
        out.push_str("\n\n");
    }
    let them = match meta.program.is_empty() {
        true => tr("回复").to_string(),
        false => meta.program.clone(),
    };
    // 现在在谁的一节里：用户、程序
    let mut speaker: Option<bool> = None;
    // 上一块是一行一个的工具：接着的工具不空行
    let mut listing = false;
    let mut push = |out: &mut String, user: bool, block: &str, list: bool| {
        if block.trim().is_empty() {
            return;
        }
        if speaker != Some(user) {
            speaker = Some(user);
            listing = false;
            let name = match user {
                true => tr("你"),
                false => them.as_str(),
            };
            out.push_str(&format!("## {name}\n\n"));
        }
        if list && listing {
            // 去掉上一块后面空的那一行，接在列表后面
            out.truncate(out.trim_end_matches('\n').len());
            out.push('\n');
        }
        out.push_str(block.trim_end());
        out.push_str("\n\n");
        listing = list;
    };
    for item in items {
        match &item.body {
            Body::User { text, .. } if let Some(mail) = crate::mail::read(text) => {
                let from = [mail.number.as_str(), &mail.name, &mail.host];
                let from: Vec<&str> = from.into_iter().filter(|part| !part.is_empty()).collect();
                let block = format!(
                    "*{}*\n\n{}",
                    tf!("来自会话 {from}", from = from.join(" · ")),
                    mail.text
                );
                push(&mut out, true, &block, false);
            }
            Body::User { text, images } => {
                let mut block = text.trim().to_string();
                if !images.is_empty() {
                    let note = tf!("（图片 {n} 张）", n = images.len().to_string());
                    block = match block.is_empty() {
                        true => note,
                        false => format!("{block}\n\n{note}"),
                    };
                }
                push(&mut out, true, &block, false);
            }
            Body::Assistant { text } => push(&mut out, false, text, false),
            Body::Reasoning { text, .. } if !text.trim().is_empty() => {
                let block = format!(
                    "<details><summary>{}</summary>\n\n{}\n\n</details>",
                    tr("思考"),
                    text.trim()
                );
                push(&mut out, false, &block, false);
            }
            Body::Command {
                command,
                output,
                exit,
                ..
            } => {
                let mut text = format!("$ {}", command.trim_end());
                let shown = clip(output);
                if !shown.is_empty() {
                    text.push('\n');
                    text.push_str(&shown);
                }
                let mut block = fenced("console", &text);
                if let Some(code) = exit.filter(|code| *code != 0) {
                    block.push_str(&format!(
                        "\n\n{}",
                        tf!("退出码 {code}", code = code.to_string())
                    ));
                }
                push(&mut out, false, &block, false);
            }
            Body::Edit { files, output } => {
                let mut block = String::new();
                for file in files {
                    let what = match file.op {
                        EditOp::Add => tr("新建"),
                        EditOp::Delete => tr("删除"),
                        EditOp::Move => tr("移动"),
                        _ => tr("修改"),
                    };
                    let mut line = format!("**{what}** {}", code(&file.path));
                    if !file.to.is_empty() {
                        line.push_str(&format!(" → {}", code(&file.to)));
                    }
                    if file.added + file.removed > 0 {
                        line.push_str(&format!("（+{} −{}）", file.added, file.removed));
                    }
                    block.push_str(&line);
                    block.push_str("\n\n");
                    let diff: Vec<String> = (file.hunks.iter())
                        .map(|hunk| hunk.lines.join("\n"))
                        .collect();
                    let diff = clip(&diff.join("\n⋯\n"));
                    if !diff.trim().is_empty() {
                        block.push_str(&fenced("diff", &diff));
                        block.push_str("\n\n");
                    }
                }
                if !output.trim().is_empty() {
                    block.push_str(&fenced("", &clip(output)));
                }
                push(&mut out, false, &block, false);
            }
            Body::Tool {
                class,
                name,
                target,
                detail,
                sub,
                ..
            } => {
                let mut block = tool_line(*class, name, target, detail);
                // 子任务做的各步缩进着列在下面
                for step in sub.iter().flat_map(|sub| sub.steps.iter()) {
                    let line = match &step.body {
                        Body::Tool {
                            class,
                            name,
                            target,
                            detail,
                            ..
                        } => tool_line(*class, name, target, detail),
                        Body::Command { command, .. } => {
                            format!("- {}", code(command.lines().next().unwrap_or_default()))
                        }
                        Body::Edit { files, .. } => {
                            let paths: Vec<String> =
                                files.iter().map(|file| code(&file.path)).collect();
                            format!("- {} {}", tr("修改"), paths.join(tr("、")))
                        }
                        _ => continue,
                    };
                    block.push_str(&format!("\n  {line}"));
                }
                push(&mut out, false, &block, true);
            }
            Body::Todo { todos } => {
                let lines: Vec<String> = (todos.iter())
                    .map(|todo| match todo.state {
                        TodoState::Done => format!("- [x] {}", todo.text),
                        TodoState::Skipped => format!("- [ ] ~~{}~~", todo.text),
                        TodoState::Failed => {
                            format!("- [ ] {}（{}）", todo.text, tr("失败"))
                        }
                        _ => format!("- [ ] {}", todo.text),
                    })
                    .collect();
                push(&mut out, false, &lines.join("\n"), false);
            }
            Body::Plan { text } => push(&mut out, false, text, false),
            Body::Noted { about, .. } => {
                let text = tf!("已写入记忆：{about}", about = about.as_str());
                push(&mut out, false, &format!("> {text}"), false);
            }
            Body::Sent { text, files } => {
                let list = files.iter().map(|file| format!("- {}", code(&file.path)));
                let list = list.collect::<Vec<_>>().join("\n");
                push(&mut out, false, format!("{text}\n\n{list}").trim(), false);
            }
            Body::Notice { .. } if !item.body.said().trim().is_empty() => {
                let text = item.body.said().trim().replace('\n', "\n> ");
                push(&mut out, false, &format!("> {text}"), false);
            }
            Body::Error { .. } => {
                let block = format!(
                    "> **{}**{}{}",
                    tr("出错"),
                    tr("："),
                    item.body.said().trim().replace('\n', "\n> ")
                );
                push(&mut out, false, &block, false);
            }
            Body::Turn { outcome, .. } => {
                if *outcome == TurnEnd::Stopped {
                    push(&mut out, false, &format!("> {}", tr("已停止")), false);
                }
            }
            _ => {}
        }
    }
    out.truncate(out.trim_end().len());
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{FileEdit, Hunk, ItemStatus};

    fn item(body: Body) -> Item {
        Item {
            id: String::new(),
            turn: 1,
            at: 0,
            end: None,
            status: ItemStatus::Done,
            body,
        }
    }

    #[test]
    fn 一段对话写成_markdown() {
        let long: Vec<String> = (1..=100).map(|n| format!("line {n}")).collect();
        let items = [
            item(Body::User {
                text: "修一下登录".into(),
                images: Vec::new(),
            }),
            item(Body::Tool {
                class: ToolClass::Read,
                name: "Read".into(),
                target: "src/login.rs".into(),
                detail: String::new(),
                input: String::new(),
                output: String::new(),
                images: Vec::new(),
                sub: None,
            }),
            item(Body::Tool {
                class: ToolClass::Search,
                name: "Grep".into(),
                target: "fn login".into(),
                detail: "src".into(),
                input: String::new(),
                output: String::new(),
                images: Vec::new(),
                sub: None,
            }),
            item(Body::Command {
                command: "cargo test".into(),
                cwd: String::new(),
                detail: String::new(),
                output: long.join("\n"),
                exit: Some(1),
                background: false,
            }),
            item(Body::Edit {
                files: vec![FileEdit::new(
                    "src/login.rs",
                    EditOp::Update,
                    vec![Hunk {
                        old_start: 1,
                        new_start: 1,
                        lines: vec!["-old".into(), "+new".into()],
                    }],
                )],
                output: String::new(),
            }),
            item(Body::Assistant {
                text: "改好了，用了 ``` 围栏。".into(),
            }),
        ];
        let meta = Meta {
            title: "修登录".into(),
            program: "Claude Code".into(),
            cwd: "/home/me/app".into(),
            ..Meta::default()
        };
        let text = markdown(&items, &meta);
        assert!(text.starts_with("# 修登录\n\n- 程序：Claude Code\n- 目录：/home/me/app\n\n## 你\n\n修一下登录\n\n## Claude Code\n\n"));
        // 连着的工具一行一个，不空行
        assert!(
            text.contains("- 读取 `src/login.rs`\n- 搜索 `fn login`（src）\n\n"),
            "{text}"
        );
        // 长输出留头尾，退出码不是 0 的写上
        assert!(
            text.contains("$ cargo test\nline 1\n") && text.contains("… (省略 60 行)\nline 91\n")
        );
        assert!(text.contains("```\n\n退出码 1\n\n"));
        assert!(text.contains("**修改** `src/login.rs`（+1 −1）\n\n```diff\n-old\n+new\n```\n"));
        assert!(text.ends_with("改好了，用了 ``` 围栏。\n"));
    }

    #[test]
    fn 文件名和围栏() {
        assert_eq!(file_name("修 a/b:c?", "md"), "修 a-b-c-.md");
        assert_eq!(file_name("  ", "md"), "chat.md");
        assert_eq!(with_extension("修登录.md", "md", "json"), "修登录.json");
        assert_eq!(with_extension("修登录.txt", "md", "json"), "修登录.txt");
        let json = Format {
            id: "export-json/json".into(),
            name: "JSON".into(),
            extension: "json".into(),
        };
        assert_eq!(json.label(), "JSON（.json） · export-json");
        assert_eq!(Format::markdown().label(), "Markdown（.md）");
        assert_eq!(fenced("", "a ``` b"), "````\na ``` b\n````");
        assert_eq!(code("a`b"), "`` a`b ``");
    }
}
