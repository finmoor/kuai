//! 「远程」页的主机怎么连：SSH，或者插件带来的连接方式（清单的 `[[connect]]`）；插件自动列出的主机
//! （`[[hosts]]`）叠在名单上，只读。
//!
//! 主机在 [`Store`] 里，密码类的不在：存着哪几样另问 `ssh.secret.list`（[`Stored`]）。`machine` 一律是发起
//! 连接的那台（机器标识），插件装在它上面。

use std::collections::BTreeMap;

use fr_core::connect::{View, Way};
use fr_core::form::{self, Field, Kind, Values};
use fr_core::i18n::{tr, trc};
use fr_core::offers::{self, Client, Offer, What};
use fr_core::plugins::{ConnectAsk, HostSource, Plugins, SourceSet, State};
use fr_core::secrets::SecretRef;
use fr_core::store::{Connect, Found, Host, NO_MARK, Store};
use fr_core::tf;

use crate::form::FormCell;
use crate::view::blocked;

/// 一条连接的一种看法。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RemoteView {
    /// `terminal`、`files`、`web`
    pub id: String,
    /// 切换上写的字
    pub name: String,
}

/// 一种连接方式。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RemoteWay {
    /// `插件/编号`；SSH 是空的
    pub id: String,
    pub name: String,
    /// SVG 的文字，单色；SSH、没写图标的是空的
    pub icon: String,
    /// 有哪几种视图，第一个是默认的
    pub views: Vec<RemoteView>,
    /// 能选跳板机
    pub jump: bool,
}

/// 名单里的一台怎么连、这一端能不能开。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct HostWay {
    /// `插件/编号`；SSH 是空的
    pub id: String,
    /// 写在地址后面的，如「Telnet」；SSH、缺插件的是空的
    pub name: String,
    pub icon: String,
    /// 空的是这一端打不开
    pub views: Vec<RemoteView>,
    /// 缺的插件的名字：没装、停用了、换成没有它的一版（[`lack`]）
    pub missing: String,
    /// 插件在，但这一端打不开：为什么、去哪开
    pub refuse: String,
}

/// 一台主机的样子：系统的标志，用什么连。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct HostLook {
    /// 系统标志（[`crate::os::MARKS`]）；不知道的、选了不显示的是空的，画连接方式的图标
    pub mark: String,
    /// 系统名：`Ubuntu 24.04`；不知道的是空的
    pub system: String,
    /// 标志是手动选的
    pub hand: bool,
    /// 小牌上写的：`SSH`、`VNC`；缺插件的写插件的名字
    pub way: String,
}

/// `host` 的样子，`way` 是它怎么连（[`host_way`]）。
pub fn look(host: &Host, way: &HostWay) -> HostLook {
    let seen = crate::os::os_view(&host.system);
    let picked = host.mark.as_deref();
    let (mark, system) = match picked {
        Some(NO_MARK) => (String::new(), String::new()),
        // 选的和认出来的是同一家：名字用认出来的，带着版本
        Some(id) if id != seen.mark => match crate::os::mark(id) {
            Some(mark) => (mark.id.to_string(), mark.name.to_string()),
            None => (seen.mark, seen.name),
        },
        _ => (seen.mark, seen.name),
    };
    HostLook {
        mark,
        system,
        hand: picked.is_some(),
        way: match (host.connect.is_some(), way.missing.is_empty()) {
            (false, _) => "SSH".to_string(),
            (true, true) => way.name.clone(),
            (true, false) => way.missing.clone(),
        },
    }
}

/// 标志的名字；没有标志的是空的。
pub fn mark_name(look: &HostLook) -> &'static str {
    crate::os::mark(&look.mark).map_or("", |mark| mark.name)
}

/// 详情开头的两行：连接方式、系统。`fixed`：系统不能改（自动列出的）。
pub fn look_rows(look: &HostLook, fixed: bool) -> [RemoteRow; 2] {
    let value = match (look.system.is_empty(), look.hand) {
        (true, true) => tr("不显示").to_string(),
        (true, false) => tr("未识别").to_string(),
        (false, true) => tf!("{name}（手动）", name = look.system),
        (false, false) => look.system.clone(),
    };
    let way = RemoteRow::new(trc("字段", "连接方式"), look.way.clone(), String::new());
    let system = RemoteRow {
        pick: !fixed,
        ..RemoteRow::new(tr("系统"), value, String::new())
    };
    [way, system]
}

/// 手动选标志的一项。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MarkChoice {
    /// [`fr_core::store::Op::MarkHost`] 的 `mark`；空的是自动识别
    pub id: String,
    pub name: String,
    pub on: bool,
}

/// 能选的：自动识别（插件连的认不出，没有这一项）、各家、不显示。
pub fn mark_choices(host: &Host) -> Vec<MarkChoice> {
    let now = host.mark.as_deref().unwrap_or_default();
    let one = |id: &str, name: &str| MarkChoice {
        id: id.to_string(),
        name: name.to_string(),
        on: id == now,
    };
    let auto = (host.connect.is_none()).then(|| one("", tr("自动识别")));
    let known = crate::os::MARKS.iter().map(|mark| one(mark.id, mark.name));
    (auto.into_iter())
        .chain(known)
        .chain([one(NO_MARK, tr("不显示"))])
        .collect()
}

/// 按连接方式筛选的一项。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct WayTab {
    /// 空的是全部
    pub id: String,
    pub name: String,
    pub count: usize,
}

/// 主机表上按连接方式筛选的一行；只有一种的是空的，不用筛。`ways` 是列着的各台的 [`HostLook::way`]，SSH 排在最前，
/// 别的多的在前。
pub fn way_tabs<'a>(ways: impl Iterator<Item = &'a str>) -> Vec<WayTab> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut total = 0;
    for way in ways {
        *counts.entry(way).or_default() += 1;
        total += 1;
    }
    if counts.len() < 2 {
        return Vec::new();
    }
    let mut rows: Vec<(&str, usize)> = counts.into_iter().collect();
    rows.sort_by_key(|(way, count)| (*way != "SSH", std::cmp::Reverse(*count)));
    let tab = |id: &str, name: &str, count: usize| WayTab {
        id: id.to_string(),
        name: name.to_string(),
        count,
    };
    (std::iter::once(tab("", tr("全部"), total)))
        .chain(rows.into_iter().map(|(way, count)| tab(way, way, count)))
        .collect()
}

/// 缺插件时写什么、能怎么办。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RemoteLack {
    pub text: String,
    /// `install`：到插件库；`enable`：弹启用前的确认框；空的没有按钮
    pub action: String,
    /// 按钮上的字
    pub button: String,
}

/// 左边「自动列出」的一行：插件的一个主机来源。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RemoteSource {
    /// `插件/编号`
    pub id: String,
    pub name: String,
    pub icon: String,
    pub count: u32,
    /// 还没列过
    pub pending: bool,
    /// 上次没列成的原因：列着的是之前的
    pub error: String,
}

/// 详情里的一行；`from` 是值从哪来的（分组、来源的名字），自己填的是空的。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RemoteRow {
    pub name: String,
    pub value: String,
    pub from: String,
    /// 存着的密码、口令：要看、要复制时读哪一格（`ssh.secret.show` 的 `field`，SSH 主机的是空的），`value` 是
    /// [`HIDDEN`]。别的是 None
    pub secret: Option<String>,
    /// 「系统」一行，点了手动选标志（[`mark_choices`]）
    pub pick: bool,
}

impl RemoteRow {
    pub fn new(name: &str, value: String, from: String) -> RemoteRow {
        RemoteRow {
            name: name.to_string(),
            value,
            from,
            ..RemoteRow::default()
        }
    }
}

/// 密码没点「显示」时写的
pub const HIDDEN: &str = "••••••••";

/// 主机存着的密码类（`ssh.secret.list` 的 `fields`、`refs`）：只知道存着哪几样，写成引用的知道取自哪里。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Stored {
    /// 存着的那几格（SSH 的是空的）
    pub fields: Vec<String>,
    /// 写成引用的：字段（SSH 的是空的）→ 引用
    pub refs: BTreeMap<String, SecretRef>,
}

/// 主机表单（插件的连接方式）里填着的。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RemoteForm {
    /// 改的那台；新建是空的
    pub id: String,
    /// `插件/编号`
    pub way: String,
    /// 各格里写着的（同 [`form::submit`]）
    pub typed: std::collections::HashMap<String, String>,
    pub name: String,
    pub group: String,
    pub jump: String,
    pub note: String,
}

/// 打开主机表单要的。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RemoteFormView {
    pub form: RemoteForm,
    /// 连接方式的名字
    pub name: String,
    pub icon: String,
    pub cells: Vec<FormCell>,
    /// 名称留空时用什么
    pub name_hint: String,
    /// 能选跳板机
    pub jump: bool,
    /// 有哪几种视图，写成一句
    pub views: String,
    /// 由哪个插件连
    pub plugin: String,
}

/// 连到主机要依次经过的一站。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RemoteStop {
    pub name: String,
    pub note: String,
    /// `origin`（发起连接的）、`jump`（跳板机）、`target`（目标）
    pub kind: String,
}

/// 来源的设置。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SourceForm {
    pub title: String,
    pub cells: Vec<FormCell>,
    /// 要填默认的用户名、密钥：它列的用 SSH 连
    pub login: bool,
    pub user: String,
    pub key: String,
}

/// 视图 `view` 在 `client` 上有没有：手机没有文件页。
fn shows(client: Client, view: View) -> bool {
    !(client == Client::Mobile && view == View::Files)
}

fn way_of(offer: &Offer) -> Way {
    match &offer.what {
        What::Connect(way) => way.clone(),
        _ => Way::default(),
    }
}

fn views_on(client: Client, way: &Way) -> Vec<RemoteView> {
    (way.views.iter())
        .filter(|view| shows(client, **view))
        .map(|view| RemoteView {
            id: view.id().to_string(),
            name: way.view_name(*view).to_string(),
        })
        .collect()
}

/// 主机 `machine` 上名为 `id`（`插件/编号`）的连接方式，不管这一端有没有。
fn offer(machine: &str, id: &str) -> Option<Offer> {
    let mut all = offers::anywhere(machine, "connect").into_iter();
    all.find(|one| one.key() == id)
}

fn ssh() -> RemoteWay {
    let way = Way {
        views: vec![View::Terminal, View::Files],
        ..Way::default()
    };
    RemoteWay {
        name: "SSH".to_string(),
        views: views_on(Client::here(), &way),
        jump: true,
        ..RemoteWay::default()
    }
}

/// 「添加主机」时能选的连接方式：SSH 在最前，插件带来的照插件的名字排；这一端打不开的不列。
pub fn ways(machine: &str) -> Vec<RemoteWay> {
    let mut all: Vec<Offer> = offers::of(machine, "connect");
    all.sort_by(|a, b| a.plugin.cmp(&b.plugin));
    let plugged = all.iter().filter_map(|one| {
        let way = way_of(one);
        let views = views_on(Client::here(), &way);
        (!views.is_empty()).then(|| RemoteWay {
            id: one.key(),
            name: one.shown().to_string(),
            icon: one.icon.clone(),
            views,
            jump: !way.tunnel.is_empty(),
        })
    });
    [ssh()].into_iter().chain(plugged).collect()
}

/// 主机 `host` 怎么连。
pub fn host_way(machine: &str, host: &Host) -> HostWay {
    let Some(connect) = &host.connect else {
        return HostWay {
            views: ssh().views,
            ..HostWay::default()
        };
    };
    let id = connect.kind();
    let Some(offer) = offer(machine, &id) else {
        return HostWay {
            id,
            missing: connect.plugin.clone(),
            ..HostWay::default()
        };
    };
    let way = way_of(&offer);
    let on = |client: Client| match offer.fits(client) {
        true => views_on(client, &way),
        false => Vec::new(),
    };
    let views = on(Client::here());
    HostWay {
        id,
        name: offer.shown().to_string(),
        icon: offer.icon.clone(),
        refuse: match views.is_empty() {
            true => refused(offer.shown(), |client| !on(client).is_empty()),
            false => String::new(),
        },
        views,
        ..HostWay::default()
    }
}

/// 这一端打不开 `name`：写明去哪开（`on`：那一端有没有）。
fn refused(name: &str, on: impl Fn(Client) -> bool) -> String {
    let called = |client: Client| match client {
        Client::Web => tr("网页版"),
        Client::Mobile => tr("手机版"),
        _ => tr("电脑版"),
    };
    let here = called(Client::here());
    let there: Vec<&str> = [Client::Desktop, Client::Web, Client::Mobile]
        .into_iter()
        .filter(|client| *client != Client::here() && on(*client))
        .map(called)
        .collect();
    match there.is_empty() {
        true => tf!("{here}不支持 {name}。", here, name),
        false => tf!(
            "{here}不支持 {name}，请在{there}中打开。",
            here,
            name,
            there = there.join(trc("两者之间", "或"))
        ),
    }
}

/// 一台主机缺插件 `name`：`plugins` 是那台主机上装着的（`plugin.list`），`way` 是它的连接方式（[`HostWay::id`]）。
/// 刚启用、这一样还没推过来的，写的是空的。
pub fn lack(plugins: &Plugins, name: &str, way: &str) -> RemoteLack {
    lacking(plugins, "connect", name, way)
}

/// 同 [`lack`]，`kind` 是缺的那一样的种类：连接方式 `connect`、接入方式 `reach`、任务步骤 `step`、任务种类 `job`、
/// 运行环境 `runner`；`way` 是它的「插件/编号」。
pub fn lacking(plugins: &Plugins, kind: &str, name: &str, way: &str) -> RemoteLack {
    let made = |text: String, action: &str, button: &str| RemoteLack {
        text,
        action: action.to_string(),
        button: button.to_string(),
    };
    let known = plugins.plugins.iter().find(|one| one.name == name);
    let has = known.is_some_and(|one| {
        (one.offers.iter())
            .any(|offer| offer.what.kind() == kind && format!("{name}/{}", offer.id) == way)
    });
    match known.map(|one| one.state) {
        None => made(tf!("需要插件「{name}」", name), "install", tr("安装插件…")),
        Some(State::Enabled) if has => RemoteLack::default(),
        Some(State::Enabled) => {
            let text = match kind {
                "reach" => tf!("插件「{name}」中没有此接入方式", name),
                "step" => tf!("插件「{name}」中没有此步骤", name),
                "job" => tf!("插件「{name}」中没有此任务种类", name),
                "runner" => tf!("插件「{name}」中没有此运行环境", name),
                _ => tf!("插件「{name}」中没有此连接方式", name),
            };
            made(text, "", "")
        }
        Some(state) => {
            let seen = blocked(plugins, name);
            let button = match state {
                State::Disabled | State::Unconfirmed => tr("启用插件"),
                _ => &seen.action,
            };
            let action = if seen.action.is_empty() { "" } else { "enable" };
            made(seen.title.clone(), action, button)
        }
    }
}

/// 来源 `found` 列的是不是「远程」页的主机。带接入方式的插件列的是窗口的主机，见主机菜单；两样都有的看
/// 列出来的。
pub fn lists_hosts(machine: &str, found: &Found) -> bool {
    let plugin = found.id.split('/').next().unwrap_or_default();
    let has = |kind: &str| {
        offers::of(machine, kind)
            .iter()
            .any(|one| one.plugin == plugin)
    };
    !found.hosts.is_empty() || !has("reach") || has("connect")
}

/// 名单上的各个来源（[`lists_hosts`] 的），照插件的名字排。
pub fn sources(store: &Store, machine: &str) -> Vec<RemoteSource> {
    let icons = offers::of(machine, "hosts");
    let mut all: Vec<RemoteSource> = (store.found.iter())
        .filter(|found| lists_hosts(machine, found))
        .map(|found| RemoteSource {
            id: found.id.clone(),
            name: found.shown().to_string(),
            icon: (icons.iter())
                .find(|one| one.key() == found.id)
                .map(|one| one.icon.clone())
                .unwrap_or_default(),
            count: found.hosts.len() as u32,
            pending: found.pending,
            error: found.error.clone(),
        })
        .collect();
    all.sort_by(|a, b| a.id.cmp(&b.id));
    all
}

/// 来源现在的样子写成一句：「3 分钟前更新」；一次都没列成的是空的。`now` 是现在（Unix 秒）。
pub fn source_when(one: &HostSource, now: u64) -> String {
    match one.at {
        0 => String::new(),
        at => tf!("{ago}更新", ago = fr_core::task_text::ago(at, now)),
    }
}

/// 上次没列成写成一句；好好的是空的。
pub fn source_trouble(one: &HostSource, now: u64) -> String {
    let reason = one.found.error.trim_end_matches(['。', '.']);
    match (reason.is_empty(), one.at) {
        (true, _) => String::new(),
        // 一次都没列成的没有列表；刚列过的不用说是什么时候的
        (false, at) if at == 0 || now.saturating_sub(at) < 60 => {
            tf!("更新失败：{reason}。", reason)
        }
        (false, at) => tf!(
            "更新失败：{reason}。以下是 {ago}的列表。",
            reason,
            ago = fr_core::task_text::ago(at, now)
        ),
    }
}

pub fn source_form(one: &HostSource) -> SourceForm {
    let cells = form::cells(&one.fields, &one.values, &one.set);
    SourceForm {
        title: tf!("「{name}」的设置", name = one.found.shown()),
        cells: cells.into_iter().map(FormCell::from).collect(),
        login: one.login,
        user: one.user.clone(),
        key: one.key.clone(),
    }
}

/// 来源的设置收成 `plugin.hosts.configure` 的参数；没填对的说是哪一项。
pub fn source_set(
    one: &HostSource,
    typed: &BTreeMap<String, String>,
    user: &str,
    key: &str,
) -> Result<SourceSet, String> {
    Ok(SourceSet {
        hosts: one.found.id.clone(),
        user: one.login.then(|| user.trim().to_string()),
        key: one.login.then(|| key.to_string()),
        values: form::submit(&one.fields, typed, &one.set)?,
    })
}

/// 主机表单：`way` 是哪种连接方式；`host` 是改的那台，没有的是新建，放进分组 `group`。没有这种连接方式的是
/// None。
pub fn open_form(
    store: &Store,
    machine: &str,
    way: &str,
    host: Option<&Host>,
    group: &str,
    stored: &Stored,
) -> Option<RemoteFormView> {
    let offer = offer(machine, way)?;
    let what = way_of(&offer);
    // 换了一种连接方式的：别的几样照留
    let connect = (host.and_then(|host| host.connect.as_ref())).filter(|one| one.kind() == way);
    let mut values = connect.map(|one| one.values.clone()).unwrap_or_default();
    let mut set = Vec::new();
    if connect.is_some() {
        set = stored.fields.clone();
        for (field, one) in stored.refs.iter().filter(|(field, _)| !field.is_empty()) {
            values.insert(field.clone(), one.value());
        }
    }
    let cells: Vec<FormCell> = (form::cells(&offer.fields, &values, &set).into_iter())
        .map(FormCell::from)
        .collect();
    let known = |id: &str| store.group(id).is_some();
    let own = |text: Option<&String>| text.cloned().unwrap_or_default();
    let views: Vec<String> = (what.views.iter())
        .map(|view| what.view_name(*view).to_string())
        .collect();
    Some(RemoteFormView {
        form: RemoteForm {
            id: host.map(|host| host.id.clone()).unwrap_or_default(),
            way: way.to_string(),
            typed: (cells.iter())
                .map(|cell| (cell.id.clone(), cell.text.clone()))
                .collect(),
            name: host.map(|host| host.name.clone()).unwrap_or_default(),
            group: Some(match host {
                Some(host) => own(host.group.as_ref()),
                None => group.to_string(),
            })
            .filter(|id| known(id))
            .unwrap_or_default(),
            jump: own(host.and_then(|host| host.jump.as_ref())),
            note: own(host.and_then(|host| host.note.as_ref())),
        },
        cells,
        name_hint: match fr_core::connect::holes(&what.address).as_slice() {
            // 只有一样的写它：「留空使用「容器」」
            [only] => (offer.fields.iter())
                .find(|field| field.id == *only)
                .map(|field| tf!("留空使用「{label}」", label = field.shown())),
            _ => None,
        }
        .unwrap_or_else(|| tr("留空使用地址").to_string()),
        jump: !what.tunnel.is_empty(),
        views: views.join(tr("、")),
        name: offer.shown().to_string(),
        icon: offer.icon.clone(),
        plugin: offer.plugin,
    })
}

/// 连主机 `host` 依次经过的跳板机。插件连的，连接方式支持才有。
pub fn jumps(store: &Store, machine: &str, host: &Host) -> Vec<Host> {
    let host = store.resolve(host.clone());
    let Some(connect) = &host.connect else {
        let route = store.host_route(&host.id);
        return route.map(|(_, jumps)| jumps).unwrap_or_default();
    };
    let tunnel = offer(machine, &connect.kind()).is_some_and(|one| !way_of(&one).tunnel.is_empty());
    let route = host.jump.filter(|_| tunnel);
    let route = route.and_then(|jump| store.host_route(&jump).ok());
    route.map_or_else(Vec::new, |(jump, before)| {
        before.into_iter().chain([jump]).collect()
    })
}

/// 表单旁边的连接路径，照现在填的：发起连接的 `origin`、跳板机、目标。
pub fn stops(store: &Store, machine: &str, form: &RemoteForm, origin: &str) -> Vec<RemoteStop> {
    let stop = |name: &str, note: &str, kind: &str| RemoteStop {
        name: name.to_string(),
        note: note.to_string(),
        kind: kind.to_string(),
    };
    let (plugin, id) = form.way.split_once('/').unwrap_or_default();
    let host = Host {
        id: form.id.clone(),
        group: text(&form.group),
        jump: text(&form.jump),
        connect: Some(Connect {
            plugin: plugin.to_string(),
            id: id.to_string(),
            ..Connect::default()
        }),
        ..Host::default()
    };
    let address = offer(machine, &form.way).map_or_else(String::new, |offer| {
        let typed = form.typed.iter().filter(|(_, text)| !text.is_empty());
        let values: Values = typed
            .map(|(id, text)| (id.clone(), text.as_str().into()))
            .collect();
        let way = way_of(&offer);
        // 地址里的几样都还没填：不知道连到哪
        let holes = fr_core::connect::holes(&way.address);
        match holes.is_empty() || holes.iter().any(|id| values.contains_key(*id)) {
            true => fr_core::connect::address(&way.address, &offer.fields, &values, ""),
            false => String::new(),
        }
    });
    let mut stops = vec![stop(origin, tr("发起连接"), "origin")];
    stops.extend(
        (jumps(store, machine, &host).iter()).map(|jump| stop(&jump.name, tr("跳板机"), "jump")),
    );
    stops.push(match (form.name.trim(), address.as_str()) {
        ("", "") => stop(tr("目标主机"), "", "target"),
        ("", address) => stop(address, "", "target"),
        (name, address) => stop(name, address, "target"),
    });
    stops
}

/// 填着的收成连接方式和它的值。密码类填了的也在里面，由 kuaid 另存。
fn connect_of(offer: &Offer, form: &RemoteForm, set: &[String]) -> Result<Connect, String> {
    let typed: BTreeMap<String, String> = form.typed.clone().into_iter().collect();
    Ok(Connect {
        plugin: offer.plugin.clone(),
        id: offer.id.clone(),
        values: form::submit(&offer.fields, &typed, set)?,
        // 照清单的写法代，存的时候 kuaid 再代一遍
        address: String::new(),
    })
}

pub(crate) fn text(value: &str) -> Option<String> {
    Some(value.trim().to_string()).filter(|value| !value.is_empty())
}

/// 表单收成主机，编号是 `id`；没填对的说是哪一项。改已有的（`base` 是打开表单时的样子）只套改过的几样，没动的
/// 留着别处刚改的。`stored` 是存着的密码类。
pub fn save_form(
    store: &Store,
    machine: &str,
    form: &RemoteForm,
    base: Option<&RemoteForm>,
    stored: &Stored,
    id: &str,
) -> Result<Host, String> {
    let offer = offer(machine, &form.way).ok_or_else(|| tr("未找到此连接方式").to_string())?;
    let old = store.host(&form.id);
    // 换了连接方式的，存着的密码不是它的
    let kept = old
        .and_then(|old| old.connect.as_ref())
        .filter(|one| one.kind() == form.way);
    let set: &[String] = if kept.is_some() { &stored.fields } else { &[] };
    let connect = connect_of(&offer, form, set)?;
    let same =
        |field: fn(&RemoteForm) -> &String| base.is_some_and(|base| field(base) == field(form));
    let mut host = match old {
        // 换了连接方式：SSH 才有的几样不留
        Some(old) if kept.is_some() => old.clone(),
        old => Host {
            name: old.map(|old| old.name.clone()).unwrap_or_default(),
            group: old.and_then(|old| old.group.clone()),
            jump: old.and_then(|old| old.jump.clone()),
            note: old.and_then(|old| old.note.clone()),
            ..Host::default()
        },
    };
    host.id = id.to_string();
    let untouched = base.is_some_and(|base| base.way == form.way && base.typed == form.typed);
    if kept.is_none() || !untouched {
        host.connect = Some(connect);
    }
    if !same(|form| &form.name) {
        host.name = form.name.trim().to_string();
    }
    if !same(|form| &form.group) {
        host.group = text(&form.group).filter(|group| store.group(group).is_some());
    }
    if !same(|form| &form.note) {
        host.note = text(&form.note);
    }
    if !same(|form| &form.jump) {
        host.jump = text(&form.jump).filter(|jump| *jump != id && store.host(jump).is_some());
    }
    if way_of(&offer).tunnel.is_empty() {
        host.jump = None;
    }
    Ok(host)
}

/// 照正填着的试一次的参数（`plugin.connect.test`）。
pub fn test_form(machine: &str, form: &RemoteForm, stored: &Stored) -> Result<ConnectAsk, String> {
    let offer = offer(machine, &form.way).ok_or_else(|| tr("未找到此连接方式").to_string())?;
    Ok(ConnectAsk {
        connect: connect_of(&offer, form, &stored.fields)?,
        host: form.id.clone(),
        jump: text(&form.jump).filter(|_| !way_of(&offer).tunnel.is_empty()),
        group: text(&form.group),
        ..ConnectAsk::default()
    })
}

/// 详情里插件连的主机自己的几行：填了的各格（照默认的「高级选项」不写），密码类的写存没存、取自哪里。缺插件的
/// 只写地址。连接方式在 [`look_rows`]。
pub fn rows(machine: &str, host: &Host, stored: &Stored) -> Vec<RemoteRow> {
    let Some(connect) = &host.connect else {
        return Vec::new();
    };
    let row = |name: &str, value: String| RemoteRow::new(name, value, String::new());
    let Some(offer) = offer(machine, &connect.kind()) else {
        return vec![row(tr("主机地址"), connect.address.clone())];
    };
    let mut rows = Vec::new();
    for field in &offer.fields {
        if field.kind == Kind::Secret {
            rows.extend(secret_row(machine, field.shown(), &field.id, stored));
        } else if let Some(value) = field_text(machine, field, &connect.values, stored) {
            rows.push(row(field.shown(), value));
        }
    }
    rows
}

/// SSH 主机存着的密码（用密钥登录的是口令）一行，见 [`secret_row`]。
pub fn login_row(machine: &str, host: &Host, stored: &Stored) -> Option<RemoteRow> {
    let name = match host.password_auth {
        true => tr("密码"),
        false => tr("私钥口令"),
    };
    secret_row(machine, name, "", stored)
}

/// 存着的密码、口令一行（`field` 是哪一格，SSH 主机的是空的）：点「显示」再读；写成引用的写取自哪里。没存没有。
pub fn secret_row(machine: &str, name: &str, field: &str, stored: &Stored) -> Option<RemoteRow> {
    if let Some(one) = stored.refs.get(field) {
        let from = crate::form::source_name(machine, &one.from);
        let said = tf!("取自 {from}：{name}", from, name = one.name.as_str());
        return Some(RemoteRow::new(name, said, String::new()));
    }
    (stored.fields.iter().any(|one| one == field)).then(|| RemoteRow {
        secret: Some(field.to_string()),
        ..RemoteRow::new(name, HIDDEN.to_string(), String::new())
    })
}

/// 一格写成一句；没填的、照默认的「高级选项」、关着的开关没有。
pub(crate) fn field_text(
    machine: &str,
    field: &Field,
    values: &Values,
    stored: &Stored,
) -> Option<String> {
    if field.kind == Kind::Secret {
        return match stored.refs.get(&field.id) {
            Some(one) => Some(tf!(
                "取自 {from}：{name}",
                from = crate::form::source_name(machine, &one.from),
                name = one.name.as_str()
            )),
            None => (stored.fields.contains(&field.id)).then(|| tr("已保存").to_string()),
        };
    }
    let value = values.get(&field.id)?;
    if field.advanced && field.default.as_ref() == Some(value) {
        return None;
    }
    let shown = match value.as_bool() {
        // 开关只写开着的
        Some(on) => tr(if on { "是" } else { "" }).to_string(),
        None => form::value_text(field, Some(value)),
    };
    Some(shown).filter(|shown| !shown.trim().is_empty())
}

/// 自动列出的主机 `id` 另存一份的样子：编号 `new`，之后和来源没有关系。不是列出来的是 None。
pub fn keep(store: &Store, id: &str, new: &str, name: &str, group: &str) -> Option<Host> {
    store.found_by(id)?;
    let host = store.host(id)?.clone();
    Some(Host {
        id: new.to_string(),
        name: text(name).unwrap_or(host.name),
        group: text(group).filter(|group| store.group(group).is_some()),
        ..host
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::program::{Hosted, hosted};
    use serde_json::json;

    const TELNET: &str = r#"{"plugin":"telnet","id":"telnet","name":"Telnet","icon":"<svg/>","kind":"connect",
        "views":["terminal"],"address":"{host}:{port}","tunnel":["host","port"],
        "fields":[{"id":"host","label":"地址","required":true},{"id":"port","label":"端口","kind":"number","default":23},
        {"id":"password","label":"密码","kind":"secret"},
        {"id":"encoding","label":"编码","kind":"choice","options":["utf-8","gbk"],"option_names":["UTF-8","GBK"],"default":"utf-8","advanced":true}]}"#;
    const FTP: &str = r#"{"plugin":"ftp","id":"ftp","name":"FTP","kind":"connect","views":["files"],
        "address":"{user}@{host}","fields":[{"id":"host","label":"地址","required":true},{"id":"user","label":"用户名"}]}"#;
    const DOCKER: &str = r#"{"plugin":"docker-shell","id":"docker","name":"Docker 容器","kind":"connect","views":["terminal"],
        "address":"{container}","fields":[{"id":"container","label":"容器","required":true,"source":true}]}"#;

    fn install(machine: &str, offers: &[&str]) {
        let offers = (offers.iter())
            .map(|one| serde_json::from_str(one).unwrap())
            .collect();
        hosted(
            machine,
            &Hosted {
                offers,
                ..Hosted::default()
            },
        );
    }

    fn host(id: &str, kind: &str, values: serde_json::Value) -> Host {
        let (plugin, of) = kind.split_once('/').unwrap();
        Host {
            id: id.into(),
            name: id.into(),
            connect: Some(Connect {
                plugin: plugin.into(),
                id: of.into(),
                values: serde_json::from_value(values).unwrap(),
                address: "10.0.0.5".into(),
            }),
            ..Host::default()
        }
    }

    #[test]
    fn 能选的连接方式_ssh_在最前_没装插件时只有它() {
        assert_eq!(ways("空的一台").len(), 1);
        install("remote-ways", &[TELNET, FTP]);
        let names: Vec<(String, usize, bool)> = (ways("remote-ways").into_iter())
            .map(|one| (one.name, one.views.len(), one.jump))
            .collect();
        assert_eq!(
            names,
            [
                ("SSH".to_string(), 2, true),
                ("FTP".to_string(), 1, false),
                ("Telnet".to_string(), 1, true)
            ]
        );
    }

    #[test]
    fn 缺插件的认得出缺哪个_插件在的写名字() {
        install("remote-way", &[TELNET]);
        let one = host_way("remote-way", &host("a", "telnet/telnet", json!({})));
        assert_eq!((one.name.as_str(), one.missing.as_str()), ("Telnet", ""));
        assert_eq!(one.views[0].id, "terminal");
        let gone = host_way("remote-way", &host("b", "vnc/vnc", json!({})));
        assert_eq!((gone.missing.as_str(), gone.views.len()), ("vnc", 0));
        let ssh = host_way("remote-way", &Host::default());
        assert_eq!((ssh.id.as_str(), ssh.views.len()), ("", 2));
    }

    #[test]
    fn 缺插件时写什么_刚启用还没推过来的不写错话() {
        let list = |state: State| -> Plugins {
            let offers = vec![serde_json::from_str(TELNET).unwrap()];
            Plugins {
                plugins: vec![fr_core::plugins::Plugin {
                    name: "telnet".into(),
                    state,
                    offers,
                    ..Default::default()
                }],
                ..Default::default()
            }
        };
        let said = |state, way: &str| {
            let one = lack(&list(state), "telnet", way);
            (one.text, one.action)
        };
        let own = "telnet/telnet";
        assert_eq!(
            said(State::Disabled, own),
            ("插件「telnet」已停用".to_string(), "enable".to_string())
        );
        assert_eq!(said(State::Enabled, own), (String::new(), String::new()));
        assert_eq!(
            said(State::Enabled, "telnet/raw").0,
            "插件「telnet」中没有此连接方式"
        );
        let none = lack(&Plugins::default(), "vnc", "vnc/vnc");
        assert_eq!(
            (none.text.as_str(), none.action.as_str()),
            ("需要插件「vnc」", "install")
        );
    }

    #[test]
    fn 这一端打不开的说去哪开() {
        let phone_only = TELNET.replace(
            "\"kind\":\"connect\"",
            "\"kind\":\"connect\",\"clients\":[\"mobile\"]",
        );
        install("remote-refuse", &[&phone_only]);
        let one = host_way("remote-refuse", &host("a", "telnet/telnet", json!({})));
        assert!(one.views.is_empty() && one.missing.is_empty());
        assert_eq!(one.refuse, "电脑版不支持 Telnet，请在手机版中打开。");
    }

    #[test]
    fn 表单打开_改了再存_只套改过的() {
        install("remote-form", &[TELNET, FTP]);
        let mut old = host(
            "h1",
            "telnet/telnet",
            json!({"host": "10.0.0.5", "port": 2323}),
        );
        old.note = Some("机柜".into());
        let mut store = Store {
            hosts: vec![old],
            ..Store::default()
        };
        let stored = Stored {
            fields: vec!["password".into()],
            ..Stored::default()
        };
        let open = |store: &Store| {
            open_form(
                store,
                "remote-form",
                "telnet/telnet",
                store.host("h1"),
                "",
                &stored,
            )
            .unwrap()
        };
        let base = open(&store).form;
        assert_eq!(base.typed["port"], "2323");
        assert!(open(&store).cells[2].stored);
        assert_eq!(open(&store).name_hint, "留空使用地址");
        // 只改了名称：连接的几样原样，别处刚改的备注留着
        store.hosts[0].note = Some("机柜 A3".into());
        let mine = RemoteForm {
            name: "核心交换机".into(),
            ..base.clone()
        };
        let save =
            |form: &RemoteForm| save_form(&store, "remote-form", form, Some(&base), &stored, "h1");
        let saved = save(&mine).unwrap();
        assert_eq!(saved.connect, store.hosts[0].connect);
        assert_eq!(saved.note.as_deref(), Some("机柜 A3"));
        assert_eq!(saved.name, "核心交换机");
        // 改了端口、填了密码：连同密码一起交
        let mut typed = mine.clone();
        typed.typed.insert("port".into(), "23".into());
        typed.typed.insert("password".into(), "x".into());
        let values = save(&typed).unwrap().connect.unwrap().values;
        assert_eq!(
            (&values["port"], &values["password"]),
            (&json!(23), &json!("x"))
        );
        // 没填的说是哪一项
        typed.typed.insert("host".into(), String::new());
        assert_eq!(save(&typed).unwrap_err(), "请填写「地址」");
    }

    #[test]
    fn 换成别的连接方式_名称分组留着_旧的密码不算() {
        install("remote-swap", &[TELNET, FTP]);
        let store = Store {
            hosts: vec![host("h1", "telnet/telnet", json!({"host": "10.0.0.5"}))],
            ..Store::default()
        };
        let stored = Stored {
            fields: vec!["host".into()],
            ..Stored::default()
        };
        let open = open_form(
            &store,
            "remote-swap",
            "ftp/ftp",
            store.host("h1"),
            "",
            &stored,
        );
        let form = open.unwrap().form;
        assert_eq!(
            (form.name.as_str(), form.typed["host"].as_str()),
            ("h1", "")
        );
        let save = |form: &RemoteForm| {
            save_form(&store, "remote-swap", form, None, &stored, "h1").map(|host| host.connect)
        };
        assert!(save(&form).is_err());
        let mut form = form;
        form.typed.insert("host".into(), "ftp.example.com".into());
        assert_eq!(save(&form).unwrap().unwrap().kind(), "ftp/ftp");
    }

    #[test]
    fn 连接路径_支持的才经跳板机() {
        install("remote-stops", &[TELNET, FTP]);
        let jump = Host {
            id: "j".into(),
            name: "bastion".into(),
            destination: "ops@10.0.0.1".into(),
            ..Host::default()
        };
        let store = Store {
            hosts: vec![jump],
            ..Store::default()
        };
        let mut form = RemoteForm {
            way: "telnet/telnet".into(),
            jump: "j".into(),
            ..RemoteForm::default()
        };
        let names = |form: &RemoteForm| -> Vec<(String, String)> {
            (stops(&store, "remote-stops", form, "dev").into_iter())
                .map(|one| (one.name, one.note))
                .collect()
        };
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            names(&form),
            [
                pair("dev", "发起连接"),
                pair("bastion", "跳板机"),
                pair("目标主机", "")
            ]
        );
        // 先填的用户名、默认选着的几项不当地址
        form.typed.insert("user".into(), "ops".into());
        form.typed.insert("enter".into(), "cr".into());
        assert_eq!(names(&form)[2], pair("目标主机", ""));
        form.typed.insert("host".into(), "10.0.0.5".into());
        form.typed.insert("port".into(), "2323".into());
        assert_eq!(names(&form)[2], pair("10.0.0.5:2323", ""));
        form.name = "核心交换机".into();
        assert_eq!(names(&form)[2], pair("核心交换机", "10.0.0.5:2323"));
        form.way = "ftp/ftp".into();
        assert_eq!(names(&form).len(), 2);
    }

    #[test]
    fn 名称留空_只有一样的写它() {
        install("remote-name", &[DOCKER]);
        let store = Store::default();
        let open = open_form(
            &store,
            "remote-name",
            "docker-shell/docker",
            None,
            "",
            &Stored::default(),
        );
        let open = open.unwrap();
        assert_eq!(open.name_hint, "留空使用「容器」");
        assert_eq!((open.views.as_str(), open.jump), ("终端", false));
    }

    #[test]
    fn 详情里写填了的_密码写取自哪里() {
        install("remote-rows", &[TELNET]);
        let one = host(
            "h1",
            "telnet/telnet",
            json!({"host": "10.0.0.5", "port": 23, "encoding": "utf-8"}),
        );
        let refs = BTreeMap::from([(
            "password".to_string(),
            SecretRef {
                from: "vault/main".into(),
                name: "交换机".into(),
            },
        )]);
        let stored = Stored {
            fields: vec!["password".into()],
            refs,
        };
        let shown: Vec<(String, String)> = (rows("remote-rows", &one, &stored).into_iter())
            .map(|row| (row.name, row.value))
            .collect();
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            shown,
            [
                pair("地址", "10.0.0.5"),
                pair("端口", "23"),
                pair("密码", "取自 vault/main：交换机"),
            ]
        );
        // 没装插件的只有地址
        assert_eq!(rows("空的一台", &one, &stored).len(), 1);
    }

    #[test]
    fn 列窗口的主机的来源不进远程页() {
        let reach =
            r#"{"plugin":"docker-reach","id":"docker","name":"Docker 容器","kind":"reach"}"#;
        install("remote-sources", &[reach]);
        let found = |id: &str| Found {
            id: id.into(),
            name: id.into(),
            ..Found::default()
        };
        let store = Store {
            found: vec![
                found("tailscale-hosts/tailscale"),
                found("docker-reach/containers"),
            ],
            ..Store::default()
        };
        let all = sources(&store, "remote-sources");
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].id, "tailscale-hosts/tailscale");
    }

    #[test]
    fn 来源的更新时间和没更新成() {
        let mut one = HostSource {
            at: 1000,
            ..HostSource::default()
        };
        assert_eq!(source_when(&one, 1000 + 180), "3 分钟前更新");
        assert_eq!(source_trouble(&one, 1180), "");
        one.found.error = "tailscaled 未运行。".into();
        assert_eq!(
            source_trouble(&one, 1180),
            "更新失败：tailscaled 未运行。以下是 3 分钟前的列表。"
        );
        assert_eq!(source_trouble(&one, 1059), "更新失败：tailscaled 未运行。");
        one.at = 0;
        assert_eq!(source_when(&one, 1180), "");
        assert_eq!(source_trouble(&one, 1180), "更新失败：tailscaled 未运行。");
    }

    #[test]
    fn 另存的一份和来源没有关系() {
        let mut listed = Host {
            id: "ts.main.n1".into(),
            name: "lab".into(),
            destination: "dev@100.64.0.18".into(),
            ..Host::default()
        };
        listed.note = Some("Linux".into());
        let store = Store {
            found: vec![Found {
                id: "ts/main".into(),
                hosts: vec![listed],
                ..Found::default()
            }],
            ..Store::default()
        };
        let one = keep(&store, "ts.main.n1", "h9", " ", "不存在的分组").unwrap();
        assert_eq!(
            (one.id.as_str(), one.name.as_str(), one.group),
            ("h9", "lab", None)
        );
        assert_eq!(one.destination, "dev@100.64.0.18");
        assert!(keep(&store, "h9", "h10", "", "").is_none());
    }
}
