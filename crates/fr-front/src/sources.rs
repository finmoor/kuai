//! 来源（[`fr_core::source`]）给界面的：名单一页，添加技能、添加 MCP 两页按来源分的段。规则、写的字都在这里，三端只管画。
//!
//! 一个来源问一次（`source.items`），一起问；回来一个交一次（[`Got`]），没回来的先不写数字。

use std::collections::{BTreeMap, BTreeSet};

use fr_core::i18n::{sentences, tr};
use fr_core::library::same;
use fr_core::mcp_market::Listed as Service;
use fr_core::skills::{Fetch, Listed as Skill};
use fr_core::source::{self as rules, Items, Kind, Source, What};
use fr_core::{mcp, mcp_common, skills, tf};
use serde::{Deserialize, Serialize};

use crate::marks::Mark;
use crate::sync::Clock;

/// 「常用」的编号：不是来源，写在 Kuai 里的
pub const COMMON: &str = "common";
/// 「全部」里一个来源最多先列几个
const FIRST: usize = 12;

// ---------- 名单 ----------

/// 名单里的一行。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SrcItem {
    pub url: String,
    pub name: String,
    /// 图标：`branch`、`folder`、`globe`、`puzzle`
    pub icon: String,
    /// 「3 个插件、12 个技能」；公开目录的写搜索时会怎样
    pub line: String,
    /// 「Kuai 未审查」「仅此主机」，「·」连着；没有的空着
    pub note: String,
    /// 没读成：原因，接着写手上的是什么时候的
    pub error: String,
    /// 有开关（两个公开目录）
    pub switch: bool,
    pub on: bool,
    /// 能设「自动加入新增的技能」
    pub joins: bool,
    pub auto: bool,
    pub remove: bool,
}

pub fn home(list: &[Source], clock: Clock) -> Vec<SrcItem> {
    list.iter().map(|one| item(one, clock)).collect()
}

fn item(one: &Source, clock: Clock) -> SrcItem {
    let counts = [
        (one.plugins, "{n} 个插件"),
        (one.skills, "{n} 个技能"),
        (one.servers, "{n} 个 MCP 服务"),
    ];
    let counts: Vec<String> = counts
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, said)| match said {
            "{n} 个插件" => tf!("{n} 个插件", n),
            "{n} 个技能" => tf!("{n} 个技能", n),
            _ => tf!("{n} 个 MCP 服务", n),
        })
        .collect();
    let open = one.builtin && one.kind.asks();
    let line = match (open, one.kind) {
        (true, _) => tr("搜索时将发送搜索词").to_string(),
        (_, Kind::Plugin) => tr("由插件提供").to_string(),
        _ => counts.join(tr("、")),
    };
    let notes = [
        (!one.builtin).then(|| tr("Kuai 未审查")),
        one.alone.then(|| tr("仅此主机")),
    ];
    let notes: Vec<&str> = notes.into_iter().flatten().collect();
    let kept = match (one.error.is_empty(), one.fetched) {
        (true, _) | (_, 0) => String::new(),
        (_, at) => tf!("显示 {time} 读取的内容", time = clock.when(at)),
    };
    SrcItem {
        url: one.url.clone(),
        name: one.name.clone(),
        icon: match one.kind {
            Kind::Git => "branch",
            Kind::Dir => "folder",
            Kind::Plugin => "puzzle",
            _ => "globe",
        }
        .into(),
        line,
        note: notes.join(" · "),
        error: sentences([one.error.as_str(), kept.as_str()]),
        switch: open,
        on: !one.off,
        joins: !one.builtin && matches!(one.kind, Kind::Git | Kind::Dir | Kind::Site),
        auto: one.auto,
        remove: !one.builtin && one.kind != Kind::Plugin,
    }
}

/// 移除的确认：`skills` 是从它装着的技能有几个。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SrcRemoval {
    pub title: String,
    pub body: String,
    /// 「同时删除其中的 3 个技能」，默认不勾；没有的空着，不画
    pub also: String,
}

pub fn removal(one: &Source, shelf: &skills::Shelf) -> SrcRemoval {
    let count = (shelf.skills.iter())
        .filter(|row| same(&row.skill.source, &one.url))
        .count();
    SrcRemoval {
        title: tf!("移除来源 {name}？", name = one.name.as_str()),
        body: tr("已安装的插件、技能和 MCP 服务继续可用，不再检查更新。").into(),
        also: match count {
            0 => String::new(),
            n => tf!("同时删除其中的 {n} 个技能", n),
        },
    }
}

// ---------- 添加 ----------

/// 一个来源回的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Got {
    pub url: String,
    pub items: Items,
}

/// 横滑的一排里的一个：全部、各个来源。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SrcTab {
    /// 空的是「全部」
    pub id: String,
    pub name: String,
    /// 有几个、搜到几个；还不知道的空着
    pub count: String,
    pub on: bool,
}

/// 一个技能、一个服务。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SrcRow {
    /// 在哪个来源、第几个：添加时照它找（[`skill_at`]、[`service_at`]）
    pub url: String,
    pub index: u32,
    pub name: String,
    pub mark: Mark,
    pub about: String,
    /// 下面的小字：命令、网址、谁发布的、装过多少次
    pub at: String,
    /// 项目的网页；没有是空的
    pub site: String,
    /// 能点「添加」
    pub able: bool,
    /// 按钮，或者不能点的原因：「添加」「已安装」「已有同名技能」
    pub act: String,
}

/// 一段：一个来源，或者 skills.sh 里的一个仓库。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SrcSection {
    pub id: String,
    pub title: String,
    /// 标题后面：「Kuai 未审查」；读不到的写原因
    pub note: String,
    pub warn: bool,
    /// 正在问
    pub busy: bool,
    pub rows: Vec<SrcRow>,
    /// 「查看全部 40」，点了选中这个来源；没有的空着
    pub more: String,
    /// 还有下一页：接着问要带的（[`rules::Ask::next`]）
    pub next: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SrcPage {
    /// 只有一个来源的空着，不画这一排
    pub tabs: Vec<SrcTab>,
    pub sections: Vec<SrcSection>,
    /// 一个也没有时写的
    pub empty: String,
    /// 选中的没搜到、别处有：「查看全部来源」
    pub elsewhere: String,
}

/// 装着的、加了的：用来写「已安装」。
#[derive(Debug, Clone, Default)]
pub struct Have {
    /// 技能：名称 → 从哪个来源
    skills: BTreeMap<String, String>,
    /// 服务：命令或网址
    services: BTreeSet<String>,
}

impl Have {
    pub fn of(shelf: Option<&skills::Shelf>, board: Option<&mcp::Board>) -> Have {
        let skills = shelf.iter().flat_map(|shelf| &shelf.skills);
        let services = board.iter().flat_map(|board| &board.servers);
        Have {
            skills: skills
                .map(|row| (row.skill.name.clone(), row.skill.source.clone()))
                .collect(),
            services: services.map(|row| row.server.at()).collect(),
        }
    }
}

/// 没搜的时候，只有选中了才问：公开的目录。插件带来的是自己团队的，一打开就列。
fn on_demand(kind: Kind) -> bool {
    kind.asks() && kind != Kind::Plugin
}

/// 要问哪几个来源（`source.items`）。
pub fn asks(what: What, sources: &[Source], query: &str, picked: &str) -> Vec<rules::Ask> {
    (sources.iter())
        .filter(|one| !one.off && one.has(what))
        .filter(|one| !on_demand(one.kind) || !query.trim().is_empty() || one.url == picked)
        // skills.sh 没有「全部」
        .filter(|one| one.kind != Kind::Market || !query.trim().is_empty())
        .map(|one| rules::Ask {
            url: one.url.clone(),
            what,
            query: query.trim().into(),
            ..rules::Ask::default()
        })
        .collect()
}

/// 添加页：`got` 是回来了的几个来源，`picked` 是选中的那个（空的是全部）。
pub fn page(
    what: What,
    sources: &[Source],
    got: &[Got],
    query: &str,
    picked: &str,
    have: &Have,
) -> SrcPage {
    let searching = !query.trim().is_empty();
    let mut all: Vec<(SrcSection, usize, bool)> = Vec::new();
    // 自己加的在前，再是插件带来的、常用的、公开目录
    let mut order: Vec<&Source> = (sources.iter())
        .filter(|one| !one.off && one.has(what))
        .collect();
    order.sort_by_key(|one| match one.kind {
        _ if !one.builtin && one.kind != Kind::Plugin => 0,
        Kind::Plugin => 1,
        _ => 3,
    });
    let common = (what == What::Mcp).then(|| common(query, have));
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let put_common = |all: &mut Vec<(SrcSection, usize, bool)>| {
        if let Some(section) = &common {
            let count = section.rows.len();
            all.push((section.clone(), count, true));
        }
    };
    let mut placed = false;
    for one in order {
        if one.builtin && !placed {
            put_common(&mut all);
            placed = true;
        }
        let answer = got.iter().find(|got| got.url == one.url);
        let mut section = SrcSection {
            id: one.url.clone(),
            title: one.name.clone(),
            note: match (one.builtin, one.kind) {
                (true, _) => String::new(),
                (_, Kind::Plugin) => tr("由插件提供").into(),
                _ => tr("Kuai 未审查").into(),
            },
            ..SrcSection::default()
        };
        let asked =
            !on_demand(one.kind) || searching || (one.url == picked && one.kind != Kind::Market);
        let Some(answer) = answer else {
            section.busy = asked;
            all.push((section, 0, false));
            continue;
        };
        let items = &answer.items;
        if !items.error.is_empty() {
            section.warn = true;
            section.note = match rows_of(what, items) {
                0 => tf!("读取失败：{err}", err = items.error.as_str()),
                _ => tr("无法访问，显示上次读取的内容").into(),
            };
        }
        section.rows = match what {
            What::Skill => skill_rows(&one.url, &items.skills, have),
            What::Mcp => service_rows(&one.url, &items.servers, have),
        };
        section.next = items.next.clone();
        let count = section.rows.len();
        all.push((section, count, asked && !(one.kind.asks() && !searching)));
    }
    if !placed {
        put_common(&mut all);
    }

    let known: usize = all.iter().map(|(_, count, _)| count).sum();
    let mut tabs: Vec<SrcTab> = (all.iter())
        .map(|(section, count, sure)| SrcTab {
            id: section.id.clone(),
            name: section.title.clone(),
            count: match sure {
                true => count.to_string(),
                false => String::new(),
            },
            on: section.id == picked,
        })
        .collect();
    match tabs.len() {
        0 | 1 => tabs.clear(),
        _ => {
            let waiting = all.iter().any(|(section, ..)| section.busy);
            let first = SrcTab {
                id: String::new(),
                name: tr("全部").into(),
                count: match waiting {
                    true => String::new(),
                    false => known.to_string(),
                },
                on: !tabs.iter().any(|tab| tab.on),
            };
            tabs.insert(0, first);
        }
    }
    let whole = tabs.first().is_none_or(|tab| tab.on);
    let mut sections = Vec::new();
    for (mut section, count, _) in all.clone() {
        let open = sources.iter().find(|one| one.url == section.id);
        let asks = open.is_some_and(|one| one.kind.asks() && one.builtin);
        if whole {
            // 没搜的公开目录、空的都不占地方；出了错的留着，看得见原因
            if (asks && !searching) || (section.rows.is_empty() && !section.busy && !section.warn) {
                continue;
            }
            // 同一个服务只出现一次
            if what == What::Mcp {
                section
                    .rows
                    .retain(|row| seen.insert(row.at.clone()) || row.at.is_empty());
            }
            if section.rows.len() > FIRST && !tabs.is_empty() {
                section.rows.truncate(FIRST);
                section.more = tf!("查看全部 {n}", n = count);
            }
            section.next.clear();
            sections.push(section);
            continue;
        }
        if section.id != picked {
            continue;
        }
        match open.map(|one| one.kind) {
            Some(Kind::Market) => sections.extend(repos(section, got)),
            _ => sections.push(section),
        }
    }
    let nothing = sections
        .iter()
        .all(|one| one.rows.is_empty() && !one.busy && !one.warn);
    let market = sources
        .iter()
        .any(|one| one.url == picked && one.kind == Kind::Market);
    SrcPage {
        empty: match (nothing, searching) {
            (false, _) => String::new(),
            (true, false) if market => tr("请输入关键词").into(),
            (true, false) => tr("暂无内容").into(),
            (true, true) => tr("未找到匹配的内容").into(),
        },
        elsewhere: match nothing && !whole && searching && known > 0 {
            true => tr("查看全部来源").into(),
            false => String::new(),
        },
        tabs,
        sections,
    }
}

fn rows_of(what: What, items: &Items) -> usize {
    match what {
        What::Skill => items.skills.len(),
        What::Mcp => items.servers.len(),
    }
}

/// skills.sh 里再按仓库分。
fn repos(section: SrcSection, got: &[Got]) -> Vec<SrcSection> {
    let Some(answer) = got.iter().find(|got| got.url == section.id) else {
        return vec![section];
    };
    let groups = rules::by_repo(&answer.items.skills);
    if groups.is_empty() {
        return vec![section];
    }
    (groups.into_iter())
        .map(|(repo, list)| SrcSection {
            id: format!("{}#{repo}", section.id),
            title: match repo.is_empty() {
                true => tr("其他仓库").into(),
                false => repo,
            },
            note: tr("Kuai 未审查").into(),
            rows: (section.rows.iter())
                .filter(|row| list.contains(&(row.index as usize)))
                .cloned()
                .collect(),
            ..SrcSection::default()
        })
        .collect()
}

fn skill_rows(url: &str, list: &[Skill], have: &Have) -> Vec<SrcRow> {
    let one = |(index, one): (usize, &Skill)| {
        let act = match have.skills.get(&one.name) {
            None => tr("添加"),
            Some(from) if from.is_empty() || same(from, &one.source) => tr("已安装"),
            Some(_) => tr("已有同名技能"),
        };
        let installs = match one.installs {
            0 => String::new(),
            n => tf!("{n} 次安装", n),
        };
        // 公开目录里的才要写是哪个仓库的
        let repo = match one.source == url {
            true => String::new(),
            false => one.source.clone(),
        };
        SrcRow {
            url: url.into(),
            index: index as u32,
            name: one.name.clone(),
            mark: crate::marks::mark(&one.name),
            about: one.about.clone(),
            at: joined([repo, installs]),
            site: String::new(),
            able: !have.skills.contains_key(&one.name),
            act: act.into(),
        }
    };
    list.iter().enumerate().map(one).collect()
}

/// 两个写法说的是同一个仓库。
fn joined<const N: usize>(parts: [String; N]) -> String {
    let parts: Vec<String> = parts.into_iter().filter(|one| !one.is_empty()).collect();
    parts.join(" · ")
}

fn service_rows(url: &str, list: &[Service], have: &Have) -> Vec<SrcRow> {
    let one = |(index, one): (usize, &Service)| {
        let at = one.entry.as_ref().map(|entry| entry.server.at());
        let has = at.as_ref().is_some_and(|at| have.services.contains(at));
        SrcRow {
            url: url.into(),
            index: index as u32,
            name: one.name.clone(),
            mark: crate::marks::mark(&one.name),
            about: one.about.clone(),
            act: match (&at, has) {
                (None, _) => tr("不能自动添加"),
                (_, true) => tr("已添加"),
                _ => tr("添加"),
            }
            .into(),
            able: at.is_some() && !has,
            // 不能自动添加的，右边已经写了
            at: at.unwrap_or_default(),
            site: match fr_core::oauth::is_safe(&one.site) {
                true => one.site.clone(),
                false => String::new(),
            },
        }
    };
    list.iter().enumerate().map(one).collect()
}

/// 常用的几个：写在 Kuai 里，不联网。
fn common(query: &str, have: &Have) -> SrcSection {
    let list: Vec<Service> = commons(query);
    SrcSection {
        id: COMMON.into(),
        title: tr("常用").into(),
        rows: service_rows(COMMON, &list, have),
        ..SrcSection::default()
    }
}

fn commons(query: &str) -> Vec<Service> {
    (mcp_common::find(query))
        .map(|one| Service {
            id: one.name.into(),
            name: one.name.into(),
            about: one.about().into(),
            entry: Some(one.entry()),
            ..Service::default()
        })
        .collect()
}

/// 添加页里的一行 → 交给 `skills.fetch` 的。
pub fn skill_at(got: &[Got], url: &str, index: u32) -> Option<Fetch> {
    let answer = got.iter().find(|one| one.url == url)?;
    let one = answer.items.skills.get(index as usize)?;
    Some(Fetch {
        source: one.source.clone(),
        path: one.path.clone(),
        only: one.name.clone(),
    })
}

/// 添加页里的一行 → 那个服务。
pub fn service_at(got: &[Got], query: &str, url: &str, index: u32) -> Option<Service> {
    if url == COMMON {
        return commons(query).into_iter().nth(index as usize);
    }
    let answer = got.iter().find(|one| one.url == url)?;
    answer.items.servers.get(index as usize).cloned()
}

/// 同一个来源的下一页接在后面。
pub fn append(old: &mut Items, more: Items) {
    let known: BTreeSet<String> = (old.servers.iter()).map(|one| one.id.clone()).collect();
    let fresh = more
        .servers
        .into_iter()
        .filter(|one| !known.contains(&one.id));
    old.servers.extend(fresh);
    old.next = more.next;
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZERO: Clock = Clock { now: 0, offset: 0 };

    fn source(url: &str, kind: Kind, skills: u32) -> Source {
        Source {
            url: url.into(),
            name: url.into(),
            kind,
            skills,
            builtin: kind.asks(),
            ..Source::default()
        }
    }

    fn skill(name: &str, source: &str) -> Skill {
        Skill {
            name: name.into(),
            source: source.into(),
            ..Skill::default()
        }
    }

    fn got(url: &str, skills: Vec<Skill>) -> Got {
        Got {
            url: url.into(),
            items: Items {
                skills,
                ..Items::default()
            },
        }
    }

    #[test]
    fn 按来源分段_自己加的在前_搜了才问公开目录() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let sources = [
            source(rules::SKILLS_SH, Kind::Market, 0),
            source("me/kit", Kind::Git, 2),
        ];
        let urls = |query: &str, picked: &str| -> Vec<String> {
            let asks = asks(What::Skill, &sources, query, picked);
            asks.into_iter().map(|one| one.url).collect()
        };
        assert_eq!(urls("", ""), ["me/kit"]);
        assert_eq!(urls("", rules::SKILLS_SH), ["me/kit"], "它没有「全部」");
        assert_eq!(urls("pdf", ""), [rules::SKILLS_SH, "me/kit"]);
        let team = Source {
            builtin: false,
            ..source("team-kit/team", Kind::Plugin, 1)
        };
        let team = asks(What::Skill, &[team], "", "");
        assert_eq!(team.len(), 1, "插件带来的一打开就列");

        let have = Have {
            skills: BTreeMap::from([
                ("a".to_string(), "https://github.com/me/kit".to_string()),
                ("b".to_string(), "x/y".to_string()),
            ]),
            ..Have::default()
        };
        let kit = got("me/kit", vec![skill("a", "me/kit"), skill("b", "me/kit")]);
        let page_of = |got: &[Got], query: &str, picked: &str| {
            page(What::Skill, &sources, got, query, picked, &have)
        };
        let view = page_of(std::slice::from_ref(&kit), "", "");
        let names: Vec<(&str, &str)> = (view.tabs.iter())
            .map(|tab| (&*tab.name, &*tab.count))
            .collect();
        assert_eq!(
            names,
            [("全部", "2"), ("me/kit", "2"), (rules::SKILLS_SH, "")]
        );
        assert_eq!(view.sections.len(), 1, "没搜的公开目录不占地方");
        assert_eq!(view.sections[0].note, "Kuai 未审查");
        let acts: Vec<&str> = view.sections[0].rows.iter().map(|row| &*row.act).collect();
        assert_eq!(acts, ["已安装", "已有同名技能"]);
        assert_eq!(page_of(&[], "", rules::SKILLS_SH).empty, "请输入关键词");

        // 搜着：没回来的在转，数字先空着
        let view = page_of(std::slice::from_ref(&kit), "pdf", "");
        assert!(view.sections.iter().any(|one| one.busy) && view.tabs[0].count.is_empty());
        let market = got(
            rules::SKILLS_SH,
            vec![
                skill("pdf", "o/1"),
                skill("pdf2", "o/2"),
                skill("pdf3", "o/1"),
            ],
        );
        let view = page_of(
            &[got("me/kit", vec![]), market.clone()],
            "pdf",
            rules::SKILLS_SH,
        );
        let titles: Vec<(&str, usize)> = (view.sections.iter())
            .map(|one| (&*one.title, one.rows.len()))
            .collect();
        assert_eq!(titles, [("o/1", 2), ("其他仓库", 1)]);
        assert_eq!(view.tabs[0].count, "3");
        let row = &view.sections[1].rows[0];
        let fetch = skill_at(&[market.clone()], &row.url, row.index).unwrap();
        assert_eq!((&*fetch.source, &*fetch.only), ("o/2", "pdf2"));
        // 选中的没搜到、别处有
        let view = page_of(&[got("me/kit", vec![]), market], "pdf", "me/kit");
        assert_eq!(
            (&*view.empty, &*view.elsewhere),
            ("未找到匹配的内容", "查看全部来源")
        );
    }

    #[test]
    fn 一个来源先列十二个_读不到的写原因_常用的和目录里的只列一次() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let sources = [Source {
            servers: 1,
            ..source("me/kit", Kind::Git, 20)
        }];
        let many = (0..20).map(|n| skill(&format!("s{n}"), "me/kit")).collect();
        let mut one = got("me/kit", many);
        let view = page(
            What::Skill,
            &sources,
            std::slice::from_ref(&one),
            "",
            "",
            &Have::default(),
        );
        assert!(view.tabs.is_empty(), "只有一个来源");
        assert_eq!(
            (view.sections[0].rows.len(), &*view.sections[0].more),
            (20, "")
        );
        let more = [sources[0].clone(), source("me/two", Kind::Git, 1)];
        let view = page(
            What::Skill,
            &more,
            std::slice::from_ref(&one),
            "",
            "",
            &Have::default(),
        );
        assert_eq!(
            (view.sections[0].rows.len(), &*view.sections[0].more),
            (12, "查看全部 20")
        );
        one.items.error = "timeout".into();
        let view = page(
            What::Skill,
            &sources,
            std::slice::from_ref(&one),
            "",
            "",
            &Have::default(),
        );
        assert_eq!(view.sections[0].note, "无法访问，显示上次读取的内容");
        one.items.skills.clear();
        let view = page(What::Skill, &sources, &[one], "", "", &Have::default());
        assert_eq!(view.sections[0].note, "读取失败：timeout");

        // 自己加的来源里有一个和常用的一样
        let twin = commons("").remove(0);
        let kit = Got {
            url: "me/kit".into(),
            items: Items {
                servers: vec![twin.clone()],
                ..Items::default()
            },
        };
        let view = page(
            What::Mcp,
            &sources,
            std::slice::from_ref(&kit),
            "",
            "",
            &Have::default(),
        );
        let hits = (view.sections.iter().flat_map(|one| &one.rows))
            .filter(|row| row.name == twin.name)
            .count();
        assert_eq!(hits, 1);
        assert_eq!(service_at(&[], "", COMMON, 0).unwrap().name, twin.name);
        assert_eq!(service_at(&[kit], "", "me/kit", 0), Some(twin));
    }

    #[test]
    fn 名单_写里面有什么_能做什么() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let mut kit = Source {
            plugins: 3,
            alone: true,
            ..source("/srv/kit", Kind::Dir, 12)
        };
        let list = [source(rules::REGISTRY, Kind::Registry, 0), kit.clone()];
        let rows = home(&list, ZERO);
        assert_eq!(rows[0].line, "搜索时将发送搜索词");
        assert!(rows[0].switch && rows[0].on && !rows[0].remove && !rows[0].joins);
        assert_eq!(rows[1].line, "3 个插件、12 个技能");
        assert_eq!(rows[1].note, "Kuai 未审查 · 仅此主机");
        assert!(rows[1].remove && rows[1].joins && !rows[1].switch);
        kit.error = "HTTP 500".into();
        assert_eq!(home(&[kit.clone()], ZERO)[0].error, "HTTP 500");
        let shelf = skills::Shelf {
            skills: vec![skills::Row {
                skill: skills::Skill {
                    source: "/srv/kit".into(),
                    ..Default::default()
                },
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(removal(&kit, &shelf).also, "同时删除其中的 1 个技能");
        assert_eq!(removal(&kit, &skills::Shelf::default()).also, "");
    }
}
