//! 「插件」页的插件库和介绍：目录（`plugin.store.list`）、装着的（`plugin.list`）、这一端正在装的合起来，
//! 一行一行写成字。先问一句的几个对话框（更新、停用、卸载）也在这里，各端只管画。

use fr_core::i18n::tr;
use fr_core::library::{BRANCH, Intro, Listed, Listing, os_name};
use fr_core::offers::{self, Offer};
use fr_core::plugins::{Plugin, Plugins, State, Using, program_name};
use fr_core::schedule::Wall;
use fr_core::task_text;
use fr_core::tf;

/// 这一端正在装、正在更新的，和刚才没装成的。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct StoreWork {
    pub name: String,
    /// 更新装着的；不是的是在装
    pub update: bool,
    /// 没成的原因；空的是正在做
    pub error: String,
}

/// 看的是哪台主机、现在几点。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct StoreHere {
    /// 主机的系统：`windows`、`linux`、`macos`
    pub os: String,
    /// 1970 年以来的毫秒数
    pub now: u64,
    /// 比世界时早几分钟
    pub zone: i32,
}

impl StoreHere {
    fn wall(&self, at: u64) -> Wall {
        Wall::from_minutes((at / 60_000) as i64 + i64::from(self.zone))
    }

    /// 某一刻：「今天 09:12」。
    fn when(&self, at: u64) -> String {
        task_text::when(&self.wall(at), &self.wall(self.now))
    }
}

/// 右边那一格：能点的是按钮，不能点的只写字。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct StoreAct {
    /// 点了做什么：`install`、`update`、`enable`（先确认）；空的不是按钮
    pub act: String,
    /// 写的字；空的这一格空着
    pub label: String,
    /// 主按钮
    pub primary: bool,
    /// 只写字的：`busy` 转圈，`ok` 打勾，`bad` 红的
    pub tone: String,
    /// 悬停看的
    pub tip: String,
}

impl StoreAct {
    fn button(act: &str, label: &str, primary: bool) -> StoreAct {
        StoreAct {
            act: act.to_string(),
            label: label.to_string(),
            primary,
            ..StoreAct::default()
        }
    }

    fn says(label: impl Into<String>, tone: &str, tip: String) -> StoreAct {
        StoreAct {
            label: label.into(),
            tone: tone.to_string(),
            tip,
            ..StoreAct::default()
        }
    }
}

/// 目录里的一行。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct StoreRow {
    pub name: String,
    pub version: String,
    /// 图标的名字（[`fr_core::view::ICONS`]）
    pub icon: String,
    /// 一句介绍；没装成的是原因
    pub about: String,
    pub failed: bool,
    /// 提供的几种，「、」连着
    pub kinds: String,
    pub act: StoreAct,
}

/// 筛选的一项：「全部」和各个用途。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct StoreTag {
    /// 「全部」是空的
    pub id: String,
    pub label: String,
    /// 目录里有几个，不看搜索的字
    pub count: u32,
}

/// 「插件库」。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct StoreView {
    pub tags: Vec<StoreTag>,
    pub rows: Vec<StoreRow>,
    /// 「今天 09:12 更新」；没读成过是空的
    pub fetched: String,
    /// 这次没读成、有上次的内容：列表上面的一条
    pub stale: String,
    /// 一次也没读成过的原因：不画列表
    pub failed: String,
    /// 一行也没有时写的
    pub empty: String,
}

/// 目录画成什么。`query` 是搜索的字，`tag` 是选着的用途（[`StoreTag::id`]）。
pub fn store_view(
    listing: &Listing,
    plugins: &Plugins,
    works: &[StoreWork],
    here: &StoreHere,
    query: &str,
    tag: &str,
) -> StoreView {
    let all = &listing.plugins;
    if all.is_empty() && !listing.error.is_empty() {
        return StoreView {
            failed: listing.error.clone(),
            ..StoreView::default()
        };
    }
    let within = |one: &Listed, tag: &str| {
        (one.item.offers.iter()).any(|given| offers::place(&given.kind) == tag)
    };
    let whole = StoreTag {
        id: String::new(),
        label: tr("全部").to_string(),
        count: all.len() as u32,
    };
    let places = (offers::PLACES.iter()).map(|place| StoreTag {
        id: place.to_string(),
        label: offers::place_label(place).to_string(),
        count: all.iter().filter(|one| within(one, place)).count() as u32,
    });
    let rows: Vec<StoreRow> = (all.iter())
        .filter(|one| (tag.is_empty() || within(one, tag)) && one.item.matches(query))
        .map(|one| row(one, plugins, works, here))
        .collect();
    let when = match listing.fetched {
        0 => String::new(),
        at => here.when(at),
    };
    StoreView {
        tags: [whole].into_iter().chain(places).collect(),
        fetched: match when.is_empty() || !listing.error.is_empty() {
            true => String::new(),
            false => tf!("{time} 更新", time = when.as_str()),
        },
        stale: match listing.error.is_empty() {
            true => String::new(),
            false => task_text::fit_host(
                tf!(
                    "更新失败：{err}。以下为 {time} 的内容。",
                    err = listing.error.as_str(),
                    time = when.as_str()
                ),
                &when,
            ),
        },
        failed: String::new(),
        empty: match (rows.is_empty(), all.is_empty()) {
            (true, true) => tr("暂无插件").to_string(),
            (true, false) => tr("未找到匹配的插件").to_string(),
            (false, _) => String::new(),
        },
        rows,
    }
}

fn row(one: &Listed, plugins: &Plugins, works: &[StoreWork], here: &StoreHere) -> StoreRow {
    let item = &one.item;
    let work = works.iter().find(|work| work.name == item.name);
    let failed = work.filter(|work| !work.error.is_empty());
    StoreRow {
        name: item.name.clone(),
        version: item.version.clone(),
        icon: icon(item.kinds().first().copied().unwrap_or_default()),
        about: match failed {
            Some(work) => said(work),
            None => item.about().to_string(),
        },
        failed: failed.is_some(),
        kinds: (item.kinds().iter())
            .map(|kind| offers::label(kind))
            .collect::<Vec<_>>()
            .join(tr("、")),
        act: match act(Some(one), named(plugins, &item.name), work, here) {
            // 装着、没什么要做的
            None => StoreAct::says(tr("已启用"), "ok", String::new()),
            Some(act) => act,
        },
    }
}

fn icon(kind: &str) -> String {
    offers::icon(kind).to_string()
}

/// 没成的写成一句。
fn said(work: &StoreWork) -> String {
    let err = work.error.as_str();
    match work.update {
        true => tf!("更新失败：{err}", err),
        false => tf!("安装失败：{err}", err),
    }
}

fn named<'a>(plugins: &'a Plugins, name: &str) -> Option<&'a Plugin> {
    plugins.plugins.iter().find(|plugin| plugin.name == name)
}

/// 右边给什么：没装的能装，装着的照它的状态。启用着、没有新版的没什么要做，是 None。
fn act(
    listed: Option<&Listed>,
    plugin: Option<&Plugin>,
    work: Option<&StoreWork>,
    here: &StoreHere,
) -> Option<StoreAct> {
    if let Some(work) = work.filter(|work| work.error.is_empty()) {
        let label = match work.update {
            true => tr("正在更新…"),
            false => tr("正在安装…"),
        };
        return Some(StoreAct::says(label, "busy", String::new()));
    }
    let Some(plugin) = plugin else {
        let blocked = listed.map_or("", |one| one.blocked.as_str());
        if !blocked.is_empty() {
            let os = os_name(&here.os);
            let other = listed
                .is_some_and(|one| !one.item.os.is_empty() && !one.item.os.contains(&here.os));
            let tip = match other && !here.os.is_empty() {
                true => tf!("{blocked}，此主机为 {os}", blocked, os),
                false => blocked.to_string(),
            };
            return Some(StoreAct::says(blocked, "", tip));
        }
        return Some(match work {
            Some(_) => StoreAct::button("install", tr("重试"), false),
            None => StoreAct::button("install", tr("安装"), false),
        });
    };
    match plugin.state {
        _ if plugin.builtin => None,
        State::Unconfirmed => Some(StoreAct::button("enable", tr("启用"), true)),
        State::Changed => Some(StoreAct::button("enable", tr("重新确认"), true)),
        _ if plugin.newer.is_some() => Some(StoreAct::button("update", tr("更新"), true)),
        State::Disabled => Some(StoreAct::button("enable", tr("启用"), false)),
        State::Broken => Some(StoreAct::says(tr("无法使用"), "bad", plugin.note.clone())),
        State::Enabled => None,
    }
}

/// 更新记录的一版。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct IntroRelease {
    pub version: String,
    pub date: String,
    pub items: Vec<String>,
}

/// 「提供」的一项。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct IntroGive {
    pub icon: String,
    /// 种类
    pub kind: String,
    pub name: String,
    /// 这一版认得；不认得的 `name` 写「此版本不支持」
    pub known: bool,
}

/// 「信息」的一项。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct IntroFact {
    pub name: String,
    pub value: String,
    /// 能点开的网址；没有是空的
    pub url: String,
    /// 用等宽字
    pub mono: bool,
}

/// 一个插件的介绍。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct IntroView {
    pub name: String,
    pub icon: String,
    /// 有新版的写「1.0.0 → 1.1.0」
    pub version: String,
    /// 名称后面的小牌「常驻」；不是的是空的
    pub resident: String,
    /// 装着的状态和颜色（同「已安装」那一行）；没装是空的
    pub state: String,
    pub tone: String,
    pub about: String,
    /// 右边的主按钮；没有要做的 `label` 是空的
    pub act: StoreAct,
    /// 装着：「设置」「更多操作」照「已安装」那一行
    pub installed: bool,
    /// 没装成、不能用的原因
    pub trouble: String,
    /// 开发模式的：多半写错了的几样
    pub wrong: Vec<String>,
    /// 说明（Markdown）；没有说明文件的是那句介绍
    pub readme: String,
    pub changes: Vec<IntroRelease>,
    pub gives: Vec<IntroGive>,
    /// 启用后能做什么
    pub points: Vec<String>,
    pub facts: Vec<IntroFact>,
}

/// 插件 `name` 的介绍画成什么；插件库里没有、也没装着的是 None。`intro` 是 `plugin.store.show` 回的，
/// 还没回来时先画别的。
pub fn intro_view(
    name: &str,
    listing: &Listing,
    plugins: &Plugins,
    works: &[StoreWork],
    here: &StoreHere,
    intro: Option<&Intro>,
) -> Option<IntroView> {
    let listed = listing.plugins.iter().find(|one| one.item.name == name);
    let plugin = named(plugins, name);
    if listed.is_none() && plugin.is_none() {
        return None;
    }
    let work = works.iter().find(|work| work.name == name);
    let shown = plugins.view().rows.into_iter().find(|row| row.name == name);
    let about = (plugin.map(Plugin::about).filter(|about| !about.is_empty()))
        .or(listed.map(|one| one.item.about()))
        .unwrap_or_default();
    let mut version = (plugin.map(|plugin| plugin.version.as_str()))
        .or(listed.map(|one| one.item.version.as_str()))
        .unwrap_or_default()
        .to_string();
    if let Some(newer) = plugin.and_then(|plugin| plugin.newer.as_deref())
        && !newer.is_empty()
    {
        version = format!("{version} → {newer}");
    }
    // 装着的照装着的那一份说；清单都读不了的照目录里的
    let whole = plugin.filter(|plugin| plugin.state != State::Broken || listed.is_none());
    let gives: Vec<IntroGive> = match (whole, listed) {
        (Some(plugin), _) => gives_of(plugin),
        (None, Some(one)) => (one.item.offers.iter())
            .map(|given| give(&given.kind, given.shown()))
            .collect(),
        (None, None) => Vec::new(),
    };
    let resident = whole.map_or(listed.is_some_and(|one| one.item.resident), |plugin| {
        plugin.resident
    });
    let failed = work.filter(|work| !work.error.is_empty()).map(said);
    let trouble = failed
        .or(plugin.map(|plugin| plugin.note.clone()))
        .unwrap_or_default();
    let mut act = act(listed, plugin, work, here).unwrap_or_default();
    // 「无法使用」已经写在名称后面了；没装的这里是主按钮
    if act.tone == "bad" {
        act = StoreAct::default();
    }
    act.primary |= act.act == "install";
    Some(IntroView {
        name: name.to_string(),
        icon: gives.first().map_or(icon(""), |give| give.icon.clone()),
        version,
        resident: match resident {
            true => tr("常驻").to_string(),
            false => String::new(),
        },
        state: shown
            .as_ref()
            .map_or(String::new(), |row| row.state.clone()),
        tone: shown.map_or("", |row| row.tone).to_string(),
        act,
        installed: plugin.is_some(),
        trouble,
        wrong: plugin.map_or(Vec::new(), |plugin| plugin.wrong.clone()),
        readme: (intro.map(|intro| intro.readme.clone()))
            .filter(|readme| !readme.trim().is_empty())
            .unwrap_or_else(|| about.to_string()),
        changes: (intro.iter())
            .flat_map(|intro| &intro.changes)
            .map(|one| IntroRelease {
                version: one.version.clone(),
                date: one.date.clone(),
                items: one.items.clone(),
            })
            .collect(),
        points: match (whole, listed) {
            (Some(plugin), _) => plugin.points(),
            (None, Some(one)) => one.item.points(),
            (None, None) => Vec::new(),
        },
        gives,
        facts: facts(listed, plugin, &listing.source),
        about: about.to_string(),
    })
}

fn give(kind: &str, name: &str) -> IntroGive {
    let known = !offers::place(kind).is_empty();
    IntroGive {
        icon: icon(kind),
        kind: offers::label(kind).to_string(),
        name: match known {
            true => name.to_string(),
            false => tr("此版本不支持").to_string(),
        },
        known,
    }
}

fn gives_of(plugin: &Plugin) -> Vec<IntroGive> {
    let program = match plugin.program_name.is_empty() {
        true => program_name(&plugin.program),
        false => plugin.program_name.clone(),
    };
    let program = (!plugin.program.is_empty()).then(|| give("agent", &program));
    let offers = plugin
        .offers
        .iter()
        .filter(|one| !one.what.kind().is_empty());
    (program.into_iter())
        .chain(offers.map(|one: &Offer| give(one.what.kind(), one.shown())))
        .chain(plugin.unknown.iter().map(|kind| give(kind, "")))
        .collect()
}

fn facts(listed: Option<&Listed>, plugin: Option<&Plugin>, library: &str) -> Vec<IntroFact> {
    let mut all = Vec::new();
    let mut add = |name: &str, value: String, url: String, mono: bool| {
        if !value.is_empty() {
            all.push(IntroFact {
                name: name.to_string(),
                value,
                url,
                mono,
            });
        }
    };
    if let Some(one) = listed {
        let all_of = |shown: String, rest: String| match shown.is_empty() {
            true => rest,
            false => shown,
        };
        let systems = ["windows", "linux", "macos"].map(os_name).join(tr("、"));
        let systems = all_of(one.item.os_shown(), systems);
        add(tr("系统"), systems, String::new(), false);
        let clients = [tr("电脑"), tr("网页"), tr("手机")].join(tr("、"));
        let clients = all_of(one.item.clients_shown(), clients);
        add(tr("客户端"), clients, String::new(), false);
    }
    let needs = (plugin.map(Plugin::needs))
        .filter(|needs| !needs.is_empty())
        .or(listed.map(|one| one.item.needs()))
        .unwrap_or_default();
    add(tr("需要"), needs.to_string(), String::new(), false);
    if let Some(one) = listed {
        add(tr("更新于"), one.item.updated.clone(), String::new(), false);
    }
    // 从别处装的写它自己的来源，不写插件库的
    let elsewhere = plugin.filter(|plugin| !plugin.store && !plugin.source_shown().is_empty());
    match (elsewhere, listed) {
        (Some(plugin), _) => {
            let url = Some(plugin.source.as_str()).filter(|url| url.starts_with("https://"));
            let url = url.unwrap_or_default().to_string();
            add(tr("来源"), plugin.source_shown(), url, true);
        }
        (None, Some(one)) if !library.is_empty() => {
            let web = library.starts_with("https://github.com/");
            let at = match web {
                true => format!("{library}/tree/{BRANCH}/{}", one.item.path),
                false => format!("{library}/{}", one.item.path),
            };
            let value = at.trim_start_matches("https://").to_string();
            let url = web.then_some(at).unwrap_or_default();
            add(tr("来源"), value, url, true);
        }
        _ => {}
    }
    if let Some(plugin) = plugin {
        add(tr("目录"), plugin.dir.clone(), String::new(), true);
    }
    all
}

/// 更新、停用、卸载前先问的一句。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct StoreAsk {
    pub title: String,
    pub body: String,
    /// 按钮上的字
    pub button: String,
}

/// 更新（`update`）、停用（`disable`）插件 `name` 前要不要先问：有开着的连接、页面才问，没有的直接做，
/// 是 None。
pub fn store_ask(plugins: &Plugins, name: &str, what: &str, using: &Using) -> Option<StoreAsk> {
    let closes = using_text(using);
    if closes.is_empty() {
        return None;
    }
    let ask = |title: String, body: String, button: &str| StoreAsk {
        title,
        body,
        button: button.to_string(),
    };
    Some(match what {
        "update" => {
            let plugin = named(plugins, name);
            let moves = plugin.and_then(|plugin| {
                let newer = plugin.newer.as_deref().filter(|newer| !newer.is_empty())?;
                Some(tf!(
                    "{old} → {newer}。",
                    old = plugin.version.as_str(),
                    newer
                ))
            });
            let mut body = moves.unwrap_or_default() + &closes;
            if !plugin.is_some_and(|plugin| plugin.dev) {
                body += tr("更新后需重新确认。");
            }
            ask(tf!("更新插件「{name}」？", name), body, tr("更新"))
        }
        _ => ask(tf!("停用插件「{name}」？", name), closes, tr("停用")),
    })
}

/// 开着的写成一句：「将断开 2 个连接：a、b。」；没有开着的是空的。
pub fn using_text(using: &Using) -> String {
    /// 名字最多列几个
    const NAMES: usize = 6;
    let count = using.items.len();
    if count == 0 {
        return String::new();
    }
    let mut names: Vec<&str> = (using.items.iter()).map(|one| one.name.as_str()).collect();
    names.truncate(NAMES);
    let mut names = names.join(tr("、"));
    if count > NAMES {
        names += "…";
    }
    match only_links(using) {
        true => tf!("将断开 {count} 个连接：{names}。", count, names),
        false => tf!("将关闭正在使用的 {count} 项：{names}。", count, names),
    }
}

/// 改设置时写在「保存」旁边的；没有开着的是空的。
pub fn using_note(using: &Using) -> String {
    match (using.items.len(), only_links(using)) {
        (0, _) => String::new(),
        (count, true) => tf!("保存后将断开 {count} 个连接", count),
        (count, false) => tf!("保存后将关闭正在使用的 {count} 项", count),
    }
}

fn only_links(using: &Using) -> bool {
    using.items.iter().all(|one| one.kind == "connect")
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::library::{Given, Item, Release};
    use fr_core::plugins::UsingItem;

    /// 2026-12-23 09:30（东八区）
    const NOW: u64 = 1_797_989_400_000;

    fn here() -> StoreHere {
        StoreHere {
            os: "linux".into(),
            now: NOW,
            zone: 480,
        }
    }

    fn listed(name: &str, kinds: &[&str]) -> Listed {
        Listed {
            item: Item {
                name: name.into(),
                version: "1.1.0".into(),
                about: format!("{name} 的介绍"),
                offers: (kinds.iter())
                    .map(|kind| Given {
                        kind: kind.to_string(),
                        name: format!("{name}-{kind}"),
                        ..Given::default()
                    })
                    .collect(),
                updated: "2026-12-22".into(),
                path: format!("plugins/extra/{name}"),
                ..Item::default()
            },
            blocked: String::new(),
        }
    }

    fn plugin(name: &str, state: State) -> Plugin {
        Plugin {
            name: name.into(),
            version: "1.0.0".into(),
            state,
            store: true,
            source: "https://github.com/finmoor/kuai".into(),
            run: vec!["node".into()],
            ..Plugin::default()
        }
    }

    fn listing(plugins: Vec<Listed>) -> Listing {
        Listing {
            plugins,
            source: "https://github.com/finmoor/kuai".into(),
            fetched: NOW - 18 * 60_000,
            error: String::new(),
        }
    }

    fn having(plugins: Vec<Plugin>) -> Plugins {
        Plugins {
            plugins,
            ..Plugins::default()
        }
    }

    fn acts(view: &StoreView) -> Vec<(String, String, bool)> {
        (view.rows.iter())
            .map(|row| {
                let act = &row.act;
                let what = if act.act.is_empty() {
                    &act.tone
                } else {
                    &act.act
                };
                (act.label.clone(), what.clone(), act.primary)
            })
            .collect()
    }

    #[test]
    fn 每一行的按钮照装没装_什么状态() {
        let mut windows = listed("wsl", &["reach"]);
        windows.item.os = vec!["windows".into()];
        windows.blocked = "仅支持 Windows".into();
        let names = [
            "new", "going", "failed", "fresh", "changed", "old", "off", "bad", "on",
        ];
        let mut all: Vec<Listed> = names.iter().map(|name| listed(name, &["page"])).collect();
        all.push(windows);
        let mut old = plugin("old", State::Enabled);
        old.newer = Some("1.1.0".into());
        let mut bad = plugin("bad", State::Broken);
        bad.note = "清单读不了".into();
        let plugins = having(vec![
            plugin("fresh", State::Unconfirmed),
            plugin("changed", State::Changed),
            old,
            plugin("off", State::Disabled),
            bad,
            plugin("on", State::Enabled),
        ]);
        let work = |name: &str, error: &str| StoreWork {
            name: name.into(),
            update: false,
            error: error.into(),
        };
        let works = [work("going", ""), work("failed", "连接超时")];
        let view = store_view(&listing(all), &plugins, &works, &here(), "", "");
        let says =
            |label: &str, what: &str, primary| (label.to_string(), what.to_string(), primary);
        assert_eq!(
            acts(&view),
            [
                says("安装", "install", false),
                says("正在安装…", "busy", false),
                says("重试", "install", false),
                says("启用", "enable", true),
                says("重新确认", "enable", true),
                says("更新", "update", true),
                says("启用", "enable", false),
                says("无法使用", "bad", false),
                says("已启用", "ok", false),
                says("仅支持 Windows", "", false),
            ]
        );
        assert_eq!(view.rows[2].about, "安装失败：连接超时");
        assert!(view.rows[2].failed);
        assert_eq!(view.rows[7].act.tip, "清单读不了");
        assert_eq!(view.rows[9].act.tip, "仅支持 Windows，此主机为 Linux");
        assert_eq!(view.fetched, "今天 09:12 更新");
        assert_eq!((view.stale.as_str(), view.failed.as_str()), ("", ""));
    }

    #[test]
    fn 照用途和字筛_带个数_没读成的说原因() {
        let all = vec![
            listed("telnet", &["connect"]),
            listed("docker", &["hosts", "connect"]),
            listed("todo", &["command", "page"]),
            listed("later", &["widget"]),
        ];
        let mut listing = listing(all);
        let none = Plugins::default();
        let view = |listing: &Listing, query: &str, tag: &str| {
            store_view(listing, &none, &[], &here(), query, tag)
        };
        let names = |view: &StoreView| -> Vec<String> {
            view.rows.iter().map(|row| row.name.clone()).collect()
        };
        let whole = view(&listing, "", "");
        let tags: Vec<(&str, u32)> = (whole.tags.iter())
            .map(|tag| (tag.id.as_str(), tag.count))
            .collect();
        assert_eq!(
            tags,
            [
                ("", 4),
                ("remote", 2),
                ("session", 0),
                ("git", 1),
                ("files", 0),
                ("task", 0),
                ("notice", 0),
                ("page", 1)
            ]
        );
        assert_eq!(whole.rows[1].kinds, "主机来源、连接方式");
        assert_eq!(names(&view(&listing, "", "remote")), ["telnet", "docker"]);
        assert_eq!(names(&view(&listing, "主机来源", "remote")), ["docker"]);
        let nothing = view(&listing, "没有这个", "");
        assert_eq!(nothing.empty, "未找到匹配的插件");
        assert_eq!(nothing.tags, whole.tags);
        // 读不成：有上次的接着用，写明是什么时候的
        listing.error = "连接超时".into();
        listing.fetched = NOW - 86_400_000;
        let stale = view(&listing, "", "");
        assert_eq!(stale.stale, "更新失败：连接超时。以下为昨天 09:30 的内容。");
        assert_eq!((stale.rows.len(), stale.fetched.as_str()), (4, ""));
        listing.plugins.clear();
        assert_eq!(view(&listing, "", "").failed, "连接超时");
        listing.error.clear();
        assert_eq!(view(&listing, "", "").empty, "暂无插件");
    }

    #[test]
    fn 介绍_没装的照目录_装着的照装着的_不认得的写明() {
        let mut one = listed("docker", &["hosts", "widget"]);
        one.item.needs = "Docker".into();
        let listing = listing(vec![one]);
        let intro = Intro {
            readme: "## 用法".into(),
            changes: vec![Release {
                version: "1.1.0".into(),
                date: "2026-12-22".into(),
                items: vec!["首个版本".into()],
            }],
        };
        let none = Plugins::default();
        let view = intro_view("docker", &listing, &none, &[], &here(), Some(&intro)).unwrap();
        assert_eq!((view.version.as_str(), view.state.as_str()), ("1.1.0", ""));
        assert_eq!((view.act.act.as_str(), view.act.primary), ("install", true));
        let gives: Vec<(&str, &str, bool)> = (view.gives.iter())
            .map(|give| (give.kind.as_str(), give.name.as_str(), give.known))
            .collect();
        assert_eq!(
            gives,
            [
                ("主机来源", "docker-hosts", true),
                ("widget", "此版本不支持", false)
            ]
        );
        assert_eq!((view.readme.as_str(), view.changes.len()), ("## 用法", 1));
        let facts: Vec<(&str, &str)> = (view.facts.iter())
            .map(|fact| (fact.name.as_str(), fact.value.as_str()))
            .collect();
        assert_eq!(
            facts,
            [
                ("系统", "Windows、Linux、macOS"),
                ("客户端", "电脑、网页、手机"),
                ("需要", "Docker"),
                ("更新于", "2026-12-22"),
                (
                    "来源",
                    "github.com/finmoor/kuai/tree/main/plugins/extra/docker"
                )
            ]
        );
        assert!(view.facts[4].url.starts_with("https://github.com/"));

        // 装着旧的一版，还没回来说明
        let mut old = plugin("docker", State::Enabled);
        old.newer = Some("1.1.0".into());
        old.resident = true;
        old.dir = "~/.kuai/plugins/docker".into();
        let plugins = having(vec![old]);
        let view = intro_view("docker", &listing, &plugins, &[], &here(), None).unwrap();
        assert_eq!(view.version, "1.0.0 → 1.1.0");
        assert_eq!((view.state.as_str(), view.tone.as_str()), ("已启用", "ok"));
        assert_eq!((view.act.label.as_str(), view.installed), ("更新", true));
        assert_eq!((view.resident.as_str(), view.gives.len()), ("常驻", 0));
        assert_eq!(view.readme, "docker 的介绍");
        assert_eq!(view.facts.last().unwrap().value, "~/.kuai/plugins/docker");

        // 从别处装的、插件库里没有的
        let mut own = plugin("mine", State::Enabled);
        (own.store, own.source) = (false, "https://git.example.com/a/mine".into());
        let view = intro_view("mine", &listing, &having(vec![own]), &[], &here(), None).unwrap();
        assert_eq!(view.facts[0].url, "https://git.example.com/a/mine");
        assert_eq!(view.act, StoreAct::default());
        assert!(intro_view("none", &listing, &none, &[], &here(), None).is_none());
    }

    #[test]
    fn 有开着的才先问_写明断开哪几个() {
        let item = |kind: &str, name: &str| UsingItem {
            kind: kind.into(),
            name: name.into(),
            ..UsingItem::default()
        };
        let mut old = plugin("telnet", State::Enabled);
        old.newer = Some("1.1.0".into());
        let plugins = having(vec![old]);
        let ask = |what: &str, items: Vec<UsingItem>| {
            store_ask(&plugins, "telnet", what, &Using { items })
        };
        assert_eq!(ask("update", Vec::new()), None);
        let update = ask("update", vec![item("connect", "交换机")]).unwrap();
        assert_eq!(update.title, "更新插件「telnet」？");
        assert_eq!(
            update.body,
            "1.0.0 → 1.1.0。将断开 1 个连接：交换机。更新后需重新确认。"
        );
        let off = ask(
            "disable",
            vec![item("connect", "交换机"), item("page", "服务一览")],
        );
        assert_eq!(
            off.unwrap().body,
            "将关闭正在使用的 2 项：交换机、服务一览。"
        );
        let many: Vec<UsingItem> = (0..8).map(|n| item("connect", &n.to_string())).collect();
        let many = Using { items: many };
        assert_eq!(using_text(&many), "将断开 8 个连接：0、1、2、3、4、5…。");
        assert_eq!(using_note(&many), "保存后将断开 8 个连接");
        assert_eq!(using_note(&Using::default()), "");
    }
}
