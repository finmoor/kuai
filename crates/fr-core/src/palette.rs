//! 命令面板（Ctrl+P）的搜索：输入拆成几段、每段都要出现，按组排好、每组先列几个。电脑版和网页共用；
//! 每组列什么、选中以后做什么由界面定。

use serde::{Deserialize, Serialize};

use crate::i18n::tr;

/// 面板里的一组。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Group {
    Repos,
    Commands,
    Refs,
    Files,
}

impl Group {
    pub fn title(self) -> &'static str {
        match self {
            Group::Repos => tr("仓库"),
            Group::Commands => tr("命令"),
            Group::Refs => tr("分支和标签"),
            Group::Files => tr("文件"),
        }
    }
}

/// 一组里先列几个
pub const GROUP_SHOWN: usize = 5;
/// 展开、或者只看这一组时最多列几个
pub const GROUP_MAX: usize = 60;
/// 最多列这么多个文件：再多筛起来慢，也翻不过来
pub const FILES_MAX: usize = 100_000;

/// 输入的字拆成几段（小写），每段都要出现。
pub fn tokens(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .map(|part| part.to_lowercase())
        .collect()
}

/// 这句话里是不是每段都有；有的话给个分，小的排前面：名字开头就对上的最前，其次是出现得早的。
pub fn score(text: &str, tokens: &[String]) -> Option<usize> {
    let lower = text.to_lowercase();
    let mut total = 0;
    for token in tokens {
        total += lower.find(token.as_str())?;
    }
    Some(total)
}

/// 输入框里的字拆成范围和要找的字：`>` 只看命令，`@` 只看分支和标签，`/` 只看文件。`picked` 是点上面的
/// 范围选的：输入框里有符号的以符号为准。
pub fn parse(raw: &str, picked: Option<Group>) -> (Option<Group>, String) {
    let trimmed = raw.trim_start();
    let mut chars = trimmed.chars();
    let scope = match chars.next() {
        Some('>') | Some('＞') => Some(Group::Commands),
        Some('@') => Some(Group::Refs),
        Some('/') => Some(Group::Files),
        _ => return (picked, trimmed.trim().to_string()),
    };
    (scope, chars.as_str().trim().to_string())
}

/// 排命令用的：名字、分组名、现在用不了、在「最近用过」里排第几（没用过是 None）、没输入字时不列（各项设置，用过的除外）。
#[derive(Default)]
pub struct CommandKey<'a> {
    pub name: &'a str,
    pub group: &'a str,
    pub off: bool,
    pub recent: Option<usize>,
    pub quiet: bool,
}

/// 对得上的命令（下标）。能用的在前；没输入字时最近用过的在前；名字里对上的排在只有分组名对上的前面，
/// 再按对得多准排。
pub fn rank_commands(commands: &[CommandKey], tokens: &[String]) -> Vec<usize> {
    let mut found: Vec<(usize, usize)> = (commands.iter().enumerate())
        .filter(|(_, command)| !command.quiet || !tokens.is_empty() || command.recent.is_some())
        .filter_map(|(ix, command)| {
            let text = format!("{} {}", command.name, command.group);
            Some((ix, score(&text, tokens)?))
        })
        .collect();
    found.sort_by_key(|(ix, rank)| {
        let command = &commands[*ix];
        (
            command.off,
            command.recent.unwrap_or(usize::MAX),
            score(command.name, tokens).is_none(),
            *rank,
            *ix,
        )
    });
    found.into_iter().map(|(ix, _)| ix).collect()
}

/// 对得上的分支、标签（下标）：按对得多准排，同分的保持原来的先后（当前分支、本地、远程、标签）。
pub fn rank_refs<S: AsRef<str>>(names: &[S], tokens: &[String]) -> Vec<usize> {
    let mut found: Vec<(usize, usize)> = (names.iter().enumerate())
        .filter_map(|(ix, name)| Some((ix, score(name.as_ref(), tokens)?)))
        .collect();
    found.sort_by_key(|(_, rank)| *rank);
    found.into_iter().map(|(ix, _)| ix).collect()
}

/// 对得上的文件（下标）：文件名里有的排在前面，其次是路径里有的；最多列 [`GROUP_MAX`] 的四倍。
pub fn rank_files<S: AsRef<str>>(paths: &[S], tokens: &[String]) -> Vec<usize> {
    let mut found: Vec<(usize, (bool, usize))> = (paths.iter().enumerate())
        .filter_map(|(ix, path)| {
            let path = path.as_ref();
            let rank = score(path, tokens)?;
            let name = path.rsplit('/').next().unwrap_or(path);
            Some((ix, (score(name, tokens).is_none(), rank)))
        })
        .collect();
    found.sort_by_key(|(_, rank)| *rank);
    found
        .into_iter()
        .take(GROUP_MAX * 4)
        .map(|(ix, _)| ix)
        .collect()
}

/// 对得上的（下标），保持原来的先后（仓库：刚关掉的、开着的、其余的）。`texts` 是拿来找的字。
pub fn filter<S: AsRef<str>>(texts: &[S], tokens: &[String]) -> Vec<usize> {
    (texts.iter().enumerate())
        .filter(|(_, text)| score(text.as_ref(), tokens).is_some())
        .map(|(ix, _)| ix)
        .collect()
}

/// 画出来的一行。
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "line", rename_all = "lowercase")]
pub enum Line<T> {
    /// 组的标题：这组对得上几个
    Header { group: Group, total: usize },
    /// 能选的一项
    Item { group: Group, item: T },
    /// 「另有 N 项」：点了展开这一组
    More { group: Group, more: usize },
}

/// 现在该画的行：仓库、命令、分支和标签、文件四组，`found` 给出一组对得上的（按先后）。分支、文件两组只在
/// 输入了字（`typed`）或者只看这一组时列。每组先列 [`GROUP_SHOWN`] 个，只看这一组或者点过「另有 N 项」
/// （`expanded`）的列到 [`GROUP_MAX`] 个。
pub fn layout<T>(
    scope: Option<Group>,
    typed: bool,
    expanded: &[Group],
    mut found: impl FnMut(Group) -> Vec<T>,
) -> Vec<Line<T>> {
    let mut lines = Vec::new();
    for group in [Group::Repos, Group::Commands, Group::Refs, Group::Files] {
        if scope.is_some_and(|only| only != group) {
            continue;
        }
        if matches!(group, Group::Refs | Group::Files) && !typed && scope != Some(group) {
            continue;
        }
        let items = found(group);
        if items.is_empty() {
            continue;
        }
        let limit = match scope == Some(group) || expanded.contains(&group) {
            true => GROUP_MAX,
            false => GROUP_SHOWN,
        };
        let total = items.len();
        lines.push(Line::Header { group, total });
        lines.extend((items.into_iter().take(limit)).map(|item| Line::Item { group, item }));
        if total > limit && limit < GROUP_MAX {
            lines.push(Line::More {
                group,
                more: total - limit,
            });
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 开头的符号定范围() {
        assert_eq!(
            parse(">  fetch", None),
            (Some(Group::Commands), "fetch".into())
        );
        assert_eq!(parse("@main", None), (Some(Group::Refs), "main".into()));
        assert_eq!(
            parse("/src/a.rs", None),
            (Some(Group::Files), "src/a.rs".into())
        );
        assert_eq!(parse(" kuai ", None), (None, "kuai".into()));
        // 点了范围、输入框里没有符号：照点的；有符号的以符号为准
        assert_eq!(
            parse("x", Some(Group::Repos)),
            (Some(Group::Repos), "x".into())
        );
        assert_eq!(
            parse("@x", Some(Group::Repos)),
            (Some(Group::Refs), "x".into())
        );
        assert_eq!(parse("", None), (None, String::new()));
    }

    #[test]
    fn 每一段都要出现() {
        let t = tokens("Login  UI");
        assert_eq!(t, ["login", "ui"]);
        assert!(score("feature/login-ui", &t).is_some());
        assert!(score("feature/login", &t).is_none());
        // 没输入字：都算匹配
        assert_eq!(score("anything", &[]), Some(0));
        // 出现得早的分小
        let one = tokens("main");
        assert!(score("main", &one) < score("origin/main", &one));
    }

    #[test]
    fn 命令_能用的和最近用过的在前() {
        let key = |name, off, recent| CommandKey {
            name,
            group: "Git",
            off,
            recent,
            quiet: false,
        };
        let commands = [
            key("获取", false, None),
            key("推送", true, None),
            key("拉取", false, Some(0)),
            key("推送标签", false, None),
        ];
        assert_eq!(rank_commands(&commands, &[]), [2, 0, 3, 1]);
        // 只有分组名对上的排在名字对上的后面
        assert_eq!(rank_commands(&commands, &tokens("推送")), [3, 1]);
        assert_eq!(rank_commands(&commands, &tokens("git")), [2, 0, 3, 1]);
    }

    #[test]
    fn 文件名里有的在前() {
        let paths = ["src/main/app.rs", "main.rs", "docs/readme.md"];
        assert_eq!(rank_files(&paths, &tokens("main")), [1, 0]);
    }

    #[test]
    fn 分支文件两组输入了字才列_每组先列几个() {
        let many = |group: Group| -> Vec<usize> {
            match group {
                Group::Commands => (0..8).collect(),
                _ => vec![0],
            }
        };
        let groups = |lines: &[Line<usize>]| -> Vec<Group> {
            (lines.iter())
                .filter_map(|line| match line {
                    Line::Header { group, .. } => Some(*group),
                    _ => None,
                })
                .collect()
        };
        let quiet = layout(None, false, &[], many);
        assert_eq!(groups(&quiet), [Group::Repos, Group::Commands]);
        assert!(quiet.contains(&Line::More {
            group: Group::Commands,
            more: 3
        }));
        let typed = layout(None, true, &[], many);
        assert_eq!(groups(&typed).len(), 4);
        let only = layout(Some(Group::Files), false, &[], many);
        assert_eq!(groups(&only), [Group::Files]);
        // 展开了：列全、没有「另有」
        let open = layout(None, false, &[Group::Commands], many);
        assert!(!open.iter().any(|line| matches!(line, Line::More { .. })));
    }
}
