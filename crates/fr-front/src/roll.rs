//! 主机名单写给人看（名单怎么同步见 [`fr_core::replica`]，谁能登录谁见 [`fr_core::pass`]）：主机菜单、「管理此主机 › 连接」
//! 里的「可连接其他主机」、本机那一页、请求和各个确认框。三端用同一份。
//!
//! 看的都是一份名单：`store` 是它所在那台的状态文件，`status` 是那台 `sync.status` 的结果，「本机」指那台。

use fr_core::i18n::{tr, trc};
use fr_core::pair::Address;
use fr_core::pass::PassState;
use fr_core::replica::Member;
use fr_core::ssh::Target;
use fr_core::store::{Op, Server, Store};
use fr_core::sync::{Status, code};
use fr_core::sync_view::host_name;
use fr_core::tf;
use serde::Serialize;

/// 名单和本机。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RollView {
    /// 名单里有别的主机；没有的给「加入已有主机…」，不显示开关
    pub listed: bool,
    /// 本机能连接其他主机；不能的菜单里只列本机，给「连接其他主机…」
    pub can: bool,
    /// 本机已经请求，等别处允许
    pub asked: bool,
    /// 在别处被移除了：写一句，给「重新加入…」
    pub gone: bool,
    /// 名单里另外有几台
    pub others: u32,
    /// 能允许本机的几台（名称）
    pub able: Vec<String>,
    /// 「在其他主机上允许」下面那一句
    pub ask: String,
    /// 等在本机上答复的请求；本机自己不能连接其他主机的答复不了，是空的
    pub asks: Vec<RollAsk>,
    /// 有主机的公钥等着以管理员身份写进、删掉：写成一句话，没有是空的
    pub waiting: String,
    /// 有主机和另一台的标识相同（克隆出来的系统），暂停了同步：写成一句话，没有是空的
    pub twin: String,
    /// 说的是本机，能在这里换标识：`host.renew` 的 `run`；不是的是空的
    pub renew: String,
    pub own: RollOwn,
}

/// 一台请求连接其他主机。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RollAsk {
    pub machine: String,
    pub name: String,
    /// 「… 请求连接其他主机」
    pub text: String,
}

/// 本机那一页。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RollOwn {
    /// 名单里自己那条的编号
    pub server: String,
    pub machine: String,
    pub name: String,
    /// 自动获取的地址（`地址:端口`），不能改
    pub addresses: Vec<String>,
    /// 另外填的地址：公网的、做了端口映射的
    pub public: String,
    pub user: String,
    /// SSH 服务开着；还不知道的也算开着
    pub ssh: bool,
    pub port: u16,
    /// 设备码
    pub code: String,
    /// 「可连接其他主机」下面那一句
    pub note: String,
    /// 能接替的几台，见 [`RollRow::heirs`]
    pub heirs: Vec<RollHeir>,
}

/// 可以由新加的一台接替的：重装系统以前的那条。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RollHeir {
    /// 名单里的编号
    pub server: String,
    pub name: String,
}

/// 名单里别的一台的「可连接其他主机」。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RollRow {
    /// 名单里的编号
    pub server: String,
    /// 还没连上过的是空的
    pub machine: String,
    pub name: String,
    /// 显示这个开关：经 SSH 连的、不是插件自动列出的
    pub shown: bool,
    pub on: bool,
    /// 本机自己都不能的改不了
    pub fixed: bool,
    pub note: String,
    /// 它自己报的地址，填着的那个不重复列
    pub addresses: Vec<String>,
    /// 它能接替的几台：它加入以后再没连上过的。有才给「接替其他主机…」
    pub heirs: Vec<RollHeir>,
}

/// 一个确认框。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RollAct {
    pub title: String,
    pub body: String,
    /// 醒目的一句；没有是空的
    pub warn: String,
    /// 确认按钮上的字
    pub ok: String,
    /// 确认按钮用警示色
    pub danger: bool,
}

fn note(on: bool) -> String {
    match on {
        true => tr("可连接名单中的所有主机"),
        false => tr("仅供其他主机连接"),
    }
    .to_string()
}

fn member<'a>(store: &'a Store, machine: &str) -> Option<&'a Member> {
    (store.replica.members.get(machine)).filter(|one| !one.is_gone())
}

/// 本机能连接其他主机：没人说过不行就行。
pub fn can(status: &Status) -> bool {
    status.able(&status.me)
}

/// 它自己报的地址，写成 `地址:端口`。
fn said(member: &Member) -> Vec<Address> {
    let port = if member.ssh.port == 0 {
        22
    } else {
        member.ssh.port
    };
    (member.addrs.iter())
        .map(|host| Address {
            host: host.clone(),
            port,
        })
        .collect()
}

/// 填着的地址（目标，写法见 [`Target`]）。
fn filled(server: &Server) -> impl Iterator<Item = &String> {
    [&server.destination]
        .into_iter()
        .chain(&server.also)
        .filter(|one| !one.is_empty())
}

fn address(destination: &str) -> Address {
    let target = Target::parse(destination);
    Address {
        port: target.port.parse().unwrap_or(22),
        host: target.host,
    }
}

/// 本机那条里另外填的地址：填着的里头，头一个不是自己报的。
fn public<'a>(own: &'a Server, member: Option<&Member>) -> Option<&'a String> {
    let own_addresses = member.map(said).unwrap_or_default();
    filled(own).find(|one| !own_addresses.contains(&address(one)))
}

/// `new` 能接替的：名单里另外的，`new` 加入以后再没连上过、现在也连不上。
fn heirs(store: &Store, status: &Status, new: &Server) -> Vec<RollHeir> {
    let born = (store.replica.meta.get(&format!("m:{}", new.id))).map(|meta| meta.born().at);
    let (Some(born), true) = (born, can(status) && new.machine.is_some()) else {
        return Vec::new();
    };
    let lost = |server: &&Server| {
        let peer = status.peers.iter().find(|peer| peer.server == server.id);
        peer.is_some_and(|peer| peer.error.is_some() && peer.ok_at.is_none_or(|at| at < born))
    };
    (store.servers.iter())
        .filter(|one| one.id != new.id && one.machine.is_some() && one.machine != new.machine)
        .filter(lost)
        .map(|one| RollHeir {
            server: one.id.clone(),
            name: one.name.clone(),
        })
        .collect()
}

/// 和另一台主机标识相同的，写成一句话。本机的先说：能在这里换。
pub(crate) fn twin(store: &Store, status: &Status) -> String {
    if status.twins.contains(&status.me) {
        return tr("此主机与另一台主机的标识相同，已暂停同步").to_string();
    }
    let names: Vec<String> = (status.twins.iter())
        .map(|machine| host_name(store, &status.me, machine))
        .collect();
    match names.is_empty() {
        true => String::new(),
        false => tf!(
            "{names} 与另一台主机的标识相同，已暂停同步。请在克隆出来的主机上打开「管理此主机 › 连接」，更换标识。",
            names = names.join(tr("、"))
        ),
    }
}

pub fn roll(store: &Store, status: &Status) -> RollView {
    let me = &status.me;
    let mine = member(store, me);
    let (can, others) = (can(status), store.servers.len());
    let names = |machines: &mut dyn Iterator<Item = &String>| -> Vec<String> {
        let mut names: Vec<String> = machines
            .map(|machine| host_name(store, &status.me, machine))
            .collect();
        names.sort();
        names
    };
    let mut others_able = (status.passes.iter())
        .filter(|(machine, state)| *machine != me && **state == PassState::Login)
        .map(|(machine, _)| machine);
    let able = names(&mut others_able);
    let ssh = mine.is_none_or(|one| one.ssh.is_unknown() || one.ssh.on);
    // 登录不了别的主机，请求靠它们连过来取：没开 SSH 的送不到
    let ask = match (ssh, able.is_empty()) {
        (false, _) => tr("此主机未开启 SSH 服务，其他主机收不到请求").to_string(),
        (true, true) => tr("向其他主机发送请求").to_string(),
        (true, false) => tf!("向 {names} 发送请求", names = able.join(tr("、"))),
    };
    RollView {
        listed: others > 0,
        can,
        asked: !can && status.asks.contains(me),
        gone: status.out,
        others: others as u32,
        able,
        ask,
        asks: (status.asks.iter())
            .filter(|machine| can && *machine != me)
            .map(|machine| {
                let name = host_name(store, &status.me, machine);
                RollAsk {
                    machine: machine.clone(),
                    text: tf!("{name} 请求连接其他主机", name = name.as_str()),
                    name,
                }
            })
            .collect(),
        waiting: waiting(store, status),
        twin: twin(store, status),
        renew: match status.twins.contains(me) {
            true => status.run.clone(),
            false => String::new(),
        },
        own: RollOwn {
            heirs: (store.own.as_ref())
                .map(|own| heirs(store, status, own))
                .unwrap_or_default(),
            server: (store.own.as_ref())
                .map(|own| own.id.clone())
                .unwrap_or_default(),
            machine: me.clone(),
            name: store.called.clone(),
            addresses: (mine.map(said).unwrap_or_default().iter())
                .map(Address::with_port)
                .collect(),
            public: (store.own.as_ref())
                .and_then(|own| public(own, mine))
                .map(|one| match address(one) {
                    one if one.port == 22 => one.host,
                    one => one.with_port(),
                })
                .unwrap_or_default(),
            user: mine.map(|one| one.user.clone()).unwrap_or_default(),
            ssh,
            port: mine.map_or(22, |one| one.ssh.port.max(1)),
            code: status.code.clone(),
            note: note(can),
        },
    }
}

/// 等着以管理员身份改的公钥：是哪几台的，要添加还是删除。都没有是空的。
fn waiting(store: &Store, status: &Status) -> String {
    if status.waiting.is_empty() {
        return String::new();
    }
    let adds = |machine: &String| status.passes.get(machine) == Some(&PassState::Login);
    let (add, drop): (Vec<&String>, Vec<&String>) =
        status.waiting.iter().partition(|machine| adds(machine));
    let names = |machines: &[&String]| -> Vec<String> {
        let mut names: Vec<String> = (machines.iter())
            .map(|machine| host_name(store, &status.me, machine))
            .collect();
        names.sort();
        names.dedup();
        names
    };
    // 没听说过名称的只有标识，写出来认不得
    let known =
        (status.waiting.iter()).all(|machine| host_name(store, &status.me, machine) != **machine);
    match (add.is_empty(), drop.is_empty()) {
        (false, true) if known => tf!(
            "尚未添加 {names} 的登录公钥，需要管理员权限",
            names = names(&add).join(tr("、"))
        ),
        (true, false) if known => tf!(
            "尚未删除 {names} 的登录公钥，需要管理员权限",
            names = names(&drop).join(tr("、"))
        ),
        _ => tr("此主机的登录公钥待更新，需要管理员权限").to_string(),
    }
}

/// 名单里的 `server`（编号）；没有这台是 None。
pub fn row(store: &Store, status: &Status, server: &str) -> Option<RollRow> {
    let server = store.server(server)?;
    let machine = server.machine.clone().unwrap_or_default();
    let on = match machine.is_empty() {
        true => status.wishes.contains(&server.id),
        false => status.able(&machine) || status.wishes.contains(&server.id),
    };
    let known: Vec<Address> = filled(server).map(|one| address(one)).collect();
    Some(RollRow {
        name: server.name.clone(),
        shown: server.reach.is_none() && (store.servers.iter()).any(|one| one.id == server.id),
        on,
        fixed: !can(status),
        note: note(on),
        addresses: (member(store, &machine).map(said).unwrap_or_default().iter())
            .filter(|one| !known.contains(one))
            .map(|one| one.host.clone())
            .collect(),
        heirs: heirs(store, status, server),
        server: server.id.clone(),
        machine,
    })
}

/// 确认框。`what`：`on` 允许、`off` 不允许、`remove` 移除（`server` 是名单里的编号，请求是机器标识），`close` 本机不再
/// 连接其他主机、`leave` 退出名单、`renew` 换标识（`server` 不看），`succeed` 接替别的主机。`live` 是那台现在连得上。
pub fn act(store: &Store, status: &Status, what: &str, server: &str, live: bool) -> RollAct {
    let name = match store.server(server) {
        Some(server) => server.name.clone(),
        // 手机上问的是电脑自己
        None if server == status.me => store.called.clone(),
        None => host_name(store, &status.me, server),
    };
    let name = name.as_str();
    let says = |title: String, body: String, ok: &str, danger: bool| RollAct {
        title,
        body,
        ok: ok.to_string(),
        danger,
        warn: String::new(),
    };
    match what {
        "on" => says(
            tf!("允许 {name} 连接其他主机？", name),
            tf!("{name} 将能登录名单中的所有主机，包括此主机。", name),
            tr("允许"),
            false,
        ),
        "off" => says(
            tf!("不允许 {name} 连接其他主机？", name),
            tf!("{name} 与其他主机的连接将断开。其他主机仍可连接它。", name),
            tr("不允许"),
            false,
        ),
        "close" => says(
            tr("不再连接其他主机？").to_string(),
            tr("重新打开需要在其他主机上允许。").to_string(),
            trc("开关", "关闭"),
            false,
        ),
        "renew" => says(
            tr("更换此主机的标识？").to_string(),
            tr("请仅在克隆出来的主机上更换。更换后此主机退出名单，需重新加入。会话和文件不受影响。").to_string(),
            tr("更换"),
            true,
        ),
        "succeed" => says(
            tr("接替其他主机").to_string(),
            tf!(
                "{name} 将使用所选主机的名称和设置，所选主机从名单中移除。",
                name
            ),
            tr("接替"),
            false,
        ),
        "leave" => says(
            tr("退出主机名单？").to_string(),
            tr("此主机将从所有主机的名单中移除，并停止同步。会话和文件不受影响。").to_string(),
            trc("名单", "退出"),
            true,
        ),
        _ => {
            // 经它连接的几台
            let users: Vec<&str> = (store.servers.iter())
                .filter(|one| one.jump.as_deref() == Some(server))
                .map(|one| one.name.as_str())
                .collect();
            let jump = match users.is_empty() {
                true => String::new(),
                false => tf!(
                    "{names} 经此主机连接，移除后改为直接连接，需重新选择跳板机。\n",
                    names = users.join(tr("、"))
                ),
            };
            let body = tr(
                "将从所有主机的名单中移除，并撤销它登录其他主机的权限。它的会话和文件不受影响。",
            );
            RollAct {
                warn: match live {
                    true => String::new(),
                    false => tf!("{name} 离线。如已丢失，请修改其中保存过的主机密码。", name),
                },
                ..says(
                    tf!("移除 {name}？", name),
                    format!("{jump}{body}"),
                    tr("移除主机"),
                    true,
                )
            }
        }
    }
}

/// 核对请求、要允许的那台（机器标识；空的看名单里的编号 `server`）：叫什么、设备码（还没收到是空的）。
pub fn check_of(store: &Store, status: &Status, machine: &str, server: &str) -> (String, String) {
    let listed = store.server(server).and_then(|one| one.machine.clone());
    let machine = match machine.is_empty() {
        true => listed.unwrap_or_default(),
        false => machine.to_string(),
    };
    (
        host_name(store, &status.me, &machine),
        check_code(store, &machine),
    )
}

/// 本机那一页的「保存」：改名称、公网地址。填得不对的是原因。
pub fn save_own(
    store: &Store,
    status: &Status,
    name: &str,
    typed: &str,
) -> Result<Vec<Op>, String> {
    let mine = member(store, &status.me);
    let typed = typed.trim();
    let wanted = match typed.is_empty() {
        true => None,
        false => {
            let mut target = Target::parse(typed);
            if target.user.is_empty() {
                target.user = mine.map(|one| one.user.clone()).unwrap_or_default();
            }
            let destination = target.compose();
            if target.host.is_empty() || !Target::well_formed(&destination) {
                return Err(tr("主机地址格式不正确").to_string());
            }
            Some(destination)
        }
    };
    let mut ops = Vec::new();
    if name.trim() != store.called {
        ops.push(Op::SetLabel {
            label: name.trim().to_string(),
        });
    }
    if let Some(own) = &store.own {
        let was = public(own, mine).cloned();
        let same = match (&was, &wanted) {
            (Some(was), Some(now)) => address(was) == address(now),
            (None, None) => true,
            _ => false,
        };
        if !same {
            let kept = filled(own).filter(|one| Some(*one) != was.as_ref());
            let kept = kept.filter(|one| Some(*one) != wanted.as_ref()).cloned();
            let mut all = wanted.iter().cloned().chain(kept);
            let mut server = own.clone();
            server.destination = all.next().unwrap_or_default();
            server.also = all.collect();
            // 名称一起改的在上面那条里，这里带上新的，不改回去
            server.name = match ops.is_empty() {
                true => own.name.clone(),
                false => name.trim().to_string(),
            };
            ops.push(Op::SetServer { server });
        }
    }
    Ok(ops)
}

/// 本机起的名字；没起、用着计算机名的是空的。
pub fn given_name(store: &Store) -> String {
    let own = store.own.as_ref().map(|own| own.name.clone());
    own.filter(|name| !name.is_empty())
        .unwrap_or_else(|| store.label.clone())
}

/// `machine` 的设备码；还没收到它的公钥是空的。
fn check_code(store: &Store, machine: &str) -> String {
    member(store, machine).map_or(String::new(), |member| code(&member.key))
}

#[cfg(test)]
#[path = "roll_tests.rs"]
mod tests;
