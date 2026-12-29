//! 输入框里打 `/`、`$`、`@` 弹的候选：光标前面那个词是 `/`（只在最前面）、`$`、`@` 开头的，列命令、技能、
//! 文件。插件的接在后面：`/` 里是它的命令，`@` 里一种候选一段（提交、分支）。

use fr_core::agent::Command;
use fr_core::i18n::{tr, trc};
use fr_core::plugins::Mentions;

/// 一段最多列这么多
pub const MOST: usize = 50;
/// 会话、插件也给了候选时，文件和它们的一种各列这么多：别把后面的挤到看不见
const FILES_SHARED: usize = 8;
pub const MENTIONS_EACH: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum TokenKind {
    Command,
    Skill,
    File,
}

/// 光标前面那个词。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Token {
    pub kind: TokenKind,
    /// 从第几个字起（UTF-16 的个数，同界面里数的）
    pub start: u32,
    /// 记号后面的字
    pub query: String,
}

/// 一条候选。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct TokenItem {
    /// 换进输入框的字，不带后面的空格
    pub insert: String,
    pub label: String,
    pub detail: String,
    /// 行尾的小字：哪个插件的
    pub trail: String,
    /// `label` 是普通的字，不是代码
    pub plain: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct TokenSection {
    pub title: String,
    /// 插件给的：哪个插件、图标（SVG）；别的都是空的
    pub plugin: String,
    pub icon: String,
    /// 标题右边写是哪个插件的；随 Kuai 提供的不写
    pub by: String,
    pub items: Vec<TokenItem>,
}

/// `before`：光标前面的字。中文输入法打出来的全角 `＠`、`／` 一样认。
pub fn token(before: &str) -> Option<Token> {
    let start = before.rfind([' ', '\n', '\t']).map_or(0, |at| at + 1);
    let word = &before[start..];
    let mark = word.chars().next()?;
    let kind = match mark {
        '/' | '／' if start == 0 => TokenKind::Command,
        '$' => TokenKind::Skill,
        '@' | '＠' => TokenKind::File,
        _ => return None,
    };
    Some(Token {
        kind,
        start: before[..start].encode_utf16().count() as u32,
        query: word[mark.len_utf8()..].to_string(),
    })
}

/// 程序自己的命令或技能 `own` 里名字对得上的，开头对上的在前；命令下面接主机 `host` 上插件的（`plugins`）。
pub fn commands(host: &str, token: &Token, own: &[Command], plugins: bool) -> Vec<TokenSection> {
    let skill = token.kind == TokenKind::Skill;
    let query = token.query.to_lowercase();
    let mut found: Vec<(bool, &Command)> = (own.iter())
        .filter(|command| command.skill == skill)
        .filter_map(|command| Some((command.name.to_lowercase().find(&query)? > 0, command)))
        .collect();
    found.sort_by_key(|(later, _)| *later);
    let sigil = if skill { '$' } else { '/' };
    let mut sections = vec![TokenSection {
        title: match skill {
            true => tr("技能").to_string(),
            false => trc("候选", "命令").to_string(),
        },
        items: (found.into_iter().take(MOST))
            .map(|(_, command)| TokenItem {
                insert: format!("{sigil}{}", command.name),
                label: format!("{sigil}{}", command.name),
                detail: command.detail.clone(),
                ..TokenItem::default()
            })
            .collect(),
        ..TokenSection::default()
    }];
    if plugins && !skill {
        let plugged = fr_core::offers::slashes(host, &token.query, own);
        let (own, others): (Vec<_>, Vec<_>) =
            plugged.into_iter().partition(|one| one.offer.builtin);
        for (title, found) in [("Kuai", own), (trc("候选", "插件"), others)] {
            sections.push(TokenSection {
                title: title.to_string(),
                items: (found.into_iter())
                    .map(|one| TokenItem {
                        insert: format!("/{}", one.name),
                        label: format!("/{}", one.name),
                        detail: one.offer.shown().to_string(),
                        trail: one.offer.by().to_string(),
                        plain: false,
                    })
                    .collect(),
                ..TokenSection::default()
            });
        }
    }
    sections.retain(|section| !section.items.is_empty());
    sections
}

/// 找到的文件 `paths`，下面接插件给的候选。
pub fn files(paths: &[String], mentioned: &[TokenSection]) -> Vec<TokenSection> {
    let most = if mentioned.is_empty() {
        MOST
    } else {
        FILES_SHARED
    };
    let own = TokenSection {
        title: tr("文件").to_string(),
        items: (paths.iter().take(most))
            .map(|path| TokenItem {
                insert: format!("@{path}"),
                label: path.clone(),
                ..TokenItem::default()
            })
            .collect(),
        ..TokenSection::default()
    };
    (std::iter::once(own).chain(mentioned.iter().cloned()))
        .filter(|section| !section.items.is_empty())
        .collect()
}

/// 主机 `host` 给的候选，一种一段：各主机的会话在前，后面是插件给的。
pub fn mentions(host: &str, mut found: Mentions) -> Vec<TokenSection> {
    let (sessions, others): (Vec<_>, Vec<_>) =
        (found.items.into_iter()).partition(|item| item.mention == fr_core::mail::MENTION);
    found.items = others;
    let sessions = TokenSection {
        title: trc("候选", "会话").to_string(),
        items: (sessions.into_iter())
            .map(|item| TokenItem {
                insert: item.text,
                label: item.label,
                detail: item.detail,
                ..TokenItem::default()
            })
            .collect(),
        ..TokenSection::default()
    };
    let plugged = (found.sections(host).into_iter()).map(|(kind, items)| TokenSection {
        title: kind.shown().to_string(),
        plugin: kind.plugin.clone(),
        icon: kind.icon.clone(),
        by: kind.by().to_string(),
        items: (items.into_iter())
            .map(|item| TokenItem {
                insert: item.text,
                label: item.label,
                detail: item.detail,
                trail: String::new(),
                plain: true,
            })
            .collect(),
    });
    (std::iter::once(sessions).chain(plugged))
        .filter(|section| !section.items.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 光标前面那个词() {
        let at = |before: &str| {
            token(before).map(|token| (token.kind, token.start, token.query.to_string()))
        };
        let is = |kind, start, query: &str| Some((kind, start, query.to_string()));
        assert_eq!(at("/com"), is(TokenKind::Command, 0, "com"));
        assert_eq!(at("看看 @src/a"), is(TokenKind::File, 3, "src/a"));
        // 位置照界面的数法：一个表情占两个
        assert_eq!(at("😀\n$审"), is(TokenKind::Skill, 3, "审"));
        assert_eq!(at("看 ＠src"), is(TokenKind::File, 2, "src"));
        assert_eq!(at("／com"), is(TokenKind::Command, 0, "com"));
        for before in ["", "看 /com", "a@b", "@a ", "普通"] {
            assert_eq!(at(before), None, "{before}");
        }
    }

    #[test]
    fn 命令和技能分开列_开头对上的在前() {
        let command = |name: &str, skill: bool| Command {
            name: name.into(),
            skill,
            ..Command::default()
        };
        let own = [
            command("compact", false),
            command("model", false),
            command("mock", true),
            command("Mobile", true),
        ];
        let list = |before: &str| -> Vec<String> {
            let sections = commands("没有的主机", &token(before).unwrap(), &own, true);
            let items = sections.into_iter().flat_map(|section| section.items);
            items.map(|item| item.insert).collect()
        };
        let titles = |before: &str| commands("没有的主机", &token(before).unwrap(), &own, true);
        let _en = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::En));
        assert_eq!(titles("/m")[0].title, "Commands");
        assert_eq!(titles("$m")[0].title, "Skills");
        assert_eq!(list("/m"), ["/model", "/compact"]);
        assert_eq!(list("$mo"), ["$mock", "$Mobile"]);
        assert!(list("/没有").is_empty());
    }

    /// 随 Kuai 提供的单列一段，不写是哪个插件。
    #[test]
    fn 插件的命令_随_kuai_提供的在前() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let slash = |plugin: &str, slash: &str, builtin: bool| fr_core::offers::Offer {
            plugin: plugin.into(),
            id: slash.into(),
            name: slash.into(),
            builtin,
            what: fr_core::offers::What::Command {
                wheres: vec!["input".into()],
                slash: slash.into(),
            },
            ..Default::default()
        };
        fr_core::program::hosted(
            "候选的主机",
            &fr_core::program::Hosted {
                offers: vec![slash("todo", "todo", false), slash("prompts", "tpl", true)],
                ..Default::default()
            },
        );
        let sections = commands("候选的主机", &token("/t").unwrap(), &[], true);
        let shown: Vec<_> = (sections.iter())
            .map(|one| (one.title.as_str(), &one.items[0]))
            .map(|(title, item)| (title, item.insert.as_str(), item.trail.as_str()))
            .collect();
        assert_eq!(shown, [("Kuai", "/tpl", ""), ("插件", "/todo", "todo")]);
    }

    #[test]
    fn 插件也给了候选时文件少列些() {
        let paths: Vec<String> = (0..60).map(|n| format!("a{n}")).collect();
        assert_eq!(files(&paths, &[])[0].items.len(), MOST);
        let mentioned = [TokenSection {
            title: "提交".into(),
            items: vec![TokenItem::default()],
            ..TokenSection::default()
        }];
        let sections = files(&paths, &mentioned);
        assert_eq!((sections.len(), sections[0].items.len()), (2, FILES_SHARED));
        assert_eq!(files(&[], &mentioned).len(), 1);
    }
}
