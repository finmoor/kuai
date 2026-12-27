//! 会话里写过、提到的文件和网址（手机会话顶栏的「文件和网址」，kuaid 的 `session.mentions`）：
//! 对话条目里改过的文件（写入、修改）、回复和计划里写的路径和网址；认不出程序对话的终端从画面上的字里
//! 认（[`from_text`]）。这里只认字，路径在不在、指到哪由 kuaid 在主机上核对、去重（见
//! [`Mentions`]）。

use serde::{Deserialize, Serialize};

use crate::agent::{Body, EditOp, Item};
use crate::link_rule::Rules;
use crate::md_link;
use crate::term_link::Target;

/// 列表里最多这么多个文件
pub const FILES_MAX: usize = 50;
/// 列表里最多这么多个网址
pub const URLS_MAX: usize = 20;

/// 怎么出现的。同一个文件出现了几次取最强的：写入 > 修改 > 提到。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Act {
    /// 回复里提到
    #[default]
    Mention,
    /// 改了
    Edit,
    /// 新建（写入）
    Write,
}

/// 认出来的一处：路径是写法原样（可能是相对的），网址是整个。`at` 是那一条的时刻（1970 年以来的毫秒
/// 数，不知道是 0）。
#[derive(Debug, Clone, PartialEq)]
pub struct Raw {
    pub target: Target,
    pub act: Act,
    pub at: u64,
}

/// `session.mentions` 的参数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MentionsAsk {
    /// 会话的编号（终端、对话都行）
    pub id: String,
}

/// `session.mentions` 的结果：都是主机上确实在的，新的在前。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Mentions {
    #[serde(default)]
    pub files: Vec<MentionFile>,
    #[serde(default)]
    pub urls: Vec<MentionUrl>,
}

/// 一个文件。读它用 `fs.read`（`confine`）：`root` 是读取范围（所在仓库的根，不在仓库中的是所在目录），
/// `path` 相对它、`/` 分隔。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MentionFile {
    pub root: String,
    pub path: String,
    /// 主机上的绝对路径（显示、复制用）
    pub full: String,
    pub act: Act,
    /// 最后一次出现的时刻（1970 年以来的毫秒数）；不知道的用文件的修改时间
    pub at: u64,
    pub size: u64,
}

/// 一个网址。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MentionUrl {
    pub url: String,
    /// 最后一次出现的时刻；不知道是 0
    #[serde(default)]
    pub at: u64,
}

fn path_raw(path: &str, act: Act, at: u64) -> Raw {
    Raw {
        target: Target::Path {
            path: path.to_string(),
            line: None,
            col: None,
        },
        act,
        at,
    }
}

/// 一段 Markdown（回复、计划）里的路径和网址：行内代码、正文里的路径，自己写的链接，正文里的网址。
fn from_markdown(text: &str, at: u64, out: &mut Vec<Raw>) {
    let mention = |target: Target| Raw {
        target,
        act: Act::Mention,
        at,
    };
    out.extend(
        md_link::scan(text, Rules::none())
            .into_iter()
            .map(|spot| mention(spot.target)),
    );
    out.extend(md_link::link_targets(text).into_iter().map(mention));
    out.extend(
        md_link::urls(text)
            .into_iter()
            .map(|url| mention(Target::Url(url))),
    );
}

/// 对话条目里的，按先后（旧的在前）：改过的文件、回复和计划里写的路径和网址。删掉的文件不算；读过的、
/// 用户自己说的不算。
pub fn from_items(items: &[Item]) -> Vec<Raw> {
    let mut out = Vec::new();
    for item in items {
        let at = item.end.unwrap_or(item.at);
        match &item.body {
            Body::Edit { files, .. } => {
                for file in files {
                    match file.op {
                        EditOp::Delete => {}
                        EditOp::Add => out.push(path_raw(&file.path, Act::Write, at)),
                        EditOp::Move if !file.to.is_empty() => {
                            out.push(path_raw(&file.to, Act::Edit, at))
                        }
                        _ => out.push(path_raw(&file.path, Act::Edit, at)),
                    }
                }
            }
            Body::Assistant { text } | Body::Plan { text } => from_markdown(text, at, &mut out),
            Body::Sent { text, files } => {
                from_markdown(text, at, &mut out);
                out.extend(
                    files
                        .iter()
                        .map(|file| path_raw(&file.path, Act::Mention, at)),
                );
            }
            _ => {}
        }
    }
    out
}

/// 终端画面上的字（认不出程序对话的终端）里的路径和网址，按先后；时刻不知道。
pub fn from_text(text: &str) -> Vec<Raw> {
    text.lines()
        .flat_map(|line| md_link::scan_text(line, Rules::none()))
        .map(|spot| Raw {
            target: spot.target,
            act: Act::Mention,
            at: 0,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{FileEdit, ItemStatus};

    fn item(at: u64, body: Body) -> Item {
        Item {
            id: format!("i{at}"),
            turn: 1,
            at,
            end: None,
            status: ItemStatus::Done,
            body,
        }
    }

    fn shown(raws: &[Raw]) -> Vec<(String, Act, u64)> {
        raws.iter()
            .map(|raw| {
                let text = match &raw.target {
                    Target::Url(url) => url.clone(),
                    Target::Path { path, .. } => path.clone(),
                    Target::Rule { text, .. } => text.clone(),
                };
                (text, raw.act, raw.at)
            })
            .collect()
    }

    #[test]
    fn 改过的文件_回复里的路径和网址() {
        let items =
            vec![
            item(1, Body::User {
                text: "看 a/user.md".into(),
                images: Vec::new(),
            }),
            item(2, Body::Edit {
                files: vec![
                    FileEdit::new("/w/docs/new.html", EditOp::Add, Vec::new()),
                    FileEdit::new("/w/src/old.rs", EditOp::Update, Vec::new()),
                    FileEdit::new("/w/gone.txt", EditOp::Delete, Vec::new()),
                ],
                output: String::new(),
            }),
            item(3, Body::Assistant {
                text: "原型：`docs/new.html`，截图 shots/a.png，见 [说明](docs/spec.md#L3) 和 \
                       http://localhost:5173/x。\n\n```sh\ncat ignored/in-fence.rs\n```"
                    .into(),
            }),
        ];
        assert_eq!(
            shown(&from_items(&items)),
            vec![
                ("/w/docs/new.html".into(), Act::Write, 2),
                ("/w/src/old.rs".into(), Act::Edit, 2),
                ("docs/new.html".into(), Act::Mention, 3),
                ("shots/a.png".into(), Act::Mention, 3),
                ("docs/spec.md".into(), Act::Mention, 3),
                ("http://localhost:5173/x".into(), Act::Mention, 3),
            ]
        );
    }

    #[test]
    fn 自己写的链接_图片_带标题的() {
        let targets = md_link::link_targets(
            "![图](shots/a.png) 和 [文档](<docs/a b.md> \"说明\")、[外](https://x.dev/y)。\
             `[不算](x.md)`",
        );
        assert_eq!(
            targets,
            vec![
                Target::Path {
                    path: "shots/a.png".into(),
                    line: None,
                    col: None
                },
                Target::Path {
                    path: "docs/a b.md".into(),
                    line: None,
                    col: None
                },
                Target::Url("https://x.dev/y".into()),
            ]
        );
    }

    #[test]
    fn 终端画面上的字() {
        let raws = from_text("Wrote docs/a.html\n  see https://x.dev/a (ok)\n");
        assert_eq!(
            shown(&raws),
            vec![
                ("docs/a.html".into(), Act::Mention, 0),
                ("https://x.dev/a".into(), Act::Mention, 0),
            ]
        );
    }
}
