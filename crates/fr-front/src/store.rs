//! 「插件」页的插件库、插件源和介绍：各个源里的（`plugin.store.list`）、装着的（`plugin.list`）、这一端正在
//! 装的合起来，一行一行写成字。先问一句的几个对话框（更新、停用、卸载、移除插件源）也在这里，各端只管画。

use fr_core::hosting;
use fr_core::i18n::{sentences, tr};
use fr_core::library::{self, Intro, Listed, Listing, Origin, Shot, key, label, os_name};
use fr_core::offers::{self, Offer};
use fr_core::plugins::{Plugin, Plugins, State, Using, program_name};
use fr_core::schedule::Wall;
use fr_core::task_text;
use fr_core::tf;

use crate::batch::{BatchBar, BatchNote};

/// 这一端正在装、正在更新的，和刚才没装成的。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct StoreWork {
    pub name: String,
    /// 在装的是哪个插件源里的（[`Origin::url`]）；更新的是空的
    pub source: String,
    /// 更新装着的；不是的是在装
    pub update: bool,
    /// 没成的原因；空的是正在做
    pub error: String,
}

impl StoreWork {
    /// 说的是不是插件库里的 `one`；`own`：装着的就是它。
    fn on(&self, one: &Listed, own: bool) -> bool {
        self.name == one.item.name
            && match self.update {
                true => own,
                false => self.source.is_empty() || key(&self.source) == key(&one.source),
            }
    }

    /// 那一次没成，后来又成了（断线时主机接着装完了、在别处装上更新了）：`own` 是装着的，原因不再写。
    pub fn past(&self, own: Option<&Plugin>) -> bool {
        !self.error.is_empty() && own.is_some_and(|plugin| !self.update || plugin.newer.is_none())
    }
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
    /// 点了做什么：`install`、`update`、`enable`（先确认），列表上面那一条的是 `refresh`、`sources`（打开
    /// 「插件源」）；空的不是按钮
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

    pub(crate) fn says(label: impl Into<String>, tone: &str, tip: String) -> StoreAct {
        StoreAct {
            label: label.into(),
            tone: tone.to_string(),
            tip,
            ..StoreAct::default()
        }
    }
}

/// 一张配图：没到之前照宽高留地方，画 `icon` 或空着；取不到的（没联网、内容不对）一直这样，不提示。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct StoreShot {
    /// 和 `id` 一起交给 [`fr_core::library::method::SHOT`]。`id` 一样就是同一张图，照它存
    pub source: String,
    pub id: String,
    /// 一句说明，可能是空的
    pub text: String,
    /// 索引没写的是 0
    pub width: u32,
    pub height: u32,
}

/// 照现在的语言用哪张图、哪句说明。
fn shot(source: &str, one: &Shot) -> StoreShot {
    let picture = one.picture();
    StoreShot {
        source: source.to_string(),
        id: picture.id.clone(),
        text: one.text().to_string(),
        width: picture.width,
        height: picture.height,
    }
}

/// 一行的勾选框。`act` 是空的不能勾：`tip` 写着原因的画成灰的，`tip` 也空着的（已启用）不画。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct StorePick {
    /// 勾上以后要做的：`install` 没装的，`enable` 装着没启用的
    pub act: String,
    /// 勾着（[`crate::batch::Batch`] 画上）
    pub on: bool,
    pub tip: String,
}

impl StorePick {
    fn can(act: &str) -> StorePick {
        StorePick {
            act: act.to_string(),
            ..StorePick::default()
        }
    }

    fn no(tip: impl Into<String>) -> StorePick {
        StorePick {
            tip: tip.into(),
            ..StorePick::default()
        }
    }
}

/// 插件库的摆法。各端各存各的（和「并排看改动」「文件排成树」一样，不在电脑之间同步）：手机上列表顺手，电脑
/// 上卡片顺手。键都叫 [`LAYOUT_KEY`]，写的是 [`StoreLayout::id`]；没存过、不认得的是卡片。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(from = "String", into = "&'static str")]
pub enum StoreLayout {
    #[default]
    Cards,
    List,
}

pub const LAYOUT_KEY: &str = "plugin_layout";

impl StoreLayout {
    pub const ALL: [StoreLayout; 2] = [StoreLayout::Cards, StoreLayout::List];

    pub fn id(self) -> &'static str {
        match self {
            StoreLayout::Cards => "cards",
            StoreLayout::List => "list",
        }
    }

    pub fn of(id: &str) -> StoreLayout {
        let found = StoreLayout::ALL.into_iter().find(|one| one.id() == id);
        found.unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            StoreLayout::Cards => tr("卡片"),
            StoreLayout::List => tr("列表"),
        }
    }
}

impl From<String> for StoreLayout {
    fn from(id: String) -> StoreLayout {
        StoreLayout::of(&id)
    }
}

impl From<StoreLayout> for &'static str {
    fn from(layout: StoreLayout) -> &'static str {
        layout.id()
    }
}

/// 切换摆法的两个按钮。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct StoreLayouts {
    /// 存在哪（[`LAYOUT_KEY`]）
    pub key: String,
    /// 现在的那一种（[`LayoutOption::id`]）
    pub now: String,
    pub options: Vec<LayoutOption>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LayoutOption {
    /// 选了它就存这个
    pub id: String,
    pub label: String,
}

/// `saved` 是存着的，没存过是空的。
pub fn layouts(saved: &str) -> StoreLayouts {
    let option = |one: StoreLayout| LayoutOption {
        id: one.id().to_string(),
        label: one.label().to_string(),
    };
    StoreLayouts {
        key: LAYOUT_KEY.to_string(),
        now: StoreLayout::of(saved).id().to_string(),
        options: StoreLayout::ALL.map(option).to_vec(),
    }
}

/// 目录里的一个：卡片、一行都照它画。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct StoreRow {
    pub name: String,
    /// 哪个插件源里的（[`Origin::url`]）：和名字一起才认得出是哪一个
    pub source: String,
    /// 第三方源的名字；官方的是空的
    pub from: String,
    pub version: String,
    /// 图标的名字（[`fr_core::view::ICONS`]）
    pub icon: String,
    /// 一句介绍；没装成的是原因
    pub about: String,
    pub failed: bool,
    /// 提供的几种，「、」连着
    pub kinds: String,
    pub act: StoreAct,
    /// 封面；没有配图的卡片画大的 `icon`
    pub shot: Option<StoreShot>,
    pub pick: StorePick,
}

/// 筛选的一项：「全部」和各个用途，「全部来源」和各个插件源。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct StoreTag {
    /// 「全部」「全部来源」是空的
    pub id: String,
    pub label: String,
    /// 目录里有几个，不看搜索的字
    pub count: u32,
}

/// 「插件库」。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct StoreView {
    /// 各个用途；个数是选着的插件源里的
    pub tags: Vec<StoreTag>,
    /// 各个插件源；只有一个时没什么可选，是空的
    pub sources: Vec<StoreTag>,
    /// 选着的插件源（[`StoreTag::id`]）
    pub source: String,
    pub rows: Vec<StoreRow>,
    /// 「今天 09:12 更新」；没读成的是空的
    pub fetched: String,
    /// 有没读成的、手上还有内容：列表上面的一条
    pub stale: String,
    /// 那一条右边的按钮
    pub stale_act: StoreAct,
    /// 一次也没读成过的原因：不画列表
    pub failed: String,
    /// 主机还没读过：不画列表
    pub waiting: bool,
    /// 一行也没有时写的
    pub empty: String,
    /// 批量：底部那一条、做完以后列表上面的一条（[`crate::batch::Batch`] 画上）
    pub bar: Option<BatchBar>,
    pub note: Option<BatchNote>,
}

/// 「已安装」里的一个：图标、用途和插件库里的一样。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct InstalledRow {
    pub name: String,
    pub icon: String,
    pub kinds: String,
    pub pick: StorePick,
    /// 批量正在启用它：「正在启用…」，代替右边的开关
    pub doing: String,
    /// 批量没启用成的原因，写成一句
    pub failed: String,
}

/// 「已安装」列出哪几个（一行别的样子见 [`fr_core::plugins::PluginRow`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct InstalledView {
    /// 「全部」和有插件的各个用途；个数不看搜索的字
    pub tags: Vec<StoreTag>,
    /// 选着的用途；没有插件了的回到「全部」
    pub tag: String,
    pub rows: Vec<InstalledRow>,
    /// 装着，但一行也没有时写的
    pub empty: String,
    /// 同 [`StoreView::bar`]、[`StoreView::note`]
    pub bar: Option<BatchBar>,
    pub note: Option<BatchNote>,
}

/// 「已安装」照用途 `tag`、搜索的字 `query` 列出来。另装的在前，同 [`Plugins::view`]。
pub fn installed_view(plugins: &Plugins, query: &str, tag: &str) -> InstalledView {
    let all = &plugins.plugins;
    let within =
        |one: &Plugin, tag: &str| one.kinds().iter().any(|kind| offers::place(kind) == tag);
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
    let places = places.filter(|one| one.count > 0);
    let tags: Vec<StoreTag> = [whole].into_iter().chain(places).collect();
    let tag = (tags.iter().find(|one| one.id == tag)).map_or(String::new(), |one| one.id.clone());
    let (own, shipped): (Vec<&Plugin>, Vec<&Plugin>) = all.iter().partition(|one| !one.builtin);
    let rows: Vec<InstalledRow> = (own.into_iter().chain(shipped))
        .filter(|one| (tag.is_empty() || within(one, &tag)) && one.matches(query))
        .map(|one| {
            let kinds = one.kinds();
            InstalledRow {
                name: one.name.clone(),
                icon: icon(kinds.first().copied().unwrap_or_default()),
                kinds: said_kinds(&kinds),
                pick: pick_own(one, &[]),
                doing: String::new(),
                failed: String::new(),
            }
        })
        .collect();
    InstalledView {
        empty: match rows.is_empty() && !all.is_empty() {
            true => tr("未找到匹配的插件").to_string(),
            false => String::new(),
        },
        tags,
        tag,
        rows,
        bar: None,
        note: None,
    }
}

/// 几种用途写成一句。
fn said_kinds(kinds: &[&str]) -> String {
    let labels: Vec<&str> = kinds.iter().map(|kind| offers::label(kind)).collect();
    labels.join(tr("、"))
}

/// 插件库画成什么。`query` 是搜索的字，`tag`、`source` 是选着的用途、插件源（[`StoreTag::id`]）。
pub fn store_view(
    listing: &Listing,
    plugins: &Plugins,
    works: &[StoreWork],
    here: &StoreHere,
    query: &str,
    tag: &str,
    source: &str,
) -> StoreView {
    let origins = &listing.sources;
    if origins.iter().all(|one| one.fetched == 0) {
        let failed = origins.iter().find(|one| !one.error.is_empty());
        return StoreView {
            waiting: failed.is_none(),
            failed: failed.map_or(String::new(), |one| one.error.clone()),
            ..StoreView::default()
        };
    }
    // 选着的在别处移除了的当全部
    let picked = origins.iter().find(|one| one.url == source);
    let from: Vec<&Origin> = match picked {
        Some(one) => vec![one],
        None => origins.iter().collect(),
    };
    let all: Vec<&Listed> = (listing.plugins.iter())
        .filter(|one| picked.is_none_or(|from| from.url == one.source))
        .collect();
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
    let (stale, stale_act) = stale(&from, here).unwrap_or_default();
    let every = StoreTag {
        id: String::new(),
        label: tr("全部来源").to_string(),
        count: listing.plugins.len() as u32,
    };
    let each = origins.iter().map(|one| StoreTag {
        id: one.url.clone(),
        label: one.label(),
        count: one.count,
    });
    StoreView {
        tags: [whole].into_iter().chain(places).collect(),
        sources: match origins.len() {
            0 | 1 => Vec::new(),
            _ => [every].into_iter().chain(each).collect(),
        },
        source: picked.map_or(String::new(), |one| one.url.clone()),
        fetched: match (oldest(&from), stale.is_empty()) {
            (0, _) | (_, false) => String::new(),
            (at, true) => tf!("{time} 更新", time = here.when(at).as_str()),
        },
        stale,
        stale_act,
        failed: String::new(),
        waiting: false,
        empty: match (rows.is_empty(), all.is_empty()) {
            (true, true) => tr("暂无插件").to_string(),
            (true, false) => tr("未找到匹配的插件").to_string(),
            (false, _) => String::new(),
        },
        rows,
        bar: None,
        note: None,
    }
}

/// 手上的内容里最早的是什么时候读的；都没读过是 0。
fn oldest(from: &[&Origin]) -> u64 {
    let read = from.iter().map(|one| one.fetched).filter(|at| *at > 0);
    read.min().unwrap_or_default()
}

/// 没读成的写成一条，和它的按钮：都是同一个原因的（只有一个源、连不上主机）写明原因、再读一次；不然
/// 说是哪几个，去「插件源」看。
fn stale(from: &[&Origin], here: &StoreHere) -> Option<(String, StoreAct)> {
    let bad: Vec<&Origin> = (from.iter().copied())
        .filter(|one| !one.error.is_empty())
        .collect();
    let first = *bad.first()?;
    if bad.len() == from.len() && bad.iter().all(|one| one.error == first.error) {
        let at = oldest(from);
        let whole = Origin {
            fetched: at,
            ..first.clone()
        };
        let act = StoreAct::button("refresh", tr("重试"), false);
        return Some((whole.trouble(&here.when(at)), act));
    }
    let each: Vec<String> = (bad.iter())
        .map(|one| {
            let (label, when) = (one.label(), here.when(one.fetched));
            match one.fetched {
                0 => tf!("「{label}」读取失败。", label = label.as_str()),
                _ => task_text::fit_host(
                    tf!(
                        "「{label}」更新失败，以下为 {time} 的内容。",
                        label = label.as_str(),
                        time = when.as_str()
                    ),
                    &when,
                ),
            }
        })
        .collect();
    let act = StoreAct::button("sources", tr("查看"), false);
    Some((sentences(each.iter().map(String::as_str)), act))
}

/// 第三方插件源的名字；官方的是空的。
fn third(one: &Listed) -> String {
    match one.official {
        true => String::new(),
        false => label(&one.source, false),
    }
}

fn row(one: &Listed, plugins: &Plugins, works: &[StoreWork], here: &StoreHere) -> StoreRow {
    let item = &one.item;
    let had = Had::of(one, plugins);
    let work = (works.iter()).find(|work| work.on(one, had.own.is_some()) && !work.past(had.own));
    let failed = work.filter(|work| !work.error.is_empty());
    StoreRow {
        name: item.name.clone(),
        source: one.source.clone(),
        from: third(one),
        version: match had.own.filter(|plugin| plugin.builtin) {
            Some(plugin) => plugin.version.clone(),
            None => item.version.clone(),
        },
        icon: icon(item.kinds().first().copied().unwrap_or_default()),
        about: match failed {
            Some(work) => said(work),
            None => item.about().to_string(),
        },
        failed: failed.is_some(),
        kinds: said_kinds(&item.kinds()),
        act: match act(Some(one), had, work, here) {
            // 装着、没什么要做的
            None => StoreAct::says(tr("已启用"), "ok", String::new()),
            Some(act) => act,
        },
        shot: item.shots.first().map(|first| shot(&one.source, first)),
        pick: pick(one, had, work, here),
    }
}

/// 插件库里的 `one` 能不能勾；`works` 是单独在装、在更新的。
pub(crate) fn pick_in(
    one: &Listed,
    plugins: &Plugins,
    works: &[StoreWork],
    here: &StoreHere,
) -> StorePick {
    let had = Had::of(one, plugins);
    let work = works.iter().find(|work| work.on(one, had.own.is_some()));
    pick(one, had, work, here)
}

fn pick(one: &Listed, had: Had, work: Option<&StoreWork>, here: &StoreHere) -> StorePick {
    let busy = work.is_some_and(|work| work.error.is_empty());
    if let (Some(plugin), false) = (had.own, busy) {
        return pick_own(plugin, &[]);
    }
    let act = act(Some(one), had, work, here).unwrap_or_default();
    match (act.act.as_str(), act.tip.is_empty()) {
        ("install", _) => StorePick::can("install"),
        (_, true) => StorePick::no(act.label),
        (_, false) => StorePick::no(act.tip),
    }
}

/// 装着的 `plugin` 能不能勾：没启用的能。
pub(crate) fn pick_own(plugin: &Plugin, works: &[StoreWork]) -> StorePick {
    if (works.iter()).any(|work| work.name == plugin.name && work.error.is_empty()) {
        return StorePick::no(tr("正在更新…"));
    }
    match plugin.state {
        State::Enabled => StorePick::default(),
        State::Unconfirmed | State::Changed | State::Disabled => StorePick::can("enable"),
        State::Broken if plugin.note.is_empty() => StorePick::no(tr("无法使用")),
        State::Broken => StorePick::no(plugin.note.clone()),
    }
}

pub(crate) fn icon(kind: &str) -> String {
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

/// 装着的里和插件库的一个同名的：一台主机上一个名字只能装一个。
#[derive(Clone, Copy)]
struct Had<'a> {
    /// 就是它
    own: Option<&'a Plugin>,
    /// 别处来的
    twin: Option<&'a Plugin>,
}

impl<'a> Had<'a> {
    fn of(one: &Listed, plugins: &'a Plugins) -> Had<'a> {
        let named = named(plugins, &one.item.name);
        let own = named.filter(|plugin| plugin.is_from(one));
        Had {
            own,
            twin: named.filter(|_| own.is_none()),
        }
    }
}

/// 装着别处来的同名的 `plugin`：装不了，写明它是哪来的。
fn taken(plugin: &Plugin) -> StoreAct {
    if plugin.builtin {
        return StoreAct::says(tr("无法安装"), "", tr("与内置插件同名").to_string());
    }
    let from = match (plugin.store, plugin.source.as_str()) {
        (true, source) => label(source, plugin.official),
        (false, "") => plugin.from.clone(),
        (false, source) => source.to_string(),
    };
    let tip = tf!("已安装「{from}」的同名插件，需先卸载", from = from.as_str());
    StoreAct::says(tr("已安装同名插件"), "", tip)
}

/// 右边给什么：没装的能装，装着的照它的状态。启用着、没有新版的没什么要做，是 None。
fn act(
    listed: Option<&Listed>,
    had: Had,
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
    if let Some(twin) = had.twin {
        return Some(taken(twin));
    }
    let Some(plugin) = had.own else {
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
        State::Enabled if plugin.builtin => Some(StoreAct::says(tr("内置"), "", String::new())),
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
    /// 哪个插件源里的（[`Origin::url`]）：装、读说明时一起交；不在插件源里的是空的
    pub source: String,
    /// 第三方源的名字，和它的地址；别的是空的
    pub from: String,
    pub from_tip: String,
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
    /// 配图，放在说明上面；没有的不留地方。装着的、内置的，照它来的那个插件源里的；只随 Kuai 提供的照
    /// [`Listing::spare`]
    pub shots: Vec<StoreShot>,
    /// 说明（Markdown）；没有说明文件的是那句介绍
    pub readme: String,
    pub changes: Vec<IntroRelease>,
    pub gives: Vec<IntroGive>,
    /// 启用后能做什么
    pub points: Vec<String>,
    pub facts: Vec<IntroFact>,
}

/// 插件 `name` 的介绍画成什么；插件库里没有、也没装着的是 None。`source` 是哪个插件源里的（地址，或它的
/// 名字），空的先看装着的。`intro` 是 `plugin.store.show` 回的，还没回来时先画别的。
pub fn intro_view(
    name: &str,
    source: &str,
    listing: &Listing,
    plugins: &Plugins,
    works: &[StoreWork],
    here: &StoreHere,
    intro: Option<&Intro>,
) -> Option<IntroView> {
    let mut same = listing.plugins.iter().filter(|one| one.item.name == name);
    let had = named(plugins, name);
    let listed = match (source.is_empty(), had) {
        (false, _) => {
            (listing.origin(source)).and_then(|from| same.find(|one| one.source == from.url))
        }
        // 没说哪个源的，装着的看它自己来的那个源里的
        (true, Some(plugin)) => same.find(|one| plugin.is_from(one)),
        // 几个源里都有的给在前的
        (true, None) => same.next(),
    };
    let had = match (listed, source.is_empty()) {
        (Some(one), _) => Had::of(one, plugins),
        // 源没了、还没读到的，装着的照样有
        (None, whole) => Had {
            own: had.filter(|plugin| {
                whole || plugin.store && key(&plugin.source) == key(&library::address(source))
            }),
            twin: None,
        },
    };
    let plugin = had.own;
    if listed.is_none() && plugin.is_none() {
        return None;
    }
    let mut works = works.iter().filter(|work| !work.past(plugin));
    let work = works.find(|work| match listed {
        Some(one) => work.on(one, plugin.is_some()),
        None => work.name == name && work.update,
    });
    let shown = (plugins.view().rows.into_iter()).find(|row| plugin.is_some() && row.name == name);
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
    let mut act = act(listed, had, work, here).unwrap_or_default();
    let builtin = plugin.is_some_and(|plugin| plugin.builtin);
    // 「无法使用」「内置」已经写在名称后面了；没装的这里是主按钮
    if act.tone == "bad" || builtin && act.act.is_empty() {
        act = StoreAct::default();
    }
    act.primary |= act.act == "install";
    let from = (plugin.map(Plugin::third)).or(listed.map(third));
    let source = (plugin
        .filter(|plugin| plugin.store)
        .map(|plugin| &plugin.source))
    .or(listed.map(|one| &one.source))
    .cloned()
    .unwrap_or_default();
    let from = from.unwrap_or_default();
    Some(IntroView {
        name: name.to_string(),
        from_tip: match from.is_empty() {
            true => String::new(),
            false => source.clone(),
        },
        from,
        source,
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
        shots: match listed {
            Some(one) => (one.item.shots.iter())
                .map(|each| shot(&one.source, each))
                .collect(),
            None => (listing.spare.iter())
                .filter(|one| builtin && one.name == name)
                .flat_map(|one| one.shots.iter().map(|each| shot(&one.source, each)))
                .collect(),
        },
        readme: (intro.map(|intro| intro.readme.clone()))
            .filter(|readme| !readme.trim().is_empty())
            .unwrap_or_else(|| about.to_string()),
        // 更新记录是插件库里那一份的
        changes: (intro.iter().filter(|_| !builtin))
            .flat_map(|intro| &intro.changes)
            .map(|one| IntroRelease {
                version: one.version.clone(),
                date: one.date.clone(),
                items: one.items.clone(),
            })
            .collect(),
        points: match (whole, listed) {
            (Some(plugin), _) => plugin.points(),
            (None, Some(one)) => one.points(),
            (None, None) => Vec::new(),
        },
        gives,
        facts: facts(listed, plugin),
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

/// 插件源 `source` 的仓库里的 `path`：给人看的写法，和能点开的网址（没有的是空的）。
fn place(source: &str, path: &str) -> (String, String) {
    let within = |base: String| match path.is_empty() {
        true => base,
        false => format!("{base}/{path}"),
    };
    match hosting::web(source) {
        Some(web) => {
            let tree = web.host == "github.com" && !path.is_empty();
            (
                within(format!("{}/{}/{}", web.host, web.owner, web.name)),
                match tree {
                    true => format!("{}/tree/HEAD/{path}", web.base),
                    false => web.base,
                },
            )
        }
        None => (within(source.to_string()), String::new()),
    }
}

fn facts(listed: Option<&Listed>, plugin: Option<&Plugin>) -> Vec<IntroFact> {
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
    // 内置的和插件库里那一份只有做什么是一样的
    if plugin.is_some_and(|plugin| plugin.builtin) {
        return all;
    }
    let needs = (plugin.map(Plugin::needs))
        .filter(|needs| !needs.is_empty())
        .or(listed.map(|one| one.item.needs()))
        .unwrap_or_default();
    add(tr("需要"), needs.to_string(), String::new(), false);
    if let Some(one) = listed {
        add(tr("更新于"), one.item.updated.clone(), String::new(), false);
    }
    // 不是从插件源装的写它自己的来源
    match (listed, plugin) {
        (_, Some(plugin)) if !plugin.store => {
            let url = Some(plugin.source.as_str()).filter(|url| url.starts_with("https://"));
            let url = url.unwrap_or_default().to_string();
            add(tr("来源"), plugin.source_shown(), url, true);
        }
        (Some(one), _) => {
            let (value, url) = place(&one.source, &one.item.path);
            add(tr("来源"), value, url, true);
        }
        (None, Some(plugin)) => {
            let (value, url) = place(&plugin.source, "");
            add(tr("来源"), value, url, true);
        }
        (None, None) => {}
    }
    if let Some(plugin) = plugin {
        add(tr("目录"), plugin.dir.clone(), String::new(), true);
    }
    all
}

/// 「插件源」里的一行。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SourceRow {
    /// 地址（[`Origin::url`]）：移除时交回去
    pub url: String,
    pub label: String,
    /// 名字后面的小牌「内置」；添加的是空的
    pub chip: String,
    /// 名字底下的地址；和名字一样的不重复，是空的
    pub address: String,
    /// 「33 个插件 · 今天 09:12 更新」；没读成的是原因
    pub note: String,
    pub bad: bool,
    /// 能移除：内置的不能
    pub removable: bool,
    /// 移除前先问的一句；没有从它装的不用问
    pub ask: Option<StoreAsk>,
}

/// 各个插件源，官方的在前。`plugins` 是装着的。
pub fn source_rows(listing: &Listing, plugins: &Plugins, here: &StoreHere) -> Vec<SourceRow> {
    let row = |one: &Origin| {
        let (label, when) = (one.label(), here.when(one.fetched));
        let trouble = one.trouble(&when);
        let address = one.url.strip_prefix("https://").unwrap_or(&one.url);
        let ask = (!one.official).then(|| one.removal(plugins)).flatten();
        SourceRow {
            url: one.url.clone(),
            chip: match one.official {
                true => tr("内置").to_string(),
                false => String::new(),
            },
            address: match address == label {
                true => String::new(),
                false => address.to_string(),
            },
            note: match (trouble.is_empty(), one.fetched) {
                (false, _) => trouble,
                (true, 0) => tr("正在读取…").to_string(),
                (true, _) => tf!(
                    "{count} 个插件 · {time} 更新",
                    count = one.count,
                    time = when.as_str()
                ),
            },
            bad: !one.error.is_empty(),
            removable: !one.official,
            ask: ask.map(|body| StoreAsk {
                title: tf!("移除插件源「{label}」？", label = label.as_str()),
                body,
                button: tr("移除").to_string(),
            }),
            label,
        }
    };
    listing.sources.iter().map(row).collect()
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
    use fr_core::library::{Given, Item, OFFICIAL, Release, Spare};
    use fr_core::offers::What;
    use fr_core::plugins::UsingItem;

    const ACME: &str = "https://github.com/acme/kuai-plugins";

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
                path: format!("plugins/{name}"),
                ..Item::default()
            },
            source: OFFICIAL.into(),
            official: true,
            ..Listed::default()
        }
    }

    /// 第三方源 [`ACME`] 里的一个。
    fn other(name: &str, kinds: &[&str]) -> Listed {
        Listed {
            source: ACME.into(),
            official: false,
            ..listed(name, kinds)
        }
    }

    fn plugin(name: &str, state: State) -> Plugin {
        Plugin {
            name: name.into(),
            version: "1.0.0".into(),
            state,
            store: true,
            official: true,
            source: OFFICIAL.into(),
            run: vec!["node".into()],
            ..Plugin::default()
        }
    }

    fn origin(url: &str, plugins: &[Listed]) -> Origin {
        Origin {
            url: url.into(),
            official: url == OFFICIAL,
            count: plugins.iter().filter(|one| one.source == url).count() as u32,
            fetched: NOW - 18 * 60_000,
            error: String::new(),
        }
    }

    /// 只有官方的那个源。
    fn listing(plugins: Vec<Listed>) -> Listing {
        Listing {
            sources: vec![origin(OFFICIAL, &plugins)],
            plugins,
            ..Listing::default()
        }
    }

    /// 官方的，加上 [`ACME`]。
    fn both(plugins: Vec<Listed>) -> Listing {
        Listing {
            sources: vec![origin(OFFICIAL, &plugins), origin(ACME, &plugins)],
            plugins,
            ..Listing::default()
        }
    }

    fn having(plugins: Vec<Plugin>) -> Plugins {
        Plugins {
            plugins,
            ..Plugins::default()
        }
    }

    #[test]
    fn 已安装的也按用途分_没有插件的用途不列() {
        let one = |name: &str, program: &str, given: Vec<What>| Plugin {
            program: program.into(),
            offers: (given.into_iter())
                .map(|what| Offer {
                    id: "x".into(),
                    what,
                    ..Offer::default()
                })
                .collect(),
            ..plugin(name, State::Enabled)
        };
        let export = What::Export {
            extension: "md".into(),
        };
        let preview = What::Preview {
            extensions: vec!["zip".into()],
            first: false,
        };
        let command = What::Command {
            wheres: Vec::new(),
            slash: String::new(),
        };
        let having = having(vec![
            Plugin {
                builtin: true,
                ..one("claude", "claude", Vec::new())
            },
            one("md", "", vec![export]),
            one("zip", "", vec![preview, command]),
        ]);
        let names = |view: &InstalledView| -> Vec<String> {
            view.rows.iter().map(|row| row.name.clone()).collect()
        };
        let all = installed_view(&having, "", "");
        let tags: Vec<(&str, u32)> = (all.tags.iter())
            .map(|tag| (tag.id.as_str(), tag.count))
            .collect();
        assert_eq!(tags, [("", 3), ("session", 2), ("git", 1), ("files", 1)]);
        // 另装的在前，和插件页其他地方的顺序一样
        assert_eq!(names(&all), ["md", "zip", "claude"]);
        let same: Vec<String> = having.view().rows.into_iter().map(|row| row.name).collect();
        assert_eq!(names(&all), same);
        assert_eq!(
            (&*all.rows[2].icon, &*all.rows[0].icon),
            ("bot", "download")
        );
        assert_eq!(names(&installed_view(&having, "", "files")), ["zip"]);
        // 用途的名字搜得到；个数不跟着搜索变
        let found = installed_view(&having, offers::label("export"), "");
        assert_eq!((names(&found), found.tags[0].count), (vec!["md".into()], 3));
        assert_eq!(
            installed_view(&having, "没有", "").empty,
            "未找到匹配的插件"
        );
        // 选着的用途一个都没有了：回到全部
        let gone = installed_view(&having, "", "notice");
        assert_eq!((gone.tag.as_str(), gone.rows.len()), ("", 3));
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
            source: OFFICIAL.into(),
            update: false,
            error: error.into(),
        };
        let works = [work("going", ""), work("failed", "连接超时")];
        let view = store_view(&listing(all), &plugins, &works, &here(), "", "", "");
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
    fn 没成以后又装上了_更新了_原因不再写() {
        let work = |name: &str, update: bool| StoreWork {
            name: name.into(),
            update,
            error: "连接已断开".into(),
            ..StoreWork::default()
        };
        let all = listing(vec![listed("todo", &["page"]), listed("k8s", &["connect"])]);
        let works = [work("todo", false), work("k8s", true)];
        let said = |plugins: &Plugins| -> Vec<(bool, String)> {
            let view = store_view(&all, plugins, &works, &here(), "", "", "");
            (view.rows.iter())
                .map(|row| {
                    let intro = intro_view(&row.name, "", &all, plugins, &works, &here(), None);
                    (row.failed, intro.unwrap().trouble)
                })
                .collect()
        };
        let mut old = plugin("k8s", State::Enabled);
        old.newer = Some("1.1.0".into());
        assert_eq!(
            said(&having(vec![old])),
            [
                (true, "安装失败：连接已断开".into()),
                (true, "更新失败：连接已断开".into()),
            ]
        );
        let now = having(vec![
            plugin("todo", State::Unconfirmed),
            plugin("k8s", State::Enabled),
        ]);
        assert_eq!(said(&now), [(false, String::new()), (false, String::new())]);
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
            store_view(listing, &none, &[], &here(), query, tag, "")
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
        // 只有一个源：没什么可选的
        assert!(whole.sources.is_empty() && whole.rows[0].from.is_empty());
        // 读不成：有上次的接着用，写明是什么时候的
        listing.fail("连接超时");
        listing.sources[0].fetched = NOW - 86_400_000;
        let stale = view(&listing, "", "");
        assert_eq!(stale.stale, "更新失败：连接超时。以下为昨天 09:30 的内容。");
        assert_eq!(stale.stale_act.act, "refresh");
        assert_eq!((stale.rows.len(), stale.fetched.as_str()), (4, ""));
        // 一次也没读成过
        listing.sources[0].fetched = 0;
        assert_eq!(view(&listing, "", "").failed, "连接超时");
        listing.sources[0].error.clear();
        assert!(view(&listing, "", "").waiting);
        let mut none = Listing::default();
        assert!(view(&none, "", "").waiting);
        none.fail("连接超时");
        assert_eq!(view(&none, "", "").failed, "连接超时");
        assert_eq!(
            view(&super::tests::listing(Vec::new()), "", "").empty,
            "暂无插件"
        );
    }

    #[test]
    fn 几个插件源_标明来自哪个_能只看一个_同名的只能装一个() {
        let mut listing = both(vec![
            listed("ntfy", &["notify"]),
            listed("todo", &["page"]),
            other("ntfy", &["notify"]),
            other("k8s", &["connect"]),
        ]);
        let plugins = having(vec![plugin("ntfy", State::Enabled)]);
        let view = |listing: &Listing, source: &str| {
            store_view(listing, &plugins, &[], &here(), "", "", source)
        };
        let whole = view(&listing, "");
        let sources: Vec<(&str, &str, u32)> = (whole.sources.iter())
            .map(|tag| (tag.id.as_str(), tag.label.as_str(), tag.count))
            .collect();
        assert_eq!(
            sources,
            [
                ("", "全部来源", 4),
                (OFFICIAL, "Kuai 官方", 2),
                (ACME, "acme/kuai-plugins", 2)
            ]
        );
        let from: Vec<(&str, &str)> = (whole.rows.iter())
            .map(|row| (row.name.as_str(), row.from.as_str()))
            .collect();
        let acme = "acme/kuai-plugins";
        assert_eq!(
            from,
            [("ntfy", ""), ("todo", ""), ("ntfy", acme), ("k8s", acme)]
        );
        // 装着官方的那个：第三方同名的装不了
        assert_eq!(whole.rows[0].act.label, "已启用");
        assert_eq!(whole.rows[2].act.label, "已安装同名插件");
        assert_eq!(
            whole.rows[2].act.tip,
            "已安装「Kuai 官方」的同名插件，需先卸载"
        );
        // 正在装的、没装成的，只说那一个源里的
        let works = [StoreWork {
            name: "todo".into(),
            source: ACME.into(),
            ..StoreWork::default()
        }];
        let drawn = store_view(&listing, &plugins, &works, &here(), "", "", "");
        assert_eq!(drawn.rows[1].act.label, "安装");

        // 只看一个源：各用途的个数跟着变；那个源没了的当全部
        let one = view(&listing, ACME);
        assert_eq!((one.source.as_str(), one.rows.len()), (ACME, 2));
        assert_eq!((one.tags[0].count, one.tags[1].count), (2, 1));
        let gone = view(&listing, "https://example.com/a/gone");
        assert_eq!((gone.source.as_str(), gone.rows.len()), ("", 4));

        // 一个源没读成：写明是哪一个，去「插件源」看原因
        listing.sources[1].error = "连接超时".into();
        listing.sources[1].fetched = NOW - 86_400_000;
        let stale = view(&listing, "");
        assert_eq!(
            stale.stale,
            "「acme/kuai-plugins」更新失败，以下为昨天 09:30 的内容。"
        );
        assert_eq!(
            (stale.stale_act.act.as_str(), stale.rows.len()),
            ("sources", 4)
        );
        // 只看它的时候写明原因
        let one = view(&listing, ACME);
        assert_eq!(one.stale, "更新失败：连接超时。以下为昨天 09:30 的内容。");
        assert!(view(&listing, OFFICIAL).stale.is_empty());
        listing.sources[1].fetched = 0;
        assert_eq!(view(&listing, "").stale, "「acme/kuai-plugins」读取失败。");
        // 都是同一个原因：连不上主机
        listing.fail("主机没有回应");
        assert_eq!(
            view(&listing, "").stale,
            "更新失败：主机没有回应。以下为今天 09:12 的内容。"
        );
    }

    #[test]
    fn 插件源_一行一个_移除前说清楚从它装的怎样() {
        let mut listing = both(vec![listed("todo", &["page"]), other("k8s", &["connect"])]);
        listing.sources.push(Origin {
            url: "https://git.example.com/tools/plugins".into(),
            error: "连接超时".into(),
            ..Origin::default()
        });
        let third = Plugin {
            official: false,
            source: ACME.into(),
            ..plugin("k8s", State::Enabled)
        };
        let rows = source_rows(&listing, &having(vec![third]), &here());
        let shown: Vec<[&str; 4]> = (rows.iter())
            .map(|row| [&*row.label, &*row.chip, &*row.address, &*row.note])
            .collect();
        assert_eq!(
            shown,
            [
                [
                    "Kuai 官方",
                    "内置",
                    "github.com/finmoor/kuai-plugins-official",
                    "1 个插件 · 今天 09:12 更新"
                ],
                [
                    "acme/kuai-plugins",
                    "",
                    "github.com/acme/kuai-plugins",
                    "1 个插件 · 今天 09:12 更新"
                ],
                [
                    "git.example.com/tools/plugins",
                    "",
                    "",
                    "读取失败：连接超时"
                ],
            ]
        );
        let removable: Vec<bool> = rows.iter().map(|row| row.removable).collect();
        assert_eq!(removable, [false, true, true]);
        let ask = rows[1].ask.as_ref().unwrap();
        assert_eq!(ask.title, "移除插件源「acme/kuai-plugins」？");
        assert_eq!(ask.body, "从该来源安装的 1 个插件继续可用，不再更新：k8s。");
        assert!(rows[0].ask.is_none() && rows[2].ask.is_none() && rows[2].bad);
    }

    #[test]
    fn 随_kuai_提供的_列着_不给装_停用的给启用_版本写自己的() {
        let shipped = |state| Plugin {
            builtin: true,
            version: "2.0.0".into(),
            source: String::new(),
            store: false,
            run: Vec::new(),
            ..plugin("github", state)
        };
        let mut one = listed("github", &["forge"]);
        (one.item.needs, one.item.updated) = ("Node.js 18 以上".into(), "2026-12-25".into());
        // 别处同名的不是它：装不了
        let all = both(vec![one, other("github", &["forge"])]);
        let intro = Intro {
            changes: vec![Release::default()],
            ..Intro::default()
        };
        for (state, act) in [
            (State::Enabled, ("内置", "", "")),
            (State::Disabled, ("启用", "enable", "")),
        ] {
            let plugins = having(vec![shipped(state)]);
            let view = store_view(&all, &plugins, &[], &here(), "", "", "");
            let row = &view.rows[0];
            let shown = (
                row.act.label.as_str(),
                row.act.act.as_str(),
                row.act.tone.as_str(),
            );
            assert_eq!((shown, row.version.as_str()), (act, "2.0.0"));
            assert!(!row.act.primary);
            let row = &view.rows[1];
            assert_eq!(
                (row.act.label.as_str(), row.act.act.as_str()),
                ("无法安装", "")
            );
            // 介绍里：要 Node.js、什么时候更新的、更新记录都是插件库里那一份的
            let seen = |source| {
                intro_view("github", source, &all, &plugins, &[], &here(), Some(&intro)).unwrap()
            };
            let view = seen("");
            assert_eq!(view.version, "2.0.0");
            assert_eq!(view.act.act, act.1);
            assert!(view.changes.is_empty());
            // 不是别人的代码：没有启用后的提醒
            assert!(view.points.is_empty(), "{:?}", view.points);
            let facts: Vec<&str> = view.facts.iter().map(|fact| fact.name.as_str()).collect();
            assert_eq!(facts, ["系统", "客户端"]);
            assert_eq!(seen(ACME).act.label, "无法安装");
        }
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
        let view = |source: &str, plugins: &Plugins, intro: Option<&Intro>| {
            intro_view("docker", source, &listing, plugins, &[], &here(), intro)
        };
        assert!(view(ACME, &none, None).is_none());
        let view = view("", &none, Some(&intro)).unwrap();
        assert_eq!((view.source.as_str(), view.from.as_str()), (OFFICIAL, ""));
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
                    "github.com/finmoor/kuai-plugins-official/plugins/docker"
                )
            ]
        );
        assert_eq!(
            view.facts[4].url,
            "https://github.com/finmoor/kuai-plugins-official/tree/HEAD/plugins/docker"
        );

        // 装着旧的一版，还没回来说明
        let mut old = plugin("docker", State::Enabled);
        old.newer = Some("1.1.0".into());
        old.resident = true;
        old.dir = "~/.kuai/plugins/docker".into();
        let plugins = having(vec![old]);
        let view = intro_view("docker", "", &listing, &plugins, &[], &here(), None).unwrap();
        assert_eq!(view.version, "1.0.0 → 1.1.0");
        assert_eq!((view.state.as_str(), view.tone.as_str()), ("已启用", "ok"));
        assert_eq!((view.act.label.as_str(), view.installed), ("更新", true));
        assert_eq!((view.resident.as_str(), view.gives.len()), ("常驻", 0));
        assert_eq!(view.readme, "docker 的介绍");
        assert_eq!(view.facts.last().unwrap().value, "~/.kuai/plugins/docker");

        // 从别处装的、插件库里没有的
        let mut own = plugin("mine", State::Enabled);
        (own.store, own.official) = (false, false);
        own.source = "https://git.example.com/a/mine".into();
        let having_own = having(vec![own]);
        let view = intro_view("mine", "", &listing, &having_own, &[], &here(), None).unwrap();
        assert_eq!(view.facts[0].url, "https://git.example.com/a/mine");
        assert_eq!(
            (view.act, view.source),
            (StoreAct::default(), String::new())
        );
        assert!(intro_view("none", "", &listing, &none, &[], &here(), None).is_none());
    }

    #[test]
    fn 配图_封面和介绍的_各看各的源_内置的用官方的() {
        use fr_core::library::Picture;
        let picture = |id: &str| Picture {
            id: id.into(),
            mime: "image/webp".into(),
            width: 1280,
            height: 800,
        };
        let pictured = |mut one: Listed, ids: &[&str]| {
            one.item.shots = (ids.iter())
                .map(|id| Shot {
                    image: picture(id),
                    text: format!("{id} 的说明"),
                    ..Shot::default()
                })
                .collect();
            one
        };
        let mut both = both(vec![
            pictured(listed("ntfy", &["notify"]), &["a", "b"]),
            pictured(other("ntfy", &["notify"]), &["c"]),
            pictured(listed("github", &["forge"]), &["d"]),
            listed("bare", &["page"]),
        ]);
        both.plugins[0].item.shots[1].en = Some(picture("b-en"));
        let shipped = Plugin {
            builtin: true,
            store: false,
            source: String::new(),
            ..plugin("github", State::Enabled)
        };
        let third = Plugin {
            official: false,
            source: ACME.into(),
            ..plugin("ntfy", State::Enabled)
        };
        let office = Plugin {
            name: "office".into(),
            ..shipped.clone()
        };
        let mine = Plugin {
            name: "mine".into(),
            ..third.clone()
        };
        both.spare = (["office", "mine"].into_iter())
            .map(|name| Spare {
                name: name.into(),
                source: OFFICIAL.into(),
                shots: vec![Shot {
                    image: picture(name),
                    ..Shot::default()
                }],
            })
            .collect();
        let plugins = having(vec![shipped, third, office, mine]);
        let ids = |shots: Vec<StoreShot>| -> Vec<String> {
            (shots.into_iter())
                .map(|one| format!("{} {}", one.id, key(&one.source)))
                .collect()
        };
        let (official, acme) = (key(OFFICIAL), key(ACME));
        let view = store_view(&both, &plugins, &[], &here(), "", "", "");
        let covers: Vec<Vec<String>> = (view.rows.into_iter())
            .map(|row| ids(row.shot.into_iter().collect()))
            .collect();
        let at = |id: &str, source: &str| vec![format!("{id} {source}")];
        assert_eq!(
            covers,
            [
                at("a", &official),
                at("c", &acme),
                at("d", &official),
                vec![]
            ]
        );
        let intro = |name: &str, source: &str| {
            let view = intro_view(name, source, &both, &plugins, &[], &here(), None);
            view.unwrap().shots
        };
        // 没说哪个源的，装着的看它来的那个源里的；内置的看官方的
        assert_eq!(ids(intro("ntfy", "")), at("c", &acme));
        assert_eq!(ids(intro("github", "")), at("d", &official));
        assert!(intro("bare", "").is_empty());
        // 只随 Kuai 提供的；自己装的同名插件不算
        assert_eq!(ids(intro("office", "")), at("office", &official));
        assert!(intro("mine", "").is_empty());
        let shots = intro("ntfy", OFFICIAL);
        assert_eq!((shots[0].text.as_str(), shots[0].width), ("a 的说明", 1280));
        assert_eq!(shots[1].id, "b");
        let _en = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::En));
        assert_eq!(intro("ntfy", OFFICIAL)[1].id, "b-en");
    }

    #[test]
    fn 摆法_没存过不认得的是卡片() {
        for (saved, now) in [("", "cards"), ("list", "list"), ("tiles", "cards")] {
            let layouts = layouts(saved);
            assert_eq!(
                (layouts.key.as_str(), layouts.now.as_str()),
                (LAYOUT_KEY, now)
            );
            assert_eq!(layouts.options.len(), 2);
        }
        let read = |text: &str| serde_json::from_str::<StoreLayout>(text).unwrap();
        assert_eq!(read("\"list\""), StoreLayout::List);
        assert_eq!(read("\"以后的\""), StoreLayout::Cards);
        let written = serde_json::to_string(&StoreLayout::List).unwrap();
        assert_eq!(written, "\"list\"");
    }

    #[test]
    fn 介绍_第三方源的_标明来源_同名的各看各的() {
        let mut official = listed("ntfy", &["notify"]);
        official.item.version = "2.0.0".into();
        let listing = both(vec![official, other("ntfy", &["notify"])]);
        let mine = |plugins: &Plugins, source: &str, listing: &Listing| {
            intro_view("ntfy", source, listing, plugins, &[], &here(), None)
        };
        let none = Plugins::default();
        assert_eq!(mine(&none, "", &listing).unwrap().version, "2.0.0");
        // 源的地址、名字都认
        for source in [ACME, "acme/kuai-plugins"] {
            let view = mine(&none, source, &listing).unwrap();
            assert_eq!(
                (view.version.as_str(), view.source.as_str()),
                ("1.1.0", ACME)
            );
            assert_eq!(view.from, "acme/kuai-plugins");
            assert_eq!(view.from_tip, ACME);
            assert_eq!(
                view.points[0],
                "来自第三方来源 acme/kuai-plugins，Kuai 未审查。"
            );
            assert_eq!(view.act.act, "install");
        }
        // 装着第三方的那个
        let third = Plugin {
            official: false,
            source: ACME.into(),
            ..plugin("ntfy", State::Enabled)
        };
        let plugins = having(vec![third]);
        let own = mine(&plugins, "", &listing).unwrap();
        assert_eq!(
            (own.installed, own.from.as_str()),
            (true, "acme/kuai-plugins")
        );
        assert_eq!(own.source, ACME);
        let twin = mine(&plugins, OFFICIAL, &listing).unwrap();
        assert_eq!((twin.installed, twin.version.as_str()), (false, "2.0.0"));
        assert_eq!(
            (twin.state.as_str(), twin.act.label.as_str()),
            ("", "已安装同名插件")
        );
        assert_eq!(
            twin.act.tip,
            "已安装「acme/kuai-plugins」的同名插件，需先卸载"
        );
        // 源移除了，装着的照样看得到它从哪来
        let bare = super::tests::listing(Vec::new());
        let left = mine(&plugins, "", &bare).unwrap();
        assert_eq!(left.from, "acme/kuai-plugins");
        assert_eq!(left.facts[0].value, "github.com/acme/kuai-plugins");
        assert_eq!(left.facts[0].url, ACME);
        assert!(mine(&plugins, OFFICIAL, &bare).is_none());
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
