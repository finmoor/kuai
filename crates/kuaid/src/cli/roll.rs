//! 主机名单：`kuai host invite`、`join`、`allow`、`deny`、`ask`、`leave`。规矩在常驻进程里（见 [`crate::let_in`]、
//! [`crate::join`]）。

use std::time::Duration;

use anyhow::{Result, bail};
use fr_core::i18n::tr;
use fr_core::join::{JoinAsk, Joined, StartAsk, Started, State};
use fr_core::pass::{PassAsk, PassState};
use fr_core::protocol::{ApiError, Elevate, method as m};
use fr_core::store::{Server, Store};
use fr_core::sync::Status;
use fr_core::tf;
use serde::Deserialize;
use serde_json::json;

use super::client::Client;
use super::out::{self, Ctx};

#[derive(Default, Deserialize)]
struct Passed {
    #[serde(default)]
    elevate: Option<Elevate>,
}

/// 要以管理员身份写公钥的：弹 UAC，等它办完。
#[cfg(windows)]
fn finish(client: &mut Client, elevate: Option<Elevate>) -> Result<()> {
    let Some(elevate) = elevate else {
        return Ok(());
    };
    let ran = crate::logon::run_elevated(&elevate)?;
    let wait = json!({ "token": elevate.token, "cancel": !ran });
    match ran {
        true => client.call(m::PAIR_WAIT, wait).map(drop),
        false => {
            let _ = client.call(m::PAIR_WAIT, wait);
            Err(super::out::cancelled())
        }
    }
}

#[cfg(not(windows))]
fn finish(_: &mut Client, _: Option<Elevate>) -> Result<()> {
    Ok(())
}

/// 生成加入码，等到有主机用它加入（过期、按 Ctrl+C 就作废）。
pub fn invite(ctx: &Ctx, client: &mut Client, address: Option<String>) -> Result<()> {
    let address = address.unwrap_or_default();
    let made: Started = client.call_as(m::HOST_JOIN_START, json!(StartAsk { address }))?;
    finish(client, made.elevate.clone())?;
    match (ctx.json, ctx.quiet) {
        (true, _) => out::json_line(&json!({
            "code": made.code, "text": made.text, "user": made.user,
            "addresses": made.addresses, "expires": made.expires,
        }))?,
        (_, true) => out::ids([made.text.as_str()])?,
        _ => {
            out::fields(&[
                (tr("加入码"), made.code.clone()),
                (tr("主机地址"), made.addresses.join(tr("、"))),
                (tr("用户名"), made.user.clone()),
            ])?;
            outln!("{}", made.text);
            errln!("{}", tr("10 分钟内有效，仅可使用一次。正在等待新主机加入…"));
        }
    }
    let name = loop {
        std::thread::sleep(Duration::from_secs(1));
        let state: State = client.call_as(m::HOST_JOIN_STATE, json!({ "id": made.id }))?;
        if !state.waiting {
            break state.name;
        }
    };
    if name.is_empty() {
        bail!("{}", tr("加入码已失效"));
    }
    match (ctx.json, ctx.quiet) {
        (true, _) => out::json_line(&json!({ "joined": name })),
        (_, true) => Ok(()),
        _ => {
            outln!("{}", tf!("{name} 已加入", name));
            Ok(())
        }
    }
}

/// 拿着加入码加入已有的主机。
pub fn join(
    ctx: &Ctx,
    client: &mut Client,
    code: String,
    destination: Option<String>,
) -> Result<()> {
    let destination = destination.unwrap_or_default();
    // 短码里没有地址
    if destination.trim().is_empty() && fr_core::join::clean(&code).is_some() {
        return Err(out::usage(tr(
            "使用 12 位的短码时，请用 --from 指定已有主机",
        )));
    }
    let ask = JoinAsk {
        code,
        destination,
        ..JoinAsk::default()
    };
    let joined: Joined = client.call_as(m::HOST_JOIN, json!(ask))?;
    let elevated = finish(client, joined.elevate.clone());
    match (ctx.json, ctx.quiet) {
        (true, _) => out::json(&json!({
            "server": joined.server, "name": joined.name, "hosts": joined.hosts,
        }))?,
        (_, true) => out::ids([joined.server.as_str()])?,
        _ => outln!(
            "{}",
            tf!("已加入。名单中另有 {n} 台主机。", n = joined.hosts)
        ),
    }
    elevated
}

/// 允许、不允许名单里的一台连接其他主机。
pub fn pass(
    ctx: &Ctx,
    client: &mut Client,
    server: &Server,
    on: bool,
    code: Option<String>,
) -> Result<()> {
    let name = server.name.as_str();
    let (impact, question) = match on {
        true => (
            tf!("{name} 将能登录名单中的所有主机，包括此主机。", name),
            tf!("允许 {name} 连接其他主机？", name),
        ),
        false => (
            tf!("{name} 与其他主机的连接将断开。其他主机仍可连接它。", name),
            tf!("不允许 {name} 连接其他主机？", name),
        ),
    };
    out::confirm(ctx, &[impact], &question)?;
    let ask = PassAsk {
        server: server.id.clone(),
        state: match on {
            true => PassState::Login,
            false => PassState::None,
        },
        code: code.unwrap_or_default(),
        ..PassAsk::default()
    };
    match client.call_as::<Passed>(m::HOST_PASS, json!(ask)) {
        Ok(done) => finish(client, done.elevate),
        Err(err) if ApiError::from_anyhow(&err).details["check"] == true => bail!(
            "{}",
            tf!(
                "请在 {name} 的「管理此主机 › 同步」中核对设备码，再用 --code 指定。",
                name
            )
        ),
        Err(err) => Err(err),
    }
}

/// 请求连接其他主机，或者撤回、放弃。
pub fn ask(ctx: &Ctx, client: &mut Client, cancel: bool) -> Result<()> {
    if cancel {
        out::confirm(ctx, &[], tr("不再连接其他主机？"))?;
    }
    client.call(m::HOST_ASK, json!({ "cancel": cancel }))?;
    if !cancel && !ctx.quiet && !ctx.json {
        outln!("{}", tr("等待允许"));
    }
    Ok(())
}

/// 退出名单。
pub fn leave(ctx: &Ctx, client: &mut Client) -> Result<()> {
    let impact = tr("此主机将从所有主机的名单中移除，并停止同步。会话和文件不受影响。");
    out::confirm(ctx, &[impact.to_string()], tr("退出主机名单？"))?;
    client.call(m::HOST_LEAVE, json!({})).map(drop)
}

/// `new` 接替 `old`。
pub fn succeed(ctx: &Ctx, client: &mut Client, new: &Server, old: &Server) -> Result<()> {
    let question = tf!(
        "将使用 {name} 的名称和设置，并将 {name} 从名单中移除。继续？",
        name = old.name.as_str()
    );
    out::confirm(ctx, &[], &question)?;
    client
        .call(m::HOST_SUCCEED, json!({ "old": old.id, "id": new.id }))
        .map(drop)
}

/// 克隆出来的主机换标识。
pub fn renew(ctx: &Ctx, client: &mut Client) -> Result<()> {
    let impact =
        tr("请仅在克隆出来的主机上更换。更换后此主机退出名单，需重新加入。会话和文件不受影响。");
    out::confirm(ctx, &[impact.to_string()], tr("更换此主机的标识？"))?;
    let status: Status = client.call_as(m::SYNC_STATUS, json!({}))?;
    client
        .call(m::HOST_RENEW, json!({ "run": status.run }))
        .map(drop)
}

/// 名单里的 `server` 连到哪：没填地址的是它自己报的头一个。
pub fn target(store: &Store, server: &Server) -> String {
    let shown = server.shown_target();
    let machine = server.machine.as_deref().unwrap_or_default();
    match store.replica.members.get(machine) {
        Some(member) if shown.is_empty() => (member.addrs.first())
            .map(|address| match member.user.is_empty() {
                true => address.clone(),
                false => format!("{}@{address}", member.user),
            })
            .unwrap_or_default(),
        _ => shown,
    }
}

/// 名单里的 `server` 能不能连接其他主机；没连上过的、插件接入的说不上来。
pub fn access(client: &mut Client, store: &Store, server: &str) -> Option<bool> {
    let machine = store.server(server)?.machine.clone()?;
    let status: Status = client.call_as(m::SYNC_STATUS, json!({})).ok()?;
    status
        .passes
        .contains_key(&machine)
        .then(|| status.able(&machine))
}
