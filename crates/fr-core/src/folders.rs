//! 项目（[`crate::store::Workspace`]）里有哪些目录，怎么告诉 AI：会话开在起始目录，别的目录写进一份说明（[`note`]）。各家收到的
//! 是同一份，只有规则文件的名字不一样。设计和实测见私有文档库 `design/projects/`。
//!
//! 说明只是让它知道，不是授权：能不能改那些目录，靠各家自己的参数（kuaid 的 `mcp::launch`）。
//!
//! 各仓库的规则不开场全给：一个项目的规则文件加起来能有几百 KB。每个目录后面列着它的，写明动它的文件以前先读。这几句是拿
//! 五家、最省的模型试出来的，改了要重新试：
//!
//! - 「逐个读」：Codex 爱把几个文件并在一条命令里读，输出太长会被截断。
//! - 「压缩以后重新读」：不写的话，它以为读过了。
//! - 「套着的仓库要进去搜」：外层的仓库忽略了它们，从外面搜不到，`git status` 也看不见。
//! - 大文件写上大小：不写的话，几百 KB 也通读。

use serde::{Deserialize, Serialize};

/// 项目的目录和给 AI 的说明：[`Ask`] → [`Brief`]
pub const BRIEF: &str = "project.brief";

/// 规则文件超过多少字节让它搜着看，不通读
pub const BIG: u64 = 40 * 1024;
/// 一个目录里套着的仓库最多列几个
const NESTED: usize = 40;

/// 问哪个项目：给 `id`，或者给会话的目录 `cwd`（在哪个项目的起始目录里就是哪个）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ask {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub cwd: String,
    /// 给哪家程序看的；空着照 Claude Code 的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub program: String,
}

/// 一个项目现在的样子。不在哪个项目里的是空的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Brief {
    pub id: String,
    pub name: String,
    /// 起始目录在最前
    pub folders: Vec<Folder>,
    /// 交给 AI 的说明；没选起始目录的是空的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// 一个目录。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Folder {
    /// 绝对路径，用 `/`
    pub path: String,
    /// 界面上的名字
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub about: String,
    /// 会话开在这里
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub start: bool,
    /// 是一个 Git 仓库
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub git: bool,
    /// 不在了
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub missing: bool,
    /// 动它的文件以前要读的，从外到里
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<Rule>,
    /// 套在里面的仓库
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub nested: Vec<Folder>,
}

/// 一个规则文件。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    /// 就在这个目录里的只有文件名，别处的是绝对路径
    pub path: String,
    pub size: u64,
}

impl Rule {
    pub fn big(&self) -> bool {
        self.size > BIG
    }
}

impl Folder {
    /// 里面最大的规则文件有多大，连套着的仓库；没有的是 0。
    pub fn biggest(&self) -> u64 {
        let own = self.rules.iter().map(|rule| rule.size);
        let inner = self.nested.iter().map(Folder::biggest);
        own.chain(inner).max().unwrap_or(0)
    }

    fn line(&self, deep: bool) -> String {
        let mut kind = Vec::new();
        if self.start {
            kind.push("your working directory");
        }
        kind.push(match (self.git, deep) {
            (true, true) => "Git, nested",
            (true, false) => "Git",
            (false, _) => "not a Git repository",
        });
        let indent = if deep { "  " } else { "" };
        let mut line = format!(
            "{indent}- {} ({}): {}.",
            one_line(&self.name),
            kind.join(", "),
            self.path
        );
        if !self.about.is_empty() {
            line.push_str(&format!(
                " {}.",
                one_line(&self.about).trim_end_matches(['.', '。'])
            ));
        }
        if !self.rules.is_empty() {
            let rules = self.rules.iter().map(|rule| match rule.big() {
                true => format!(
                    "{} ({} KB: search it, do not read it in full)",
                    rule.path,
                    rule.size / 1024
                ),
                false => rule.path.clone(),
            });
            line.push_str(&format!(" Rules: {}", rules.collect::<Vec<_>>().join(", ")));
        }
        line
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 交给 AI 的说明。`folders` 里不在了的不写；只有起始目录自己、里面也没有套着仓库的，没什么好说，是空的。
pub fn note(name: &str, folders: &[Folder]) -> String {
    let here: Vec<&Folder> = folders.iter().filter(|one| !one.missing).collect();
    let nested = here.iter().any(|one| !one.nested.is_empty());
    if here.len() < 2 && !nested {
        return String::new();
    }
    let mut lines = vec![
        format!("<project name=\"{}\">", one_line(name).replace('"', "'")),
        "This project spans several folders, all of them in scope. Each Git repository has its own \
         history: run Git inside the repository you change and commit each one separately."
            .into(),
        "Before you read or change files in a folder below, first read the rule files listed for \
         it, one at a time and in the order given. After the conversation has been summarized, \
         read them again before your next change."
            .into(),
    ];
    if nested {
        lines.push(
            "Repositories marked \"nested\" are ignored by the repository around them, so searches \
             and git status from outside do not show them. Search inside each one."
                .into(),
        );
    }
    lines.push(String::new());
    for one in here {
        lines.push(one.line(false));
        lines.extend(one.nested.iter().take(NESTED).map(|inner| inner.line(true)));
        if let Some(more) = one
            .nested
            .len()
            .checked_sub(NESTED)
            .filter(|more| *more > 0)
        {
            lines.push(format!("  - and {more} more nested repositories"));
        }
    }
    lines.push("</project>".into());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(path: &str, size: u64) -> Rule {
        Rule {
            path: path.into(),
            size,
        }
    }

    fn folder(name: &str, path: &str) -> Folder {
        Folder {
            path: path.into(),
            name: name.into(),
            git: true,
            ..Folder::default()
        }
    }

    #[test]
    fn 说明的写法() {
        let folders = [
            Folder {
                start: true,
                about: "需求、设计。".into(),
                ..folder("mochi-docs", "D:/work/mochi-docs")
            },
            Folder {
                rules: vec![rule("CLAUDE.md", 900)],
                nested: vec![Folder {
                    rules: vec![
                        rule("D:/src/mochi/CLAUDE.md", 900),
                        rule("D:/src/mochi/plugins/orders/CLAUDE.md", 393_000),
                    ],
                    ..folder("orders", "D:/src/mochi/plugins/orders")
                }],
                ..folder("mochi", "D:/src/mochi")
            },
            Folder {
                git: false,
                about: "旧系统源码，\n只作参考".into(),
                ..folder("legacy", "D:/old/legacy")
            },
            Folder {
                missing: true,
                ..folder("gone", "D:/src/gone")
            },
        ];
        let text = note("Mo\"chi", &folders);
        let (head, list) = text.split_once("\n\n").unwrap();
        assert!(head.starts_with("<project name=\"Mo'chi\">\nThis project spans"));
        assert!(head.contains("one at a time and in the order given"));
        assert!(head.contains("marked \"nested\""));
        assert_eq!(
            list,
            "- mochi-docs (your working directory, Git): D:/work/mochi-docs. 需求、设计.\n\
             - mochi (Git): D:/src/mochi. Rules: CLAUDE.md\n\
             \x20 - orders (Git, nested): D:/src/mochi/plugins/orders. Rules: D:/src/mochi/CLAUDE.md, \
             D:/src/mochi/plugins/orders/CLAUDE.md (383 KB: search it, do not read it in full)\n\
             - legacy (not a Git repository): D:/old/legacy. 旧系统源码， 只作参考.\n\
             </project>"
        );
        assert_eq!(folders[1].biggest(), 393_000);
    }

    #[test]
    fn 没什么好说的是空的_套着的太多只列前面的() {
        let alone = Folder {
            start: true,
            ..folder("a", "/a")
        };
        assert_eq!(note("A", std::slice::from_ref(&alone)), "");
        let gone = Folder {
            missing: true,
            ..folder("b", "/b")
        };
        assert_eq!(note("A", &[alone.clone(), gone]), "");
        let many = Folder {
            nested: (0..43)
                .map(|n| folder(&format!("p{n}"), &format!("/a/p{n}")))
                .collect(),
            ..alone
        };
        let text = note("A", &[many]);
        assert_eq!(text.matches("(Git, nested)").count(), 40);
        assert!(text.contains("\n  - and 3 more nested repositories\n</project>"));
    }
}
