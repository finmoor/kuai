//! 「已同步」按钮、它的弹层和「同步」页要显示的：参与同步的各台、数量、最近的更改（三端共用）。
//! 时刻怎么写（「刚刚」「昨天 21:10」）各端自己定。

use serde::Serialize;

use crate::i18n::{tr, trc};
use crate::ledger::{
    self, CHANNEL, Class, DEFAULT, FORGE, Fields, LOOK, MCP, MEMORY, PLUGIN, PRESET, SKILL, SOURCE,
};
use crate::look::Part;
use crate::replica::{FORWARD, GROUP, HOST, KEY, SERVER, SNIPPET, kinds_of};
use crate::store::Store;
use crate::sync::{Change as Raw, Did, Item, State, Status};
use crate::tf;

/// 一类叫什么。
pub fn title(class: Class) -> &'static str {
    match class {
        Class::Hosts => tr("主机"),
        Class::Ssh => tr("远程"),
        Class::Plugins => trc("列表", "插件"),
        Class::Presets => tr("预设"),
        Class::Notify => tr("通知"),
        Class::Forges => tr("托管平台"),
        Class::Mcp => "MCP",
        Class::Skills => tr("技能"),
        Class::Memory => tr("记忆"),
        Class::Look => tr("界面"),
    }
}

/// 参与同步的一台，`class` 类怎么样。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SyncRow {
    /// 机器标识；名单里有、还没连上过的是空的（开关不能拨）
    pub machine: String,
    pub name: String,
    /// 窗口（网页）连着的那台
    pub me: bool,
    /// 和这台的一样
    pub synced: bool,
    /// 它最后一次更新状态的时刻（Unix 毫秒）；0 是从没同步过
    pub at: u64,
    /// 这一类在它上面关着（总开关关着也算）
    pub off: bool,
    /// 它的 Kuai 版本不一样，同步不了
    pub old: bool,
    /// 上次没同步成的原因
    pub why: String,
    /// 这一类里它改的有几项还没用上：要先核对它的设备码（没直接连过）
    pub check: usize,
    /// 主机名单这一类里：它可连接其他主机
    pub can: bool,
}

/// 参与同步的各台：连着的那台在前，别的按名称。名单里有、还没同步过的也列上。
pub fn rows(store: &Store, status: &Status, class: Class) -> Vec<SyncRow> {
    let replica = &store.replica;
    let peer = |machine: &str| {
        let mut peers = status.peers.iter().filter(|_| !machine.is_empty());
        peers.find(|peer| peer.machine == machine)
    };
    let old = |machine: &str| peer(machine).is_some_and(|peer| peer.old);
    let why = |machine: &str| peer(machine).and_then(|peer| peer.error.clone());
    let check = |machine: &str| {
        let theirs = |item: &&Item| item.state == State::Pending && item.at.by == machine;
        let mine = status.items.iter().filter(theirs);
        mine.filter(|item| class_of(&item.key) == Some(class))
            .count()
    };
    let here = status.digests.get(class.id());
    let mut rows: Vec<SyncRow> = (replica.members.iter())
        .filter(|(machine, member)| **machine == status.me || !member.is_gone())
        .map(|(machine, member)| SyncRow {
            machine: machine.clone(),
            name: (listed(store, machine).unwrap_or(&member.name)).to_string(),
            me: *machine == status.me,
            synced: here.is_some() && member.digests.get(class.id()) == here,
            at: member.at,
            off: !replica.on(class, machine),
            old: old(machine),
            why: why(machine).unwrap_or_default(),
            check: check(machine),
            can: false,
        })
        .collect();
    for peer in &status.peers {
        let known = !peer.machine.is_empty() && rows.iter().any(|row| row.machine == peer.machine);
        if known {
            continue;
        }
        let name =
            (store.server(&peer.server).map(|server| server.name.clone())).unwrap_or_default();
        rows.push(SyncRow {
            machine: peer.machine.clone(),
            name,
            me: false,
            synced: false,
            at: 0,
            off: !replica.class_on(class),
            old: peer.old,
            why: peer.error.clone().unwrap_or_default(),
            check: 0,
            can: false,
        });
    }
    if !rows.iter().any(|row| row.me) {
        rows.push(SyncRow {
            machine: status.me.clone(),
            name: tr("本机").to_string(),
            me: true,
            synced: true,
            at: 0,
            off: !replica.class_on(class),
            old: false,
            why: String::new(),
            check: 0,
            can: false,
        });
    }
    if class == Class::Hosts {
        for row in &mut rows {
            row.can = !row.machine.is_empty() && status.able(&row.machine);
        }
    }
    rows.sort_by_key(|row| (!row.me, row.name.to_lowercase()));
    rows
}

fn class_of(key: &str) -> Option<Class> {
    ledger::Kind::of(key).map(|kind| kind.class)
}

/// 顶上按钮的字：这台关着的是「未开启同步」；「已同步」（有一台开着的和这台一样，或者没有别的开着的）或
/// 「未同步」。只有这台自己（没有别的参与）时不显示，是 None。
pub fn label(rows: &[SyncRow]) -> Option<&'static str> {
    if rows.len() < 2 {
        return None;
    }
    if rows.iter().any(|row| row.me && row.off) {
        return Some(tr("未开启同步"));
    }
    let others = rows.iter().filter(|row| !row.me && !row.off);
    Some(
        match others.clone().any(|row| row.synced) || others.count() == 0 {
            true => tr("已同步"),
            false => tr("未同步"),
        },
    )
}

/// `class` 类有多少（弹层顶上、「同步」页里每类后面）。
pub fn counts(store: &Store, status: &Status, class: Class) -> Vec<String> {
    let count = |kind: &str| status.counts.get(kind).copied().unwrap_or(0);
    let secrets = status.secrets.get(class.id()).copied().unwrap_or(0);
    let tokens = (secrets > 0).then(|| tf!("{n} 个令牌", n = secrets));
    let some = |n: usize, text: fn(usize) -> String| (n > 0).then(|| text(n));
    let servers = (store.servers.iter()).filter(|server| server.reach.is_none());
    let all = match class {
        Class::Hosts => {
            let others = status.passes.keys().filter(|one| **one != status.me);
            let able = std::iter::once(&status.me).chain(others);
            vec![
                some(servers.count() + 1, |n| tf!("{n} 台主机", n)),
                some(able.filter(|one| status.able(one)).count(), |n| {
                    tf!("{n} 台可连接其他主机", n)
                }),
            ]
        }
        Class::Ssh => vec![
            some(store.hosts.len(), |n| tf!("{n} 台主机", n)),
            some(store.snippets.len(), |n| tf!("{n} 条快捷命令", n)),
            some(store.forwards.len(), |n| tf!("{n} 条端口转发", n)),
            some(secrets, |n| tf!("{n} 个密码", n)),
            some(store.keys.len(), |n| tf!("{n} 个密钥", n)),
        ],
        Class::Plugins => vec![
            some(count(SOURCE), |n| tf!("{n} 个插件源", n)),
            some(count(PLUGIN), |n| tf!("{n} 个插件", n)),
            tokens,
        ],
        Class::Presets => {
            // 主机自己算好的内置预设里没有的（带来它的插件停用着）不写
            let presets = crate::preset::resolved(&status.me, store);
            let named = (presets.iter()).find(|preset| preset.id == store.preset_default);
            vec![
                some(count(PRESET), |n| tf!("{n} 个自定义预设", n)),
                named.map(|preset| tf!("默认 {name}", name = preset.name.as_str())),
            ]
        }
        Class::Notify => vec![some(count(CHANNEL), |n| tf!("{n} 个通知渠道", n)), tokens],
        Class::Forges => vec![some(count(FORGE), |n| tf!("{n} 个网址", n)), tokens],
        Class::Mcp => vec![
            some(count(MCP), |n| tf!("{n} 个 MCP 服务", n)),
            some(secrets, |n| tf!("{n} 个密钥", n)),
        ],
        Class::Skills => vec![some(count(SKILL), |n| tf!("{n} 个技能", n))],
        Class::Memory => vec![some(count(MEMORY), |n| tf!("{n} 条记忆", n))],
        Class::Look => vec![Some(tr("外观、终端、快捷键、时区").to_string())],
    };
    let all: Vec<String> = all.into_iter().flatten().collect();
    match all.is_empty() {
        true => vec![tr("暂无").to_string()],
        false => all,
    }
}

/// 一台下面那行小字；`when` 把毫秒时刻写成字。
pub fn sub(row: &SyncRow, when: impl Fn(u64) -> String) -> String {
    let state = match (row.me, row.off, row.synced, row.at) {
        (true, true, ..) => tr("本机 · 已关闭").to_string(),
        (true, ..) => tr("本机").to_string(),
        (_, true, ..) => tr("已关闭").to_string(),
        _ if row.old => tr("需要更新 Kuai").to_string(),
        _ if row.check > 0 => tf!("{n} 项更改待核对设备码", n = row.check),
        (_, _, true, at) => tf!("已同步 · {time}", time = when(at)),
        (_, _, false, 0) => tr("未连接").to_string(),
        (_, _, false, at) => tf!("未连接 · 上次同步 {time}", time = when(at)),
    };
    match row.can {
        true => format!("{state} · {}", tr("可连接其他主机")),
        false => state,
    }
}

/// 名单里给 `machine` 起的名字：连过的记着是哪台。
fn listed<'a>(store: &'a Store, machine: &str) -> Option<&'a str> {
    let mut known = store.servers.iter().filter(|_| !machine.is_empty());
    let name = (known
        .find(|one| one.machine.as_deref() == Some(machine))?
        .name)
        .trim();
    (!name.is_empty()).then_some(name)
}

/// 机器标识 `machine` 是哪台：名单里起的名字，没有的用它自己报的。
pub fn host_name(store: &Store, status: &Status, machine: &str) -> String {
    let own = (store.replica.members.get(machine)).map(|member| member.name.trim());
    let listed = listed(store, machine);
    match listed.into_iter().chain(own).find(|name| !name.is_empty()) {
        Some(name) => name.to_string(),
        None if machine == status.me => tr("本机").to_string(),
        None => machine.to_string(),
    }
}

/// 能对一条不一样的做什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    /// 正在做，等着
    Wait,
    /// 没换上：重试
    Retry,
    /// 这台用着自己的：换成各台的，或者各台换成这台的
    Join,
}

/// `class` 类里和各台不一样的一条，写在「同步」页、各页的列表里。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Odd {
    pub key: String,
    pub name: String,
    pub text: String,
    pub act: Act,
}

/// 和各台不一样的几条。等着核对设备码的写在那台主机上（[`SyncRow::check`]），不在这里。
pub fn odds(
    store: &Store,
    status: &Status,
    class: Class,
    when: impl Fn(u64) -> String,
) -> Vec<Odd> {
    (status.items.iter())
        .filter(|item| class_of(&item.key) == Some(class))
        .filter_map(|item| {
            let act = match item.state {
                State::Pending => return None,
                State::Working if item.error.is_empty() => Act::Wait,
                State::Working => Act::Retry,
                State::Alone => Act::Join,
            };
            Some(Odd {
                key: item.key.clone(),
                name: called(status, item),
                text: told(store, status, item, &when),
                act,
            })
        })
        .collect()
}

/// 和这台一起同步 `class` 类的别的主机叫什么；这台关着的一台也没有。
pub fn partners(store: &Store, status: &Status, class: Class) -> Vec<String> {
    let rows = rows(store, status, class);
    if rows.iter().any(|row| row.me && row.off) {
        return Vec::new();
    }
    (rows.into_iter())
        .filter(|row| !row.me && !row.off && !row.old)
        .map(|row| row.name)
        .collect()
}

/// 在这台上删掉（插件是卸载）`key`，别处跟着删的写一句，放在确认框里；只动这台的是空的。
pub fn also_gone(store: &Store, status: &Status, key: &str) -> String {
    let Some(class) = class_of(key) else {
        return String::new();
    };
    let own = |item: &Item| item.key == key && item.state == State::Alone;
    let hosts = partners(store, status, class);
    if hosts.is_empty() || status.items.iter().any(own) {
        return String::new();
    }
    let hosts = match hosts.len() {
        1..=3 => hosts.join(tr("、")),
        n => tf!("其他 {n} 台主机", n),
    };
    match key.starts_with(PLUGIN) {
        true => tf!("{hosts} 上的也将卸载，已保存的数据保留。", hosts),
        false => tf!("{hosts} 上的也将删除。", hosts),
    }
}

/// 开着的几类最近的更改放在一起，新的在前，最多 `most` 条。
pub fn recent(store: &Store, status: &Status, most: usize) -> Vec<(Class, Change)> {
    let on = |class: &Class| store.replica.class_on(*class);
    let mut all: Vec<(Class, Change)> = (Class::ALL.into_iter().filter(on))
        .flat_map(|class| {
            let changes = changes(store, status, class, most);
            changes.into_iter().map(move |change| (class, change))
        })
        .collect();
    all.sort_by_key(|(_, change)| std::cmp::Reverse(change.at));
    all.truncate(most);
    all
}

/// 不在名单里的主机 `machine` 可以从同步里去掉（`sync.forget`）：不再用了的。
pub fn forgettable(store: &Store, status: &Status, machine: &str) -> bool {
    let listed = (store.servers.iter()).any(|one| one.machine.as_deref() == Some(machine));
    !machine.is_empty() && machine != status.me && !listed
}

/// 不同步的有哪些。
pub fn apart() -> &'static str {
    tr("仓库、工作区、定时任务、代理、休眠、开机启动、网页访问不同步。")
}

/// 和各台不一样的一条叫什么。
pub fn called(status: &Status, item: &Item) -> String {
    named(&status.me, &item.key, &item.name)
}

/// 主机 `me` 说的 `key` 叫什么，`name` 是账上记的（[`ledger::called`]）。
fn named(me: &str, key: &str, name: &str) -> String {
    let known = match key.split_once(':') {
        Some((DEFAULT, _)) => Some(tr("默认预设").to_string()),
        Some((LOOK, id)) => Part::find(id).map(|part| part.title().to_string()),
        Some((SOURCE, _)) => Some(crate::library::label(name, false)),
        // 没起名字的
        Some((CHANNEL, _)) => crate::offers::name_of(me, "notify", name),
        _ => None,
    };
    known.unwrap_or_else(|| name.to_string())
}

/// 它怎么个不一样，写成一句。`when` 把毫秒时刻写成字。
pub fn told(store: &Store, status: &Status, item: &Item, when: impl Fn(u64) -> String) -> String {
    let kind = item.key.split_once(':').map_or("", |(kind, _)| kind);
    let (used, agreed) = (item.used.as_ref(), item.agreed.as_ref());
    match item.state {
        State::Alone if agreed.is_none() || agreed == used => tr("不参与同步").to_string(),
        State::Alone => tr("不参与同步，与其他主机上的不同").to_string(),
        State::Working if !item.error.is_empty() => {
            let err = crate::i18n::restate(&item.error);
            tf!("未能同步：{err}", err = err.as_ref().unwrap_or(&item.error))
        }
        State::Working if kind == PLUGIN => match (used, agreed) {
            (None, _) => tr("正在安装…"),
            (_, None) => tr("正在卸载…"),
            _ => tr("正在更新…"),
        }
        .to_string(),
        State::Working => tr("正在同步…").to_string(),
        State::Pending => {
            let text = |fields: Option<&Fields>, name: &str| -> String {
                let value = fields.and_then(|fields| fields.get(name)?.as_str());
                value.unwrap_or_default().to_string()
            };
            let host = host_name(store, status, &item.at.by);
            let host = match item.unsure {
                true => tf!("{host}（未核实）", host),
                false => host,
            };
            let time = when(item.at.at);
            let (command, version) = (text(agreed, "command"), text(agreed, "version"));
            let other = |name: &str| text(used, name) != text(agreed, name);
            match (kind, used, agreed) {
                (PLUGIN, None, _) => tf!("在 {host} 上安装 · {time}", host, time),
                (PLUGIN, _, None) => tf!("已在 {host} 上卸载 · {time}", host, time),
                (PLUGIN, ..) if other("version") => {
                    tf!(
                        "已在 {host} 上更新到 {version} · {time}",
                        host,
                        version,
                        time
                    )
                }
                (PLUGIN, ..) if !other("commit") => {
                    tf!("设置已在 {host} 上修改 · {time}", host, time)
                }
                (_, None, _) => tf!("在 {host} 上添加 · {time}", host, time),
                (_, _, None) => tf!("已在 {host} 上删除 · {time}", host, time),
                (PRESET, ..) if other("command") => {
                    tf!("命令已在 {host} 上改为 {command}", host, command)
                }
                _ => tf!("已在 {host} 上修改 · {time}", host, time),
            }
        }
    }
}

/// 采用它会怎样，一句一行（问之前先写给人看）：带着命令的写出命令。
pub fn adopted(
    store: &Store,
    status: &Status,
    item: &Item,
    when: impl Fn(u64) -> String,
) -> Vec<String> {
    let mut lines = vec![tf!(
        "{name}：{text}",
        name = called(status, item),
        text = told(store, status, item, when)
    )];
    let texts = [
        ("command", tr("命令")),
        ("resume", tr("继续上次的对话")),
        ("home", tr("配置目录")),
    ];
    for (field, label) in texts {
        let value = |fields: &Option<Fields>| -> Option<String> {
            Some(fields.as_ref()?.get(field)?.as_str()?.to_string())
        };
        let now = value(&item.agreed);
        if let Some(now) = now.filter(|now| Some(now) != value(&item.used).as_ref()) {
            lines.push(format!(
                "  {}",
                tf!("{name}：{text}", name = label, text = now)
            ));
        }
    }
    lines
}

/// 不采用它、各台改回这台的会怎样，写成一句。
pub fn restored(status: &Status, item: &Item) -> String {
    let name = called(status, item);
    match (item.used.is_some(), item.key.split_once(':')) {
        (true, _) => tf!("各台主机上的「{name}」改回此主机的", name),
        (false, Some((PLUGIN, _))) => tf!("从各台主机上卸载「{name}」", name),
        (false, _) => tf!("从各台主机上删除「{name}」", name),
    }
}

/// 最近的一处更改。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Change {
    /// Unix 毫秒
    pub at: u64,
    pub text: String,
    /// 在哪台改的（机器标识）
    pub by: String,
}

/// `class` 类最近的更改，新的在前，最多 `most` 条。相邻的同一台、同一种、一秒内的合成一条。
pub fn changes(store: &Store, status: &Status, class: Class, most: usize) -> Vec<Change> {
    let all = match class {
        // 头一次连上认出是哪台，两条并成一条：不是谁改的
        Class::Hosts => {
            let mut log = logged(store, class);
            log.retain(|change| change.did != Did::Merge);
            log
        }
        Class::Ssh => logged(store, class),
        _ => (status.changes.get(class.id()))
            .cloned()
            .unwrap_or_default(),
    };
    let mut out: Vec<(Raw, usize)> = Vec::new();
    for change in all {
        if let Some((last, n)) = out.last_mut()
            && last.by == change.by
            && last.did == change.did
            && last.at.abs_diff(change.at) < 1000
        {
            *n += 1;
            continue;
        }
        if out.len() == most {
            break;
        }
        out.push((change, 1));
    }
    (out.into_iter())
        .map(|(change, n)| Change {
            at: change.at,
            text: text(&status.me, &change, n),
            by: change.by,
        })
        .collect()
}

fn text(me: &str, change: &Raw, n: usize) -> String {
    let name = named(me, &change.key, &change.name);
    let kind = change.key.split_once(':').map_or("", |(kind, _)| kind);
    match (change.did, n) {
        (Did::Add, 1) if kind == PLUGIN => tf!("安装 {name}", name),
        (Did::Remove, 1) if kind == PLUGIN => tf!("卸载 {name}", name),
        (did, 1) if kind == SOURCE => match did {
            Did::Add => tf!("添加插件源 {name}", name),
            Did::Remove => tf!("移除插件源 {name}", name),
            _ => tf!("修改插件源 {name}", name),
        },
        (_, 1) if kind == DEFAULT => tr("修改默认预设").to_string(),
        (_, 1) if kind == LOOK => tf!("修改 {name}", name),
        (_, n) if kind == LOOK => tf!("修改 {n} 项", n),
        (Did::Add, 1) => tf!("添加 {name}", name),
        (Did::Edit, 1) => tf!("修改 {name}", name),
        (Did::Remove, 1) => tf!("删除 {name}", name),
        (Did::Merge, 1) => tf!("合并 {name}", name),
        (Did::Add, n) => tf!("添加 {n} 项", n),
        (Did::Edit, n) => tf!("修改 {n} 项", n),
        (Did::Remove, n) => tf!("删除 {n} 项", n),
        (Did::Merge, n) => tf!("合并重复 {n} 项", n),
    }
}

/// 名单里 `id` 那台的名称：没起名字的用它自己报的，再没有写地址。
pub fn server_name(store: &Store, id: &str) -> Option<String> {
    let server = store.servers.iter().find(|server| server.id == id)?;
    let said = (server.machine.as_ref()).and_then(|machine| store.replica.members.get(machine));
    let names = [
        Some(server.name.as_str()),
        said.map(|one| one.name.as_str()),
    ];
    let name = (names.into_iter().flatten()).find(|name| !name.trim().is_empty());
    Some(name.map_or_else(|| server.shown_target(), str::to_string))
}

/// 名单里存的几类（[`crate::replica`]）的更改，新的在前。
fn logged(store: &Store, class: Class) -> Vec<Raw> {
    let ours =
        |key: &str| (key.split_once(':')).is_some_and(|(kind, _)| kinds_of(class).contains(&kind));
    let name = |kind: &str, id: &str| -> Option<String> {
        match kind {
            SERVER => server_name(store, id),
            HOST => store.host(id).map(|host| host.name.clone()),
            GROUP => store.group(id).map(|group| group.name.clone()),
            SNIPPET => {
                (store.snippets.iter().find(|item| item.id == id)).map(|item| item.name.clone())
            }
            FORWARD => {
                (store.forwards.iter().find(|item| item.id == id)).map(|item| item.name.clone())
            }
            KEY => store.key(id).map(|key| key.name.clone()),
            _ => None,
        }
    };
    let mut all = Vec::new();
    for (key, meta) in (store.replica.meta.iter()).filter(|(key, _)| ours(key)) {
        let named = key.split_once(':').and_then(|(kind, id)| name(kind, id));
        if let Some(name) = named {
            let latest = meta.touched(key.split_once(':').map_or("", |(kind, _)| kind));
            let did = match latest == meta.born() {
                true => Did::Add,
                false => Did::Edit,
            };
            all.push(ledger::change(key, latest, did, name));
        }
    }
    for (key, gone) in (store.replica.gone.iter()).filter(|(key, _)| ours(key)) {
        all.push(ledger::change(
            key,
            &gone.at,
            Did::Remove,
            gone.name.clone(),
        ));
    }
    for (key, merged) in (store.replica.merged.iter()).filter(|(key, _)| ours(key)) {
        all.push(ledger::change(
            key,
            &merged.at,
            Did::Merge,
            merged.name.clone(),
        ));
    }
    ledger::newest(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replica::{Member, Stamp};
    use crate::store::Op;
    use crate::sync::Peer;

    fn member(name: &str, digest: &str) -> Member {
        Member {
            name: name.into(),
            digests: [("plugins".to_string(), digest.to_string())].into(),
            at: 1,
            ..Default::default()
        }
    }

    #[test]
    fn 各台一行_和按钮上的字() {
        let mut store = Store::default();
        let status = Status {
            me: "m1".into(),
            digests: [("plugins".to_string(), "d".to_string())].into(),
            ..Default::default()
        };
        let rows = |store: &Store, status: &Status| rows(store, status, Class::Plugins);
        // 只有这台自己：不显示
        assert_eq!(label(&rows(&store, &status)), None);
        let members = &mut store.replica.members;
        members.insert("m1".into(), member("本台", "d"));
        members.insert("m2".into(), member("b", "x"));
        members.insert("m3".into(), member("a", "d"));
        members.insert("m4".into(), member("c", "x"));
        let set = |store: &mut Store, class, machine: &str| {
            let machine = machine.into();
            let on = false;
            let op = Op::SetSync { class, machine, on };
            assert!(store.apply(&[op], false).unwrap());
        };
        set(&mut store, Class::Plugins, "m3");
        // 别的类关着不影响
        set(&mut store, Class::Ssh, "");
        let peer = |server: &str, machine: &str, old| Peer {
            server: server.into(),
            machine: machine.into(),
            old,
            ..Default::default()
        };
        let status = Status {
            peers: vec![peer("s9", "", false), peer("s4", "m4", true)],
            ..status
        };
        let got = rows(&store, &status);
        // 这台在前，别的按名称；名单里还没连上过的也列上（名字取不到是空的）
        let names: Vec<_> = got.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["本台", "", "a", "b", "c"]);
        // 开着的别的（m2、m4、还没连上的）都和这台不一样
        assert_eq!(label(&got), Some(tr("未同步")));
        let digests = &mut store.replica.members.get_mut("m2").unwrap().digests;
        digests.insert("plugins".into(), "d".into());
        assert_eq!(label(&rows(&store, &status)), Some(tr("已同步")));
        let sub = |machine: &str| {
            let row = got.iter().find(|row| row.machine == machine).unwrap();
            super::sub(row, |_| "T".into())
        };
        assert_eq!(sub("m1"), tr("本机"));
        assert_eq!(sub("m3"), tr("已关闭"));
        assert_eq!(sub(""), tr("未连接"));
        assert_eq!(sub("m2"), tf!("未连接 · 上次同步 {time}", time = "T"));
        assert_eq!(sub("m4"), tr("需要更新 Kuai"));
        // 总开关关了
        set(&mut store, Class::Plugins, "");
        assert_eq!(label(&rows(&store, &status)), Some(tr("未开启同步")));
    }

    #[test]
    fn 主机名单一类_写哪几台可连接其他主机_本机没人作证也算() {
        use crate::pass::PassState::{Login, None as No};
        let mut store = Store::default();
        store.servers = vec![Default::default(), Default::default()];
        for (machine, name) in [("m1", "本台"), ("m2", "b"), ("m3", "c")] {
            (store.replica.members).insert(machine.into(), member(name, "d"));
        }
        let mut status = Status {
            me: "m1".into(),
            passes: [("m2".to_string(), Login), ("m3".to_string(), No)].into(),
            ..Default::default()
        };
        let able = |status: &Status| -> Vec<bool> {
            let rows = rows(&store, status, Class::Hosts).into_iter();
            rows.map(|row| row.can).collect()
        };
        assert_eq!(able(&status), [true, true, false]);
        assert_eq!(
            counts(&store, &status, Class::Hosts)[1],
            tf!("{n} 台可连接其他主机", n = 2)
        );
        let own = &rows(&store, &status, Class::Hosts)[0];
        assert_eq!(
            sub(own, |_| String::new()),
            format!("{} · {}", tr("本机"), tr("可连接其他主机"))
        );
        // 别的类不写
        assert!(!rows(&store, &status, Class::Plugins)[0].can);
        status.passes.insert("m1".into(), No);
        assert_eq!(able(&status), [false, true, false]);
    }

    #[test]
    fn 主机的名称照名单里起的() {
        let mut store = Store::default();
        let server = |id: &str, name: &str| crate::store::Server {
            id: id.into(),
            name: name.into(),
            machine: Some(id.replace('s', "m")),
            ..Default::default()
        };
        store.servers = vec![server("s1", "后台"), server("s2", " ")];
        for (machine, name) in [("m1", "pc-1"), ("m2", "pc-2"), ("m3", "pc-3")] {
            let members = &mut store.replica.members;
            members.insert(machine.into(), member(name, "d"));
        }
        let status = Status {
            me: "m0".into(),
            ..Default::default()
        };
        // 没起名字的、不在名单里的用它自己报的，都没有的写标识
        let named = |machine: &str| host_name(&store, &status, machine);
        let all = ["m0", "m1", "m2", "m3", "m9"].map(named);
        assert_eq!(all, [tr("本机"), "后台", "pc-2", "pc-3", "m9"]);
        let rows = rows(&store, &status, Class::Plugins);
        let row = rows.iter().find(|row| row.machine == "m1").unwrap();
        assert_eq!(row.name, "后台");
    }

    #[test]
    fn 更改写成一句_连着的合成一条() {
        let at = |at: u64, by: &str| Stamp { at, by: by.into() };
        let change = |key: &str, at: &Stamp, did, name: &str| {
            crate::ledger::change(key, at, did, name.to_string())
        };
        let list = vec![
            change("def:default", &at(9_000, "a"), Did::Edit, ""),
            change("plg:x", &at(8_000, "a"), Did::Add, "x"),
            change("plg:y", &at(7_500, "a"), Did::Add, "y"),
            change(
                "src:k",
                &at(6_000, "b"),
                Did::Remove,
                "https://github.com/acme/plugins",
            ),
            change("plg:x", &at(5_000, "b"), Did::Remove, "x"),
            change("pre:p", &at(4_000, "b"), Did::Edit, "检查"),
            // 没起名字的渠道：带来它的插件不在的写编号
            change("not:to-1", &at(3_000, "b"), Did::Add, "none/hook"),
        ];
        let status = Status {
            changes: [("plugins".to_string(), list)].into(),
            ..Default::default()
        };
        let texts = |most| -> Vec<String> {
            changes(&Store::default(), &status, Class::Plugins, most)
                .into_iter()
                .map(|change| format!("{} {}", change.text, change.by))
                .collect()
        };
        assert_eq!(
            texts(9),
            [
                format!("{} a", tr("修改默认预设")),
                format!("{} a", tf!("添加 {n} 项", n = 2)),
                format!("{} b", tf!("移除插件源 {name}", name = "acme/plugins")),
                format!("{} b", tf!("卸载 {name}", name = "x")),
                format!("{} b", tf!("修改 {name}", name = "检查")),
                format!("{} b", tf!("添加 {name}", name = "none/hook")),
            ]
        );
        assert_eq!(texts(2).len(), 2);
    }
}
