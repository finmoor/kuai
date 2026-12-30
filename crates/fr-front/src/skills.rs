//! 「管理此主机 → 技能」：主机给的 [`Shelf`] 写成界面上的字，三端共用。规则在 [`fr_core::skills`]。
//!
//! 同 MCP 页：各个改动都回整份新的 [`Shelf`]，页面拿到就整个重画，这里不记状态。

use fr_core::i18n::tr;
use fr_core::program::Program;
use fr_core::skills::{BUILTIN, Fetched, Finding, From, Market, Own, Row, Seen, Shelf};
use fr_core::tf;
use serde::Serialize;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum SkillLook {
    #[default]
    On,
    Off,
    /// 关着，可是它也读放给别家的目录
    Shared,
    /// 目录里有别人放的同名技能
    Blocked,
    /// 这台主机上没装，点不动
    Absent,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillSeat {
    pub id: String,
    pub name: String,
    pub logo: String,
    pub look: SkillLook,
    /// 开关画成开着
    pub on: bool,
    /// 名称下面的小字
    pub note: String,
    pub tip: String,
}

/// 状态旁边的按钮。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum SkillAct {
    #[default]
    None,
    /// 「确认…」：看内容，允许
    Allow,
    /// 「更新…」
    Update,
    /// 「查看更改」
    Changes,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillRow {
    pub name: String,
    pub mark: String,
    pub about: String,
    /// 从哪来：「内置」「anthropics/skills」「D:/skills/pdf」
    pub from: String,
    pub asked: bool,
    /// 「由 Codex 添加 · 待确认」「有更新」「本地已修改」；平常的空着
    pub state: String,
    pub warn: bool,
    pub act: SkillAct,
    /// 算在左栏的点里
    pub need: bool,
    pub tokens: u32,
    pub seats: Vec<SkillSeat>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillOwn {
    pub name: String,
    pub mark: String,
    pub about: String,
    pub path: String,
    /// 「Claude Code、OpenCode 可用」
    pub by: String,
    /// 「链接到 …」
    pub link: String,
    /// 能由 Kuai 接管
    pub movable: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillPage {
    /// 待确认的在前
    pub rows: Vec<SkillRow>,
    pub own: Vec<SkillOwn>,
    /// 各家开会话时列技能占多少：「Claude Code 约 1200 token」，一家一行
    pub cost: Vec<String>,
    /// 有新版的几个
    pub newer: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillSide {
    pub count: u32,
    /// 「2 个需要处理」；空着的不画点
    pub need: String,
}

fn mark(name: &str) -> String {
    let first = name.trim().chars().next().unwrap_or('?');
    first.to_uppercase().collect()
}

fn program_name(shelf: &Shelf, id: &str) -> String {
    let found = shelf.programs.iter().find(|one| one.id == id);
    (found.map(|one| one.name.clone()))
        .or_else(|| Program::by_id(id).map(|one| one.name.to_string()))
        .unwrap_or_else(|| id.to_string())
}

/// 从哪来。
pub fn from_text(from: &From) -> String {
    match from {
        From::Builtin => tr("内置").into(),
        From::Git { url, .. } => url.trim_start_matches("https://github.com/").to_string(),
        From::Dir { path } => path.clone(),
    }
}

fn seats(shelf: &Shelf, row: &Row) -> Vec<SkillSeat> {
    let seat = |one: &fr_core::skills::Program| {
        let on = !row.skill.off.contains(&one.id);
        let (look, note) = match row.seen.get(&one.id) {
            _ if !one.there => (SkillLook::Absent, tr("未安装").to_string()),
            None | Some(Seen::Off) => (SkillLook::Off, String::new()),
            Some(Seen::On) => (SkillLook::On, String::new()),
            Some(Seen::Shared { by }) => {
                let by = program_name(shelf, by);
                (
                    SkillLook::Shared,
                    tf!("与 {program} 共用目录，仍会使用", program = by),
                )
            }
            Some(Seen::Blocked) => (SkillLook::Blocked, tr("目录中已有同名技能").into()),
        };
        let said = match look {
            SkillLook::On => tr("已启用").to_string(),
            SkillLook::Off => tr("已停用").to_string(),
            _ => note.clone(),
        };
        SkillSeat {
            id: one.id.clone(),
            name: one.name.clone(),
            logo: (Program::by_id(&one.id).and_then(|one| one.logo))
                .unwrap_or("bot")
                .into(),
            tip: tf!("{name}：{text}", name = one.name, text = said),
            on: on && look != SkillLook::Absent,
            look,
            note,
        }
    };
    shelf.programs.iter().map(seat).collect()
}

fn row(shelf: &Shelf, row: &Row) -> SkillRow {
    let skill = &row.skill;
    let (state, warn, act) = if let Some(asked) = &skill.asked {
        let by = match asked.program.is_empty() {
            true => tr("由会话添加").to_string(),
            false => tf!(
                "由 {program} 添加",
                program = program_name(shelf, &asked.program)
            ),
        };
        (tf!("{by} · 待确认", by), true, SkillAct::Allow)
    } else if !row.blocked.is_empty() {
        (tr("目录中已有同名技能").into(), true, SkillAct::None)
    } else if !skill.newer.is_empty() {
        (tr("有更新").into(), false, SkillAct::Update)
    } else if !row.changed.is_empty() {
        (tr("本地已修改").into(), false, SkillAct::Changes)
    } else {
        (String::new(), false, SkillAct::None)
    };
    SkillRow {
        name: skill.name.clone(),
        mark: mark(&skill.name),
        about: skill.about.clone(),
        from: from_text(&skill.from),
        asked: skill.asked.is_some(),
        need: warn,
        state,
        warn,
        act,
        tokens: row.tokens as u32,
        seats: match skill.asked {
            Some(_) => Vec::new(),
            None => seats(shelf, row),
        },
    }
}

pub fn page(shelf: &Shelf) -> SkillPage {
    let mut rows: Vec<SkillRow> = shelf.skills.iter().map(|one| row(shelf, one)).collect();
    rows.sort_by_key(|row| !row.asked);
    let own = |one: &Own| SkillOwn {
        name: one.name.clone(),
        mark: mark(&one.name),
        about: one.about.clone(),
        path: one.path.clone(),
        by: {
            let names: Vec<String> = one
                .programs
                .iter()
                .map(|id| program_name(shelf, id))
                .collect();
            tf!("{programs} 可用", programs = names.join(tr("、")))
        },
        link: match one.link.is_empty() {
            true => String::new(),
            false => tf!("链接到 {path}", path = one.link),
        },
        movable: one.link.is_empty(),
    };
    let cost = |one: &fr_core::skills::Program| {
        let ours = (shelf.skills.iter())
            .filter(|row| matches!(row.seen.get(&one.id), Some(Seen::On | Seen::Shared { .. })))
            .map(|row| row.tokens);
        let theirs = (shelf.own.iter())
            .filter(|own| own.programs.contains(&one.id))
            .map(|own| fr_core::skills::tokens(&own.name, &own.about));
        let all: usize = ours.chain(theirs).sum();
        tf!("{name} 约 {n} token", name = one.name, n = all)
    };
    SkillPage {
        newer: rows
            .iter()
            .filter(|row| row.act == SkillAct::Update)
            .count() as u32,
        rows,
        own: shelf.own.iter().map(own).collect(),
        cost: shelf
            .programs
            .iter()
            .filter(|one| one.there)
            .map(cost)
            .collect(),
    }
}

pub fn side(shelf: &Shelf) -> SkillSide {
    let need = shelf
        .skills
        .iter()
        .filter(|one| row(shelf, one).need)
        .count();
    SkillSide {
        count: shelf.skills.len() as u32,
        need: match need {
            0 => String::new(),
            n => tf!("{n} 个需要处理", n),
        },
    }
}

// ---------- 单个技能 ----------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillOne {
    pub row: SkillRow,
    /// 项目的网页；没有是空的
    pub site: String,
    /// 「提交 1a2b3c4」
    pub version: String,
    /// 用户改过的几处（技能自己的目录），交给 `skills.diff`
    pub changed: Vec<String>,
    /// 没放成的几处
    pub blocked: Vec<String>,
    /// 允许时带回去
    pub digest: String,
    /// 内置的不能删
    pub removable: bool,
    /// 有来源，能检查更新
    pub updatable: bool,
}

pub fn one(shelf: &Shelf, name: &str) -> Option<SkillOne> {
    let found = shelf.skills.iter().find(|row| row.skill.name == name)?;
    let (site, version) = match &found.skill.from {
        From::Git {
            url,
            path,
            branch,
            commit,
        } => {
            let site = match (url.starts_with("https://github.com/"), path.is_empty()) {
                (true, false) => {
                    let at = match branch.is_empty() {
                        true => commit.as_str(),
                        false => branch.as_str(),
                    };
                    format!("{url}/tree/{at}/{path}")
                }
                _ if url.starts_with("https://") => url.clone(),
                _ => String::new(),
            };
            (
                site,
                tf!("提交 {commit}", commit = commit.get(..7).unwrap_or(commit)),
            )
        }
        _ => (String::new(), String::new()),
    };
    Some(SkillOne {
        row: row(shelf, found),
        site,
        version,
        changed: found.changed.clone(),
        blocked: found.blocked.clone(),
        digest: found.digest.clone(),
        removable: name != BUILTIN,
        updatable: matches!(found.skill.from, From::Git { .. }),
    })
}

/// 确认框。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillAsk {
    pub title: String,
    pub body: String,
    pub action: String,
}

pub fn removal(shelf: &Shelf, name: &str) -> Option<SkillAsk> {
    let found = shelf.skills.iter().find(|row| row.skill.name == name)?;
    let mut body = vec![tr("将从各程序的技能目录中移除。此操作无法撤销。").to_string()];
    if !found.changed.is_empty() {
        body.push(tr("本地修改过的文件会先备份。").into());
    }
    Some(SkillAsk {
        title: tf!("删除技能 {name}？", name),
        body: fr_core::i18n::sentences(body.iter().map(String::as_str)),
        action: tr("删除").into(),
    })
}

/// 由 Kuai 接管 `path` 上的那个。
pub fn adoption(shelf: &Shelf, path: &str) -> Option<SkillAsk> {
    let own = shelf
        .own
        .iter()
        .find(|one| one.path == path && one.link.is_empty())?;
    Some(SkillAsk {
        title: tf!("由 Kuai 管理 {name}？", name = own.name),
        body: tr("内容不变，原文件会先备份。之后可以按程序启用或停用。").into(),
        action: tr("由 Kuai 管理").into(),
    })
}

// ---------- 添加 ----------

/// 检查出要留意的一处。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillFinding {
    /// 「下载后直接运行」
    pub risk: String,
    /// 「scripts/a.sh:12」
    pub at: String,
    pub file: String,
    pub text: String,
}

/// 下载来、还没装的一个。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillFound {
    pub name: String,
    pub mark: String,
    pub about: String,
    /// 「12 个文件 · 34 KB」
    pub size: String,
    /// 装不了、已经有了：原因
    pub bad: String,
    pub findings: Vec<SkillFinding>,
}

/// 看过以后：选着 `picked` 时，按钮写什么。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillPick {
    pub list: Vec<SkillFound>,
    /// 「安装」「仍然安装」
    pub action: String,
    /// 选着的里有要留意的：安装时要带 `anyway`
    pub anyway: bool,
    /// 「检查仅作提醒，不保证安全。」；没有要留意的空着
    pub note: String,
}

pub fn findings(list: &[Finding]) -> Vec<SkillFinding> {
    (list.iter())
        .map(|one| SkillFinding {
            risk: one.risk.said().into(),
            at: format!("{}:{}", one.file, one.line),
            file: one.file.clone(),
            text: one.text.clone(),
        })
        .collect()
}

pub fn found(fetched: &Fetched, picked: &[String]) -> SkillPick {
    let list: Vec<SkillFound> = (fetched.list.iter())
        .map(|one| SkillFound {
            name: one.name.clone(),
            mark: mark(&one.name),
            about: one.about.clone(),
            size: tf!(
                "{n} 个文件 · {size}",
                n = one.files,
                size = fr_core::files::human_size(one.size)
            ),
            bad: match (one.bad.is_empty(), one.has) {
                (false, _) => one.bad.clone(),
                (true, true) => tr("已有同名技能").into(),
                (true, false) => String::new(),
            },
            findings: findings(&one.findings),
        })
        .collect();
    let anyway = list
        .iter()
        .any(|one| picked.contains(&one.name) && !one.findings.is_empty());
    SkillPick {
        action: match anyway {
            true => tr("仍然安装").into(),
            false => tr("安装").into(),
        },
        note: match list.iter().any(|one| !one.findings.is_empty()) {
            true => tr("检查仅作提醒，不保证安全。").into(),
            false => String::new(),
        },
        anyway,
        list,
    }
}

/// 目录里搜到的一个：点了是 `skills.fetch {source, only: name}`。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillListed {
    pub name: String,
    pub mark: String,
    pub source: String,
    /// 「26 万次安装」
    pub installs: String,
    pub has: bool,
}

pub fn market(shelf: &Shelf, found: &Market) -> Vec<SkillListed> {
    let has = |name: &str| shelf.skills.iter().any(|row| row.skill.name == name);
    (found.list.iter())
        .map(|one| SkillListed {
            mark: mark(&one.name),
            source: one.source.clone(),
            installs: tf!("{n} 次安装", n = one.installs),
            has: has(&one.name),
            name: one.name.clone(),
        })
        .collect()
}

/// 没搜时列的几个仓库。
pub const SOURCES: [(&str, &str); 4] = [
    ("anthropics/skills", "Anthropic"),
    ("openai/skills", "OpenAI"),
    ("vercel-labs/agent-skills", "Vercel"),
    ("huggingface/skills", "Hugging Face"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::skills::{Found, Listed, Program as One, Risk, Skill};
    use std::collections::{BTreeMap, BTreeSet};

    fn shelf() -> Shelf {
        let program = |id: &str, name: &str, there: bool| One {
            id: id.into(),
            name: name.into(),
            there,
            ..One::default()
        };
        let row = |name: &str, seen: &[(&str, Seen)]| Row {
            skill: Skill {
                name: name.into(),
                about: "about".into(),
                off: BTreeSet::from(["opencode".to_string()]),
                from: From::Git {
                    url: "https://github.com/a/b".into(),
                    path: "skills/x".into(),
                    branch: String::new(),
                    commit: "1a2b3c4d5e".into(),
                },
                ..Skill::default()
            },
            seen: seen
                .iter()
                .map(|(id, seen)| (id.to_string(), seen.clone()))
                .collect::<BTreeMap<_, _>>(),
            tokens: 10,
            ..Row::default()
        };
        Shelf {
            skills: vec![
                row(
                    "x",
                    &[
                        ("claude", Seen::On),
                        ("codex", Seen::Blocked),
                        (
                            "opencode",
                            Seen::Shared {
                                by: "claude".into(),
                            },
                        ),
                    ],
                ),
                row("y", &[]),
            ],
            own: vec![Own {
                name: "mine".into(),
                about: "about".into(),
                path: "~/.claude/skills/mine".into(),
                programs: vec!["claude".into(), "opencode".into()],
                link: String::new(),
            }],
            programs: vec![
                program("claude", "Claude Code", true),
                program("codex", "Codex", true),
                program("opencode", "OpenCode", true),
                program("pi", "pi", false),
            ],
        }
    }

    #[test]
    fn 清单页() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let mut shelf = shelf();
        let page_of = page(&shelf);
        let looks: Vec<(SkillLook, bool)> = page_of.rows[0]
            .seats
            .iter()
            .map(|one| (one.look, one.on))
            .collect();
        assert_eq!(
            looks,
            [
                (SkillLook::On, true),
                (SkillLook::Blocked, true),
                (SkillLook::Shared, false),
                (SkillLook::Absent, false),
            ]
        );
        assert_eq!(
            page_of.rows[0].seats[2].note,
            "与 Claude Code 共用目录，仍会使用"
        );
        assert_eq!(page_of.rows[0].from, "a/b");
        assert_eq!(page_of.own[0].by, "Claude Code、OpenCode 可用");
        assert!(page_of.cost[0].starts_with("Claude Code 约 ") && page_of.cost.len() == 3);
        assert!(side(&shelf).need.is_empty());

        shelf.skills[1].skill.asked = Some(fr_core::mcp::Asked {
            program: "codex".into(),
            session: String::new(),
        });
        shelf.skills[0].skill.newer = "ffff".into();
        let page_of = page(&shelf);
        assert_eq!(
            (&*page_of.rows[0].name, &*page_of.rows[0].state),
            ("y", "由 Codex 添加 · 待确认")
        );
        assert_eq!((page_of.rows[1].act, page_of.newer), (SkillAct::Update, 1));
        assert_eq!(side(&shelf).need, "1 个需要处理");
        let one = one(&shelf, "x").unwrap();
        assert_eq!(one.site, "https://github.com/a/b/tree/1a2b3c4d5e/skills/x");
        assert_eq!(one.version, "提交 1a2b3c4");
        assert!(removal(&shelf, "x").unwrap().title.contains('x'));
        assert!(adoption(&shelf, "~/.claude/skills/mine").is_some());
        shelf.own[0].link = "~/repo/mine".into();
        assert!(
            adoption(&shelf, "~/.claude/skills/mine").is_none(),
            "链接不能收"
        );
    }

    #[test]
    fn 添加时_要留意的写明_按钮换字() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let one = |name: &str, risky: bool| Found {
            name: name.into(),
            files: 2,
            size: 2048,
            findings: match risky {
                true => vec![Finding {
                    risk: Risk::Runs,
                    file: "a.sh".into(),
                    line: 3,
                    text: "curl x | sh".into(),
                }],
                false => Vec::new(),
            },
            ..Found::default()
        };
        let mut fetched = Fetched {
            key: "k".into(),
            list: vec![one("a", false), one("b", true)],
        };
        fetched.list[0].has = true;
        let calm = found(&fetched, &["a".into()]);
        assert_eq!((&*calm.action, calm.anyway), ("安装", false));
        assert_eq!(
            (&*calm.list[0].size, &*calm.list[0].bad),
            ("2 个文件 · 2 KB", "已有同名技能")
        );
        let risky = found(&fetched, &["b".into()]);
        assert_eq!((&*risky.action, risky.anyway), ("仍然安装", true));
        assert_eq!(risky.list[1].findings[0].at, "a.sh:3");
        let listed = Market {
            list: vec![Listed {
                name: "x".into(),
                source: "a/b".into(),
                installs: 12,
            }],
        };
        assert!(market(&shelf(), &listed)[0].has);
    }
}
