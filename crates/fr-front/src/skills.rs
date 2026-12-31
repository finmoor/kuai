//! 「管理此主机 → 技能」：主机给的 [`Shelf`] 写成界面上的字，三端共用。规则在 [`fr_core::skills`]。
//!
//! 同 MCP 页：各个改动都回整份新的 [`Shelf`]，页面拿到就整个重画，这里不记状态。

use fr_core::agent::{EditOp, Hunk, counts};
use fr_core::i18n::tr;
use fr_core::ledger::SKILL;
use fr_core::program::Program;
use fr_core::skills::{
    self, BUILTIN, Change, Changes, FILE, Fetched, Finding, From, Market, Own, Row, Seen, Shelf,
    Shown,
};
use fr_core::tf;
use serde::{Deserialize, Serialize};

use crate::chat::{FileView, file_diff};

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
    /// 按钮上写的：「确认…」「更新」，要先看本地改过的是「更新…」
    pub label: String,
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
    let (state, warn, act) = if let Some(asked) = &skill.asked {
        let by = asked_by(shelf, asked);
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
        label: match act {
            SkillAct::None => "",
            SkillAct::Allow => tr("确认…"),
            SkillAct::Update => update_label(row),
            SkillAct::Changes => tr("查看更改"),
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
    let cost: Vec<String> = (shelf.programs.iter())
        .filter(|one| one.there)
        .map(cost)
        .collect();
    SkillPage {
        newer: rows
            .iter()
            .filter(|row| row.act == SkillAct::Update)
            .count() as u32,
        rows,
        own: shelf.own.iter().map(own).collect(),
        cost: cost.join(" · "),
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

/// 同步的账上它叫什么：问「别的主机跟不跟着删」用。
pub fn sync_key(name: &str) -> String {
    format!("{SKILL}:{name}")
}

/// 删除。`also` 是别的主机跟着删的那一句（[`fr_core::sync_view::also_gone`]），只在这台的是空的。
pub fn removal(shelf: &Shelf, name: &str, also: &str) -> Option<SkillAsk> {
    let found = shelf.skills.iter().find(|row| row.skill.name == name)?;
    let mut body = vec![tr("将从各程序的技能目录中移除。此操作无法撤销。").to_string()];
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
    pub mark: String,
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SkillSource {
    /// 交给 `skills.fetch`
    pub source: String,
    pub by: String,
    pub mark: String,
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
    /// 拿去搜的词：交给 `skills.market`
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
        assert!(page_of.cost.starts_with("Claude Code 约 "));
        assert_eq!(page_of.cost.matches(" token").count(), 3, "没装的不算");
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
        assert_eq!(risky.list[1].warn, "1 处需要留意");
        let listed = Market {
            list: vec![Listed {
                name: "x".into(),
                source: "a/b".into(),
                installs: 12,
            }],
        };
        assert!(market(&shelf(), &listed)[0].has);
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
