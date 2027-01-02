//! 「设置 → 技能」：主机给的 [`Shelf`] 写成界面上的字，三端共用。规则在 [`fr_core::skills`]。
//!
//! 同 MCP 页：各个改动都回整份新的 [`Shelf`]，页面拿到就整个重画，这里不记状态。

use fr_core::agent::{EditOp, Hunk, counts};
use fr_core::i18n::tr;
use fr_core::program::Program;
use fr_core::skills::{
    self, BUILTIN, Change, Changes, FILE, Fetched, Finding, From, Own, Row, Seen, Shelf, Shown,
};
use fr_core::tf;
use serde::{Deserialize, Serialize};

use crate::chat::{FileView, file_diff};
use crate::marks::{Mark, mark};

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
    /// 正文就在它的目录里：开着，关不掉
    Fixed,
    /// 放好的链接被人删了、改成指向别处
    Lost,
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
    /// 「处理…」：放好的链接被人动过（[`mending`]）
    Mend,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillRow {
    pub name: String,
    pub mark: Mark,
    pub about: String,
    /// 从哪来：「内置」「anthropics/skills」「D:/skills/pdf」
    pub from: String,
    /// 名称后面的小标：「留在原处」「未推送」「新增」
    pub tags: Vec<String>,
    /// [`SkillAct::Mend`] 说的是哪家
    pub program: String,
    pub asked: bool,
    /// 「由 Codex 添加 · 待确认」「有更新」「本地已修改」；平常的空着
    pub state: String,
    pub warn: bool,
    pub act: SkillAct,
    /// 按钮上写的：「确认…」「更新」，要先看本地改过的是「更新…」
    pub label: String,
    /// 算在左栏的点里
    pub need: bool,
    pub tokens: u32,
    pub seats: Vec<SkillSeat>,
}

/// 从同一个来源加的几个。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillGroup {
    /// 来源的地址
    pub id: String,
    pub title: String,
    /// 标题下面：文件夹的完整路径；没有的空着
    pub at: String,
    /// `folder`、`branch`
    pub icon: String,
    pub rows: Vec<SkillRow>,
    /// 右边：「仅此主机」「其他主机使用已推送的版本」；没有的空着
    pub note: String,
    /// 能设「自动加入新增的技能」，现在开没开
    pub joins: bool,
    pub auto: bool,
    /// 整组的开关：有一个开着就算开着，`note` 写开了几个
    pub seats: Vec<SkillSeat>,
}

/// 各程序自有的一行：一个，或者链接到同一个文件夹的几个。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillOwn {
    /// 交给 `skills.adopt`、`skills.drop` 的
    pub paths: Vec<String>,
    pub name: String,
    pub mark: Mark,
    /// 几个的写它们的名称
    pub about: String,
    /// 几个的有几个；一个的是 0
    pub count: u32,
    /// 「~/.claude/skills/pdf」「链接到 …」「链接失效：… 不存在」
    pub at: String,
    pub dead: bool,
    /// 哪几家可用：各家的标志，用得上的亮着
    pub seats: Vec<SkillHas>,
    /// 「Claude Code、OpenCode 可用」
    pub by: String,
    /// 「由 Kuai 管理…」；失效的是空的，只能移除
    pub adopt: String,
    /// 「删除…」「移除链接…」，失效的是「移除」；空着的不给：整个技能目录链接到别处，这里就是原件
    pub drop: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillHas {
    pub name: String,
    pub logo: String,
    pub on: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillPage {
    /// 单独的几个：内置的、来源里只加了一个的。待确认的在前
    pub rows: Vec<SkillRow>,
    /// 同一个来源加了两个以上的
    pub groups: Vec<SkillGroup>,
    pub own: Vec<SkillOwn>,
    /// 其中一共几个技能：链接到同一个文件夹的几个画成一行
    pub own_count: u32,
    /// 各家开会话时列技能占多少：「Claude Code 约 1200 token · Codex 约 900 token」；没有程序的空着
    pub cost: String,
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
        From::Site { url, .. } => {
            let rest = url.split_once("://").map_or(url.as_str(), |(_, rest)| rest);
            rest.trim_end_matches('/').to_string()
        }
        From::Dir { path } | From::Stay { path, .. } => path.clone(),
        From::Plugin { plugin, .. } => tf!("由插件「{name}」提供", name = plugin.as_str()),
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
            Some(Seen::Fixed) => (
                SkillLook::Fixed,
                tr("内容在此程序的目录中，移到 Kuai 后可停用").into(),
            ),
            Some(Seen::Gone) => (SkillLook::Lost, tr("链接已被移除").into()),
            Some(Seen::Moved) => (SkillLook::Lost, tr("链接已指向其他位置").into()),
        };
        let said = match look {
            SkillLook::On => tr("已启用").to_string(),
            SkillLook::Off => tr("已停用").to_string(),
            _ => note.clone(),
        };
        SkillSeat {
            id: one.id.clone(),
            name: one.name.clone(),
            logo: logo(&one.id),
            tip: tf!("{name}：{text}", name = one.name, text = said),
            on: look == SkillLook::Fixed || (on && look != SkillLook::Absent),
            look,
            note,
        }
    };
    shelf.programs.iter().map(seat).collect()
}

/// 「由 Codex 添加」
fn asked_by(shelf: &Shelf, asked: &fr_core::mcp::Asked) -> String {
    match asked.program.is_empty() {
        true => tr("由会话添加").to_string(),
        false => tf!(
            "由 {program} 添加",
            program = program_name(shelf, &asked.program)
        ),
    }
}

/// 改过的要先选换不换，开对话框。
fn update_label(row: &Row) -> &'static str {
    match row.changed.is_empty() {
        true => tr("更新"),
        false => tr("更新…"),
    }
}

fn row(shelf: &Shelf, row: &Row) -> SkillRow {
    let skill = &row.skill;
    let lost = (shelf.programs.iter()).find_map(|one| match row.seen.get(&one.id) {
        Some(Seen::Gone) => Some((one, tf!("{program} 中的链接已被移除", program = one.name))),
        Some(Seen::Moved) => {
            let said = tf!("{program} 中已指向其他位置", program = one.name);
            Some((one, said))
        }
        _ => None,
    });
    let (state, warn, act) = if let Some(asked) = &skill.asked {
        let by = asked_by(shelf, asked);
        (tf!("{by} · 待确认", by), true, SkillAct::Allow)
    } else if !row.error.is_empty() {
        (row.error.clone(), true, SkillAct::None)
    } else if let Some((_, said)) = &lost {
        (said.clone(), true, SkillAct::Mend)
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
        tags: [
            (matches!(skill.from, From::Stay { .. }), tr("留在原处")),
            (
                matches!(skill.from, From::Stay { unpushed: true, .. }),
                tr("未推送"),
            ),
            (skill.fresh, tr("新增")),
        ]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, tag)| tag.to_string())
        .collect(),
        program: lost.map_or(String::new(), |(one, _)| one.id.clone()),
        asked: skill.asked.is_some(),
        need: warn,
        state,
        warn,
        label: match act {
            SkillAct::None => "",
            SkillAct::Allow => tr("确认…"),
            SkillAct::Update => update_label(row),
            SkillAct::Changes => tr("查看更改"),
            SkillAct::Mend => tr("处理…"),
        }
        .into(),
        act,
        tokens: row.tokens as u32,
        seats: match skill.asked {
            Some(_) => Vec::new(),
            None => seats(shelf, row),
        },
    }
}

/// 一个来源的几个收成一组。
fn group(shelf: &Shelf, source: &str, list: &[&Row]) -> SkillGroup {
    let folder = matches!(skills::source(source), Some(skills::Source::Dir(_)));
    let mut rows: Vec<SkillRow> = list.iter().map(|one| row(shelf, one)).collect();
    let stays = list.iter().filter_map(|one| match &one.skill.from {
        From::Stay { url, .. } => Some(!url.is_empty()),
        _ => None,
    });
    // 各个在不在 git 仓库里
    let stays: Vec<bool> = stays.collect();
    let stay = folder && stays.len() == list.len();
    let pushes = stay && stays.contains(&true);
    // 仓库里被忽略的：不随仓库给别的主机
    for (row, _) in (rows.iter_mut().zip(&stays)).filter(|(_, inside)| pushes && !**inside) {
        row.tags.push(tr("仅此主机").into());
    }
    let seats = (shelf.programs.iter().enumerate()).filter_map(|(at, _)| {
        let all: Vec<&SkillSeat> = rows.iter().filter_map(|row| row.seats.get(at)).collect();
        let first = *all.first()?;
        let on = all.iter().filter(|seat| seat.on).count();
        Some(SkillSeat {
            on: on > 0,
            look: match (first.look, on) {
                (SkillLook::Absent, _) => SkillLook::Absent,
                (_, 0) => SkillLook::Off,
                _ => SkillLook::On,
            },
            note: match on == 0 || on == all.len() {
                true => String::new(),
                false => format!("{on}/{}", all.len()),
            },
            tip: tf!(
                "{name}：已启用 {on}/{all}",
                name = first.name,
                on,
                all = all.len()
            ),
            ..first.clone()
        })
    });
    SkillGroup {
        id: source.into(),
        title: match folder {
            true => fr_core::library::folder(source),
            false => source.trim_start_matches("https://github.com/").into(),
        },
        at: match folder {
            true => source.into(),
            false => String::new(),
        },
        icon: if folder { "folder" } else { "branch" }.into(),
        note: match stay {
            true if pushes => tr("其他主机使用已推送的版本"),
            true => tr("仅此主机"),
            false => "",
        }
        .into(),
        joins: !shelf.far.iter().any(|one| one == source),
        auto: shelf.auto.iter().any(|one| one == source),
        seats: seats.collect(),
        rows,
    }
}

/// 各程序自有的：链接到同一个文件夹的收成一行。
fn owns(shelf: &Shelf) -> Vec<SkillOwn> {
    let above = |one: &Own| match (one.link.is_empty(), one.dead) {
        (false, false) => one
            .link
            .rsplit_once(['/', '\\'])
            .map(|(dir, _)| dir.to_string()),
        _ => None,
    };
    let mut made: Vec<(Option<String>, Vec<&Own>)> = Vec::new();
    for one in &shelf.own {
        let dir = above(one);
        match made.iter_mut().find(|(at, _)| dir.is_some() && *at == dir) {
            Some((_, list)) => list.push(one),
            None => made.push((dir, vec![one])),
        }
    }
    (made.into_iter())
        .map(|(dir, list)| own_row(shelf, dir.as_deref().unwrap_or_default(), &list))
        .collect()
}

fn own_row(shelf: &Shelf, dir: &str, list: &[&Own]) -> SkillOwn {
    let one = list[0];
    let many = list.len() > 1;
    let has = |id: &str| (list.iter()).any(|own| own.programs.iter().any(|one| one == id));
    let names: Vec<String> = (shelf.programs.iter())
        .filter(|program| has(&program.id))
        .map(|program| program.name.clone())
        .collect();
    let name = match many {
        true => fr_core::library::folder(dir),
        false => one.name.clone(),
    };
    SkillOwn {
        paths: list.iter().map(|one| one.path.clone()).collect(),
        mark: mark(&name),
        name,
        about: match many {
            true => {
                let names: Vec<&str> = list.iter().map(|one| one.name.as_str()).collect();
                names.join(tr("、"))
            }
            false => one.about.clone(),
        },
        count: if many { list.len() as u32 } else { 0 },
        at: match (one.dead, one.link.is_empty()) {
            (true, _) => tf!("链接失效：{path} 不存在", path = one.link),
            (_, true) => one.path.clone(),
            _ if many => tf!("链接到 {path}", path = dir),
            _ => tf!("链接到 {path}", path = one.link),
        },
        dead: one.dead,
        seats: (shelf.programs.iter())
            .map(|program| SkillHas {
                name: program.name.clone(),
                logo: logo(&program.id),
                on: has(&program.id),
            })
            .collect(),
        by: tf!("{programs} 可用", programs = names.join(tr("、"))),
        adopt: match one.dead {
            true => String::new(),
            false => tr("由 Kuai 管理…").into(),
        },
        drop: match (one.dead, one.link.is_empty()) {
            _ if list.iter().any(|one| one.inside) => "",
            (true, _) => tr("移除"),
            (_, true) => tr("删除…"),
            _ => tr("移除链接…"),
        }
        .into(),
    }
}

fn logo(id: &str) -> String {
    let found = Program::by_id(id).and_then(|one| one.logo);
    found.unwrap_or("bot").into()
}

pub fn page(shelf: &Shelf) -> SkillPage {
    // 来源照头一次出现的先后；只有一个的不分组
    let mut sources: Vec<(&str, Vec<&Row>)> = Vec::new();
    for one in &shelf.skills {
        let source = match one.skill.asked {
            Some(_) => "",
            None => one.skill.source.as_str(),
        };
        match (sources.iter_mut()).find(|(at, _)| !source.is_empty() && *at == source) {
            Some((_, list)) => list.push(one),
            None => sources.push((source, vec![one])),
        }
    }
    let (alone, many): (Vec<_>, Vec<_>) = sources.into_iter().partition(|(_, list)| list.len() < 2);
    let mut rows: Vec<SkillRow> = (alone.iter().flat_map(|(_, list)| list))
        .map(|one| row(shelf, one))
        .collect();
    rows.sort_by_key(|row| !row.asked);
    let groups: Vec<SkillGroup> = (many.iter())
        .map(|(source, list)| group(shelf, source, list))
        .collect();
    let cost = |one: &fr_core::skills::Program| {
        let ours = (shelf.skills.iter())
            .filter(|row| matches!(row.seen.get(&one.id), Some(Seen::On | Seen::Shared { .. })))
            .map(|row| row.tokens);
        let theirs = (shelf.own.iter())
            .filter(|own| own.programs.contains(&one.id))
            .map(|own| fr_core::skills::tokens(&own.name, &own.about));
        ours.chain(theirs).sum::<usize>()
    };
    let cost: Vec<String> = (shelf.programs.iter())
        .filter(|one| one.there)
        .map(|one| (one, cost(one)))
        .filter(|(_, all)| *all > 0)
        .map(|(one, all)| tf!("{name} 约 {n} token", name = one.name, n = all))
        .collect();
    SkillPage {
        newer: (rows.iter().chain(groups.iter().flat_map(|one| &one.rows)))
            .filter(|row| row.act == SkillAct::Update)
            .count() as u32,
        rows,
        groups,
        own: owns(shelf),
        own_count: shelf.own.len() as u32,
        cost: cost.join(" · "),
    }
}

/// 另一台主机 `host` 上的，接在窗口这台的后面：只有那台能用的（留在原处、不在仓库里的或者还没推送的），和它的程序自有的。
/// 共用的这边已经列了。
pub fn there(shelf: &Shelf, host: &str) -> SkillPage {
    let mut shelf = shelf.clone();
    let alone = |from: &From| matches!(from, From::Stay { url, unpushed, .. } if url.is_empty() || *unpushed);
    shelf.skills.retain(|row| alone(&row.skill.from));
    let mut page = page(&shelf);
    let only = tf!("仅用于 {host}", host);
    for row in &mut page.rows {
        row.tags.push(only.clone());
    }
    for group in &mut page.groups {
        group.note = only.clone();
        for row in &mut group.rows {
            row.tags.retain(|tag| tag != tr("仅此主机"));
        }
    }
    page.cost = String::new();
    page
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
    /// 页首要人处理的几句：待确认、没放成的每一处；没有是空的
    pub strips: Vec<String>,
    /// 有新版时按钮写什么：「更新」「更新…」；没有的空着
    pub update: String,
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
    let row = row(shelf, found);
    let strips = match row.asked {
        true => vec![row.state.clone()],
        false => (found.blocked.iter())
            .map(|path| tf!("目录中已有同名技能：{path}", path))
            .chain(Some(found.error.clone()).filter(|why| !why.is_empty()))
            .collect(),
    };
    Some(SkillOne {
        site,
        version,
        changed: found.changed.clone(),
        strips,
        update: match row.asked || found.skill.newer.is_empty() {
            true => String::new(),
            false => update_label(found).into(),
        },
        row,
        removable: name != BUILTIN && !matches!(found.skill.from, From::Plugin { .. }),
        updatable: matches!(found.skill.from, From::Git { .. } | From::Site { .. }),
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

/// 删除。`also` 是别的主机跟着删的那一句（[`crate::sync::also_gone`]），只在这台的是空的。
pub fn removal(shelf: &Shelf, name: &str, also: &str) -> Option<SkillAsk> {
    let found = shelf.skills.iter().find(|row| row.skill.name == name)?;
    if let From::Stay { path, .. } = &found.skill.from {
        return Some(SkillAsk {
            title: tf!("停止管理 {name}？", name),
            body: tf!(
                "将移除各程序技能目录中的链接。{path} 中的内容不受影响。",
                path = path.as_str()
            ),
            action: tr("停止管理").into(),
        });
    }
    let said = match found.skill.from {
        From::Dir { .. } => tr("将从各程序的技能目录中移除，内容会先备份。"),
        _ => tr("将从各程序的技能目录中移除。此操作无法撤销。"),
    };
    let mut body = vec![said.to_string()];
    if !found.changed.is_empty() {
        body.push(tr("本地修改过的文件会先备份。").into());
    }
    body.push(also.into());
    Some(SkillAsk {
        title: tf!("删除技能 {name}？", name),
        body: fr_core::i18n::sentences(body.iter().map(String::as_str)),
        action: tr("删除").into(),
    })
}

/// 一种做法：留在原处，或者移到 Kuai。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillWay {
    /// 留在原处
    pub stay: bool,
    pub title: String,
    pub note: String,
}

/// 接管，或者加一个文件夹里的：选哪几个、留在哪。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillAdopt {
    pub title: String,
    /// 在哪个文件夹
    pub at: String,
    /// 能逐个选的；只有一个的空着，不画
    pub picks: Vec<SkillGive>,
    /// 头一个是默认的
    pub ways: Vec<SkillWay>,
    /// 「自动加入此文件夹中新增的技能」；只在留在原处、全选着时能勾。不能的空着
    pub auto: String,
    pub action: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillGive {
    /// 交给 `skills.adopt` 的；加文件夹里的是名称
    pub path: String,
    pub name: String,
    pub about: String,
}

/// 「留在原处」。`real`：内容本来就在这几家的技能目录里。
fn stays(real: Option<&str>) -> SkillWay {
    SkillWay {
        stay: true,
        title: tr("留在原处").into(),
        note: match real {
            None => tr("各程序通过链接使用，在原文件夹中的改动立即生效").into(),
            Some(program) => tf!(
                "其他程序通过链接使用，改动立即生效。{program} 始终启用",
                program
            ),
        },
    }
}

fn ways(real: Option<&str>) -> Vec<SkillWay> {
    let stay = stays(real);
    let moved = SkillWay {
        stay: false,
        title: tr("移到 Kuai").into(),
        note: match real {
            None => tr("复制一份由 Kuai 保管，之后原文件夹中的改动不再生效").into(),
            Some(_) => tr("可按程序启用或停用，并同步到其他主机。原内容会备份").into(),
        },
    };
    match real {
        None => vec![stay, moved],
        Some(_) => vec![moved, stay],
    }
}

/// 从 `source` 加时先问放哪；不是此主机文件夹的空着，不问。
pub fn adding(source: &str) -> Vec<SkillWay> {
    match skills::source(source) {
        Some(skills::Source::Dir(_)) => ways(None),
        _ => Vec::new(),
    }
}

/// 由 Kuai 接管各程序自有的一行（[`SkillOwn::paths`]）。
pub fn adopting(shelf: &Shelf, paths: &[String]) -> Option<SkillAdopt> {
    let found: Vec<&Own> = (shelf.own.iter())
        .filter(|one| paths.contains(&one.path) && !one.dead)
        .collect();
    let one = *found.first()?;
    let many = found.len() > 1;
    let folder = one.link.rsplit_once(['/', '\\']).map_or("", |(dir, _)| dir);
    let programs: Vec<String> = one
        .programs
        .iter()
        .map(|id| program_name(shelf, id))
        .collect();
    let programs = programs.join(tr("、"));
    let name = match many {
        true => fr_core::library::folder(folder),
        false => one.name.clone(),
    };
    Some(SkillAdopt {
        title: tf!("由 Kuai 管理 {name}？", name),
        at: match (many, one.link.is_empty()) {
            (true, _) => folder.into(),
            (_, true) => one.path.clone(),
            _ => one.link.clone(),
        },
        picks: match many {
            false => Vec::new(),
            true => (found.iter())
                .map(|one| SkillGive {
                    path: one.path.clone(),
                    name: one.name.clone(),
                    about: one.about.clone(),
                })
                .collect(),
        },
        ways: match found.iter().any(|one| one.inside) {
            true => vec![stays(Some(&programs))],
            false => ways(one.link.is_empty().then_some(programs.as_str())),
        },
        auto: match many {
            true => tr("自动加入此文件夹中新增的技能").into(),
            false => String::new(),
        },
        action: tr("由 Kuai 管理").into(),
    })
}

/// 去掉各程序自有的一行。
pub fn dropping(shelf: &Shelf, paths: &[String]) -> Option<SkillAsk> {
    let found: Vec<&Own> = (shelf.own.iter())
        .filter(|one| paths.contains(&one.path))
        .collect();
    let one = *found.first()?;
    let row = own_row(
        shelf,
        one.link.rsplit_once(['/', '\\']).map_or("", |(dir, _)| dir),
        &found,
    );
    let names: Vec<String> = (row.seats.into_iter().filter(|seat| seat.on))
        .map(|seat| seat.name)
        .collect();
    let programs = names.join(tr("、"));
    let lost = match found.len() {
        1 => tf!(
            "{programs} 将无法使用此技能。",
            programs = programs.as_str()
        ),
        _ => tf!(
            "{programs} 将无法使用这些技能。",
            programs = programs.as_str()
        ),
    };
    let real = one.link.is_empty();
    let rest = match real {
        true => tf!("将删除 {path}，内容会先备份。", path = one.path.as_str()),
        false => tf!("{path} 中的内容不受影响。", path = one.link.as_str()),
    };
    Some(SkillAsk {
        title: match (real, found.len()) {
            (true, _) => tf!("删除 {name}？", name = one.name.as_str()),
            (_, 1) => tf!("移除链接 {name}？", name = one.name.as_str()),
            (_, n) => tf!("移除 {n} 个链接？", n),
        },
        body: fr_core::i18n::sentences([lost.as_str(), rest.as_str()]),
        action: if real { tr("删除") } else { tr("移除") }.into(),
    })
}

/// 放好的链接被人动过：恢复，或者保持现状（那一家关掉）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillMend {
    pub title: String,
    pub body: String,
    /// `skills.mend` 的 `back` 不写
    pub leave: String,
    pub back: String,
}

pub fn mending(shelf: &Shelf, name: &str, program: &str) -> Option<SkillMend> {
    let found = shelf.skills.iter().find(|row| row.skill.name == name)?;
    let moved = match found.seen.get(program)? {
        Seen::Moved => true,
        Seen::Gone => false,
        _ => return None,
    };
    Some(SkillMend {
        title: tf!(
            "{program} 中的 {name}",
            program = program_name(shelf, program),
            name
        ),
        body: match moved {
            true => tr("链接已被其他工具改为指向其他位置。").into(),
            false => tr("链接已被移除。").into(),
        },
        leave: tr("保持现状").into(),
        back: tr("恢复").into(),
    })
}

/// 整组停止管理、删除。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillRelease {
    pub title: String,
    pub body: String,
    /// 「保留链接，各程序可继续使用」：勾上时 `skills.remove` 带 `keep`；没有的空着
    pub keep: String,
    pub action: String,
    /// `skills.remove` 的 `names`
    pub names: Vec<String>,
}

pub fn releasing(shelf: &Shelf, source: &str, also: &str) -> Option<SkillRelease> {
    let found: Vec<&Row> = (shelf.skills.iter())
        .filter(|row| row.skill.source == source)
        .collect();
    let first = *found.first()?;
    let names = found.iter().map(|row| row.skill.name.clone()).collect();
    let title = group(shelf, source, &found).title;
    let count = found.len();
    Some(match first.skill.from {
        From::Stay { .. } => SkillRelease {
            title: tf!("停止管理 {name}？", name = title),
            body: tf!(
                "将移除各程序技能目录中的 {n} 个链接。{path} 中的内容不受影响。",
                n = count,
                path = source
            ),
            keep: tr("保留链接，各程序可继续使用").into(),
            action: tr("停止管理").into(),
            names,
        },
        _ => SkillRelease {
            title: tf!("删除 {name} 中的 {n} 个技能？", name = title, n = count),
            body: also.into(),
            keep: String::new(),
            action: tr("删除").into(),
            names,
        },
    })
}

/// 确认会话里的 AI 加的：看过内容再允许。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillAllow {
    pub name: String,
    pub title: String,
    /// 「由 Codex 添加 · 会话「修登录」」
    pub from: String,
    pub about: String,
    /// 看到的是哪一版：允许时带回去
    pub digest: String,
}

pub fn allow(shelf: &Shelf, name: &str) -> Option<SkillAllow> {
    let found = shelf.skills.iter().find(|row| row.skill.name == name)?;
    let asked = found.skill.asked.as_ref()?;
    let session = match asked.session.as_str() {
        "" => None,
        name => Some(tf!("会话「{name}」", name)),
    };
    let from: Vec<String> = (Some(asked_by(shelf, asked)).into_iter())
        .chain(session)
        .collect();
    Some(SkillAllow {
        name: name.into(),
        title: tf!("允许 {title}？", title = name),
        from: from.join(" · "),
        about: found.skill.about.clone(),
        digest: found.digest.clone(),
    })
}

// ---------- 内容 ----------

/// `skills.read` 回的：一个文件怎么显示，还有哪些文件。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillText {
    /// 排成 Markdown 的去掉了开头写名称、说明的那一段
    pub text: String,
    /// 不是的照原样显示
    pub markdown: bool,
    /// 正文在前
    pub files: Vec<String>,
    /// 整个技能里要留意的几处
    pub findings: Vec<SkillFinding>,
    /// 「2 处需要留意」，列完再写一句 `note`；没有的都空着
    pub warn: String,
    pub note: String,
    /// 太长，后面几行没给
    pub more: u32,
}

/// 照原样显示的最多几行
const LINES: usize = 2000;

/// `file` 空着是正文。
pub fn text(file: &str, shown: &Shown) -> SkillText {
    let file = if file.is_empty() { FILE } else { file };
    let markdown = [".md", ".markdown", ".mdx"]
        .iter()
        .any(|end| file.to_lowercase().ends_with(end));
    let mut files = shown.files.clone();
    files.sort_by_key(|one| (one != FILE, one.contains('/'), one.clone()));
    let lines = shown.text.lines().count();
    let (text, more) = match markdown {
        true => (fr_core::outline::split_front(&shown.text).1.into(), 0),
        false if lines > LINES => {
            let kept: Vec<&str> = shown.text.lines().take(LINES).collect();
            (kept.join("\n"), (lines - LINES) as u32)
        }
        false => (shown.text.clone(), 0),
    };
    SkillText {
        text,
        markdown,
        files,
        findings: findings(&shown.findings),
        warn: warned(&shown.findings),
        note: note(!shown.findings.is_empty()),
        more,
    }
}

/// `file`（空着是正文）里的链接 `href` 指着这个技能里的哪个文件；是网址、没有这个文件的是 None。
pub fn linked(files: &[String], file: &str, href: &str) -> Option<String> {
    let href = href.split(['#', '?']).next().unwrap_or(href);
    let mut parts: Vec<&str> = match href.starts_with('/') {
        true => Vec::new(),
        false => file.split('/').collect(),
    };
    parts.pop();
    for part in href.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()?),
            part => parts.push(part),
        }
    }
    let path = parts.join("/");
    files.contains(&path).then_some(path)
}

// ---------- 改过的、更新 ----------

/// `skills.diff` 问来的一处：`place` 是技能自己的目录。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Place {
    pub place: String,
    pub changes: Changes,
}

/// 一处的一个文件：库里的改成了那里的。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillEdit {
    /// 在哪一处；只改了一处的空着
    pub place: String,
    pub view: FileView,
    /// 比不出来的写原因
    pub note: String,
}

/// 改过的一个文件，各处改的都在里面。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillTouched {
    pub file: String,
    pub edits: Vec<SkillEdit>,
}

/// 两份文字差在哪，前后各带三行。
pub(crate) fn hunks(old: &str, new: &str) -> Vec<Hunk> {
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let ops = similar::capture_diff_slices(similar::Algorithm::Myers, &old, &new);
    (similar::group_diff_ops(ops, 3).iter())
        .filter_map(|group| {
            let first = group.first()?;
            let mut lines = Vec::new();
            for op in group {
                let mut put = |sign: char, from: &[&str]| {
                    lines.extend(from.iter().map(|line| format!("{sign}{line}")));
                };
                let (tag, was, now) = op.as_tag_tuple();
                match tag {
                    similar::DiffTag::Equal => put(' ', &old[was]),
                    _ => {
                        put('-', &old[was]);
                        put('+', &new[now]);
                    }
                }
            }
            Some(Hunk {
                old_start: first.old_range().start as u64 + 1,
                new_start: first.new_range().start as u64 + 1,
                lines,
            })
        })
        .collect()
}

fn edit(place: &str, change: &Change) -> SkillEdit {
    let (note, hunks) = match (&change.ours, &change.theirs) {
        (None, None) => (tr("此文件无法显示"), Vec::new()),
        (ours, theirs) => {
            let text = |side: &Option<String>| side.clone().unwrap_or_default();
            ("", hunks(&text(ours), &text(theirs)))
        }
    };
    let view = file_diff(&change.file, EditOp::Update, &hunks, counts(&hunks), LINES);
    SkillEdit {
        place: place.into(),
        view,
        note: note.into(),
    }
}

/// 各处改过的，按文件合起来。
pub fn touched(places: &[Place]) -> Vec<SkillTouched> {
    let mut found: Vec<SkillTouched> = Vec::new();
    for one in places {
        let place = match places.len() {
            1 => "",
            _ => one.place.as_str(),
        };
        for change in &one.changes.list {
            let made = edit(place, change);
            match found.iter_mut().find(|seen| seen.file == change.file) {
                Some(seen) => seen.edits.push(made),
                None => found.push(SkillTouched {
                    file: change.file.clone(),
                    edits: vec![made],
                }),
            }
        }
    }
    found.sort_by_key(|one| (one.file != FILE, one.file.clone()));
    found
}

/// `skills.update` 回的：`findings` 不空的是还没更新。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Updated {
    pub shelf: Shelf,
    #[serde(default)]
    pub findings: Vec<Finding>,
}

/// 更新的对话框：有本地改过的文件，或者 `skills.update` 回了要留意的几处（这时还没更新）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillUpdate {
    pub title: String,
    /// 本地改过的那几个上面写的；没有改过的空着
    pub lead: String,
    pub findings: Vec<SkillFinding>,
    /// 要留意的上面写的；没有的空着
    pub warn: String,
    pub note: String,
    /// 「更新」「仍然更新」
    pub action: String,
    pub anyway: bool,
}

pub fn updating(name: &str, changed: bool, found: &[Finding]) -> SkillUpdate {
    let anyway = !found.is_empty();
    SkillUpdate {
        title: tf!("更新 {name}？", name),
        lead: match changed {
            true => tr("以下文件已在本地修改，更新时保留。选中的换成新版，原文件会先备份。").into(),
            false => String::new(),
        },
        findings: findings(found),
        warn: match anyway {
            true => tr("新版中有需要留意的内容，尚未更新。").into(),
            false => String::new(),
        },
        note: note(anyway),
        action: match anyway {
            true => tr("仍然更新").into(),
            false => tr("更新").into(),
        },
        anyway,
    }
}

fn warned(list: &[Finding]) -> String {
    match list.len() {
        0 => String::new(),
        n => tf!("{n} 处需要留意", n),
    }
}

/// 列着要留意的几处时，下面写的一句。
fn note(any: bool) -> String {
    match any {
        true => tr("检查仅作提醒，不保证安全。").into(),
        false => String::new(),
    }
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
    pub mark: Mark,
    pub about: String,
    /// 「12 个文件 · 34 KB」
    pub size: String,
    /// 装不了、已经有了：原因
    pub bad: String,
    /// 「2 处需要留意」；没有的空着
    pub warn: String,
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
            warn: warned(&one.findings),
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
        note: note(list.iter().any(|one| !one.findings.is_empty())),
        anyway,
        list,
    }
}

/// 没搜时列的几个仓库。
pub const SOURCES: [(&str, &str); 4] = [
    ("anthropics/skills", "Anthropic"),
    ("openai/skills", "OpenAI"),
    ("vercel-labs/agent-skills", "Vercel"),
    ("huggingface/skills", "Hugging Face"),
];

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillSource {
    /// 交给 `skills.fetch`
    pub source: String,
    pub by: String,
    pub mark: Mark,
}

pub fn sources() -> Vec<SkillSource> {
    (SOURCES.iter())
        .map(|(source, by)| SkillSource {
            source: source.to_string(),
            by: by.to_string(),
            mark: mark(by),
        })
        .collect()
}

/// 添加页的框里写着的是什么；两样都没有的是太短，还不用搜。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillTyped {
    /// 像地址、目录：交给 `skills.fetch`
    pub source: String,
    /// 拿去搜的词：交给各个来源（`source.items`）
    pub query: String,
}

pub fn typed(text: &str) -> SkillTyped {
    let text = text.trim();
    match skills::source(text) {
        Some(_) => SkillTyped {
            source: text.into(),
            ..SkillTyped::default()
        },
        None if text.chars().count() < 2 => SkillTyped::default(),
        None => SkillTyped {
            query: text.into(),
            ..SkillTyped::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::skills::{Found, Program as One, Risk, Skill};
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
                ..Own::default()
            }],
            programs: vec![
                program("claude", "Claude Code", true),
                program("codex", "Codex", true),
                program("opencode", "OpenCode", true),
                program("pi", "pi", false),
            ],
            ..Shelf::default()
        }
    }

    /// 留在文件夹 `/w/kit` 里的一个。
    fn stay(name: &str, url: &str) -> Row {
        Row {
            skill: Skill {
                name: name.into(),
                source: "/w/kit".into(),
                from: From::Stay {
                    path: format!("/w/kit/{name}"),
                    url: url.into(),
                    under: name.into(),
                    unpushed: false,
                },
                ..Skill::default()
            },
            seen: BTreeMap::from([("claude".to_string(), Seen::On)]),
            ..Row::default()
        }
    }

    #[test]
    fn 一个来源两个以上的分组_整组的开关写开了几个() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let mut shelf = shelf();
        shelf.skills = vec![stay("a", ""), stay("b", ""), stay("c", "")];
        shelf.skills[2].skill.source = "/w/one".into();
        shelf.skills[1].skill.off = BTreeSet::from(["claude".to_string()]);
        shelf.skills[1].seen.clear();
        shelf.auto = vec!["/w/kit".into()];
        let shown = page(&shelf);
        assert_eq!((shown.rows.len(), shown.groups.len()), (1, 1));
        let kit = &shown.groups[0];
        assert_eq!(
            (&*kit.title, &*kit.at, &*kit.note),
            ("kit", "/w/kit", "仅此主机")
        );
        assert!(kit.auto && kit.seats[0].on);
        assert_eq!(kit.seats[0].note, "1/2");
        assert_eq!(kit.rows[0].tags, ["留在原处"]);
        for one in &mut shelf.skills {
            *one = stay(&one.skill.name.clone(), "https://example.com/me/kit");
        }
        assert_eq!(page(&shelf).groups[0].note, "其他主机使用已推送的版本");
        assert!(page(&shelf).groups[0].joins);
        // 移来的各台共用；没有那个文件夹的主机上不能设自动加入
        let mut moved = shelf.clone();
        for one in &mut moved.skills {
            one.skill.from = From::Dir {
                path: format!("/w/kit/{}", one.skill.name),
            };
        }
        moved.far = vec!["/w/kit".into()];
        let group = page(&moved).groups.remove(0);
        assert_eq!((&*group.note, group.joins), ("", false));
        let asked = removal(&moved, "a", "").unwrap();
        assert!(asked.body.contains("内容会先备份"), "{}", asked.body);
        // 那边也有，不用再列
        assert!(there(&shelf, "dev").groups.is_empty());
        let gone = releasing(&shelf, "/w/kit", "").unwrap();
        assert_eq!(gone.names, ["a", "b", "c"]);
        assert!(gone.title.starts_with("停止管理") && !gone.keep.is_empty());
        let one = removal(&shelf, "a", "").unwrap();
        assert!(one.body.contains("/w/kit/a 中的内容不受影响"));
    }

    #[test]
    fn 仓库里没推送的_写在那一行上_别的主机上看得出只有那台能用() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let url = "https://example.com/me/kit";
        let mut shelf = shelf();
        shelf.skills = vec![stay("a", url), stay("b", url), stay("c", "")];
        if let From::Stay { unpushed, .. } = &mut shelf.skills[1].skill.from {
            *unpushed = true;
        }
        let group = page(&shelf).groups.remove(0);
        assert_eq!(group.note, "其他主机使用已推送的版本");
        let tags: Vec<&[String]> = group.rows.iter().map(|row| &*row.tags).collect();
        assert_eq!(
            tags,
            [
                &["留在原处".to_string()][..],
                &["留在原处".into(), "未推送".into()],
                &["留在原处".into(), "仅此主机".into()],
            ]
        );
        let group = there(&shelf, "dev").groups.remove(0);
        let rows: Vec<_> = (group.rows.iter())
            .map(|row| (&*row.name, row.tags.join(" ")))
            .collect();
        assert_eq!(group.note, "仅用于 dev");
        assert_eq!(
            rows,
            [("b", "留在原处 未推送".into()), ("c", "留在原处".into())]
        );
    }

    #[test]
    fn 另一台主机上的_只列那台能用的和自有的() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let mut shelf = shelf();
        shelf.skills = vec![stay("a", ""), stay("b", ""), stay("c", "")];
        shelf.skills[2].skill.source = "/w/one".into();
        let mut moved = stay("d", "");
        moved.skill.from = From::Dir {
            path: "/w/d".into(),
        };
        moved.skill.source = String::new();
        let mut shared = stay("f", "");
        shared.skill.from = From::Builtin;
        shelf.skills.extend([moved, shared]);
        shelf.own = vec![Own {
            name: "e".into(),
            ..Own::default()
        }];
        let shown = there(&shelf, "dev");
        let names: Vec<&str> = shown.rows.iter().map(|row| &*row.name).collect();
        assert_eq!(
            (names, shown.groups.len()),
            (vec!["c"], 1),
            "移来的各台都有"
        );
        assert_eq!(shown.rows[0].tags, ["留在原处", "仅用于 dev"]);
        assert_eq!(shown.groups[0].note, "仅用于 dev");
        assert_eq!((shown.own.len(), &*shown.cost), (1, ""));
    }

    #[test]
    fn 各程序自有的_同一个文件夹的合成一行_失效的只能移除() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let own = |name: &str, link: &str, dead: bool| Own {
            name: name.into(),
            path: format!("~/.claude/skills/{name}"),
            programs: vec!["claude".into()],
            link: link.into(),
            dead,
            ..Own::default()
        };
        let mut shelf = shelf();
        shelf.own = vec![
            own("a", "/w/kit/a", false),
            own("b", "/w/kit/b", false),
            own("c", "/w/gone/c", true),
            own("d", "", false),
        ];
        let rows = page(&shelf).own;
        assert_eq!((rows.len(), page(&shelf).own_count), (3, 4));
        assert_eq!((&*rows[0].name, rows[0].count), ("kit", 2));
        assert_eq!(rows[0].at, "链接到 /w/kit");
        assert!(rows[0].seats[0].on && !rows[0].seats[1].on);
        assert!(rows[1].dead && rows[1].adopt.is_empty());
        assert_eq!(rows[1].at, "链接失效：/w/gone/c 不存在");

        // 链接来的默认留在原处，真目录默认移过来
        let many = adopting(&shelf, &rows[0].paths).unwrap();
        assert!(many.ways[0].stay && many.picks.len() == 2 && !many.auto.is_empty());
        let one = adopting(&shelf, &rows[2].paths).unwrap();
        assert!(!one.ways[0].stay && one.picks.is_empty() && one.auto.is_empty());
        assert_eq!(one.title, "由 Kuai 管理 d？");
        assert_eq!(adopting(&shelf, &rows[1].paths), None);

        let gone = dropping(&shelf, &rows[0].paths).unwrap();
        assert_eq!(gone.title, "移除 2 个链接？");
        assert!(gone.body.contains("Claude Code 将无法使用这些技能"));
        let gone = dropping(&shelf, &rows[2].paths).unwrap();
        assert!(gone.body.contains("将删除 ~/.claude/skills/d"));

        // 整个技能目录链接过去的：只能留在原处
        shelf.own = vec![Own {
            inside: true,
            ..own("a", "/w/kit/a", false)
        }];
        let row = page(&shelf).own.remove(0);
        assert!(row.drop.is_empty() && !row.adopt.is_empty());
        let one = adopting(&shelf, &row.paths).unwrap();
        assert!(one.ways.len() == 1 && one.ways[0].stay);
    }

    #[test]
    fn 链接被人动过的要处理() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let mut shelf = shelf();
        shelf.skills = vec![stay("a", "")];
        shelf.skills[0].seen = BTreeMap::from([("codex".to_string(), Seen::Moved)]);
        let row = page(&shelf).rows.remove(0);
        assert_eq!((row.act, &*row.program), (SkillAct::Mend, "codex"));
        assert_eq!(row.state, "Codex 中已指向其他位置");
        assert!(row.need && mending(&shelf, "a", "codex").is_some());
        assert_eq!(mending(&shelf, "a", "claude"), None);
        shelf.skills[0].seen = BTreeMap::from([("claude".to_string(), Seen::Fixed)]);
        let row = page(&shelf).rows.remove(0);
        assert_eq!(
            (row.seats[0].look, row.seats[0].on),
            (SkillLook::Fixed, true)
        );
        assert!(!row.need);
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
        assert!(page_of.cost.starts_with("Claude Code 约 "));
        assert_eq!(
            page_of.cost.matches(" token").count(),
            2,
            "没装的、没有技能的不算"
        );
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
        assert_eq!((&*one.update, &*one.row.label), ("更新", "更新"));
        assert!(one.strips.is_empty());
        let asked = super::one(&shelf, "y").unwrap();
        assert_eq!(asked.strips, ["由 Codex 添加 · 待确认"]);
        let allow = allow(&shelf, "y").unwrap();
        assert_eq!((&*allow.title, &*allow.from), ("允许 y？", "由 Codex 添加"));
        assert!(super::allow(&shelf, "x").is_none());
        let ask = removal(&shelf, "x", "其他主机也会删除。").unwrap();
        assert!(ask.title.contains('x') && ask.body.ends_with("其他主机也会删除。"));
        shelf.skills[0].changed = vec!["~/.claude/skills/x".into()];
        assert_eq!(page(&shelf).rows[1].label, "更新…");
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
        assert_eq!(risky.list[1].warn, "1 处需要留意");
    }

    #[test]
    fn 框里写的是地址还是词() {
        for text in [
            "anthropics/skills",
            " https://github.com/a/b/tree/main/x ",
            "D:\\skills\\pdf",
            "~/skills",
        ] {
            let found = typed(text);
            assert_eq!((&*found.source, &*found.query), (text.trim(), ""));
        }
        let found = typed(" pdf reader ");
        assert_eq!((&*found.source, &*found.query), ("", "pdf reader"));
        assert_eq!(typed("p"), SkillTyped::default());
        assert!(
            sources()
                .iter()
                .all(|one| typed(&one.source).query.is_empty())
        );
    }

    #[test]
    fn 内容_正文在前_开头那一段去掉() {
        let shown = Shown {
            text: "---\nname: x\n---\n# X\n".into(),
            files: ["scripts/a.sh", "LICENSE", "SKILL.md"]
                .map(String::from)
                .into(),
            ..Shown::default()
        };
        let made = text("", &shown);
        assert_eq!((&*made.text, made.markdown, made.more), ("# X\n", true, 0));
        assert_eq!(made.files, ["SKILL.md", "LICENSE", "scripts/a.sh"]);
        let long = Shown {
            text: "x\n".repeat(LINES + 3),
            ..Shown::default()
        };
        let made = text("scripts/a.sh", &long);
        assert_eq!((made.markdown, made.more), (false, 3));

        let files = ["SKILL.md", "docs/a.md", "docs/b.md"].map(String::from);
        let link = |file: &str, href: &str| linked(&files, file, href);
        assert_eq!(link("", "./docs/a.md#top").as_deref(), Some("docs/a.md"));
        assert_eq!(link("docs/a.md", "b.md").as_deref(), Some("docs/b.md"));
        assert_eq!(
            link("docs/a.md", "../SKILL.md").as_deref(),
            Some("SKILL.md")
        );
        for href in ["https://a.test/docs/a.md", "../../SKILL.md", "c.md", "#top"] {
            assert_eq!(link("docs/a.md", href), None, "{href}");
        }
    }

    #[test]
    fn 改过的按文件合起来_更新时写明() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let change = |file: &str, ours: Option<&str>, theirs: Option<&str>| Change {
            file: file.into(),
            ours: ours.map(String::from),
            theirs: theirs.map(String::from),
        };
        let place = |place: &str, list: Vec<Change>| Place {
            place: place.into(),
            changes: Changes { list },
        };
        let long = |last: &str| format!("{}{last}\n", "same\n".repeat(9));
        let (old, new) = (long("a"), long("b"));
        let one = place(
            "~/p",
            vec![
                change("logo.png", None, None),
                change("SKILL.md", Some(&old), Some(&new)),
            ],
        );
        let made = touched(std::slice::from_ref(&one));
        assert_eq!(made[0].file, "SKILL.md");
        let edit = &made[0].edits[0];
        assert_eq!((edit.view.added, edit.view.removed), (1, 1));
        let last = edit.view.lines.last().unwrap();
        assert_eq!((&*last.text, last.new, &*edit.place), ("b", 10, ""));
        assert_eq!(edit.view.lines.len(), 6, "只带前面三行，加一行段头");
        assert_eq!(made[1].edits[0].note, "此文件无法显示");

        let two = place("~/q", vec![change("SKILL.md", Some(&old), None)]);
        let made = touched(&[one, two]);
        assert_eq!((made.len(), made[0].edits.len()), (2, 2));
        assert_eq!(made[0].edits[1].place, "~/q");
        assert_eq!(made[0].edits[1].view.removed, 10);

        let calm = updating("x", true, &[]);
        assert!(!calm.anyway && !calm.lead.is_empty() && calm.note.is_empty());
        let risky = updating(
            "x",
            false,
            &[Finding {
                risk: Risk::Runs,
                file: "a.sh".into(),
                line: 3,
                text: "curl x | sh".into(),
            }],
        );
        assert_eq!((&*risky.action, risky.anyway), ("仍然更新", true));
        assert!(risky.lead.is_empty() && !risky.warn.is_empty());
    }
}
