//! 主机名单（[`fr_front::roll`]）在电脑版上的动作：「可连接其他主机」的开关、答复请求、移除、退出名单。
//!
//! 说的都是本机的名单：窗口看着哪台都一样，动作交给本机的 kuaid。

use fr_core::i18n::tr;
use fr_core::pass::{PassAsk, PassState};
use fr_core::protocol::{ApiError, Elevate, method};
use fr_core::tf;
use fr_front::roll::{self, RollAct, RollRow, RollView};
use gpui_kit::component::WindowExt as _;
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::app_state::AppState;
use crate::machines::LOCAL;
use crate::sync::HostSync;
use crate::ui;

/// 本机的名单；还没读到的是 None。
pub fn view(app: &Entity<AppState>, cx: &mut App) -> Option<RollView> {
    let sync = HostSync::of(app, LOCAL, cx);
    let (store, status) = sync.read(cx).read(cx)?;
    Some(roll::roll(store, status))
}

/// 名单里 `server`（编号）的那几样。
pub fn row(app: &Entity<AppState>, server: &str, cx: &mut App) -> Option<RollRow> {
    let sync = HostSync::of(app, LOCAL, cx);
    let (store, status) = sync.read(cx).read(cx)?;
    roll::row(store, status, server)
}

/// 确认框里的字，见 [`roll::act`]。
pub fn act(app: &Entity<AppState>, what: &str, server: &str, cx: &mut App) -> RollAct {
    let live = app.read(cx).live_conn(server).is_some();
    let sync = HostSync::of(app, LOCAL, cx);
    let read = sync.read(cx).read(cx);
    read.map(|(store, status)| roll::act(store, status, what, server, live))
        .unwrap_or_default()
}

/// 问一句再做。
pub fn confirm(
    act: RollAct,
    window: &mut Window,
    cx: &mut App,
    action: impl Fn(&mut Window, &mut App) + 'static,
) {
    let body = match act.warn.is_empty() {
        true => act.body,
        false => format!("{}\n\n{}", act.body, act.warn),
    };
    ui::confirm_in(act.title, body, act.ok, act.danger, window, cx, action);
}

#[derive(Deserialize)]
struct Passed {
    #[serde(default)]
    elevate: Option<Elevate>,
}

/// 拨「可连接其他主机」：先问一句。
pub fn switch(app: &Entity<AppState>, server: &str, on: bool, window: &mut Window, cx: &mut App) {
    let says = act(app, if on { "on" } else { "off" }, server, cx);
    let (app, server) = (app.clone(), server.to_string());
    confirm(says, window, cx, move |window, cx| {
        let ask = PassAsk {
            server: server.clone(),
            state: match on {
                true => PassState::Login,
                false => PassState::None,
            },
            ..PassAsk::default()
        };
        pass(&app, ask, window, cx)
    });
}

/// 刚添加的 `server` 能不能连接其他主机，交给本机的 kuaid：它记着，连上、认出是哪台机器了再办。
pub fn wish(app: &Entity<AppState>, server: &str, on: bool, cx: &mut App) {
    let Some(conn) = app.read(cx).live_conn(LOCAL) else {
        return;
    };
    let ask = PassAsk {
        server: server.to_string(),
        state: match on {
            true => PassState::Login,
            false => PassState::None,
        },
        ..PassAsk::default()
    };
    let synced = app.update(cx, |app, _| app.synced(LOCAL));
    (cx.background_executor().spawn(async move {
        // 名单先存好，它才认得这一台
        synced.await;
        if let Err(err) = conn.host_act::<Passed>(method::HOST_PASS, &ask).await {
            log::warn!("Could not set host access: {err:#}");
        }
    }))
    .detach();
}

/// 答复一台（机器标识）的请求。
pub fn answer(
    app: &Entity<AppState>,
    machine: &str,
    allow: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let ask = PassAsk {
        machine: machine.to_string(),
        state: match allow {
            true => PassState::Login,
            false => PassState::None,
        },
        ..PassAsk::default()
    };
    pass(app, ask, window, cx);
}

/// 从菜单里允许一台（机器标识）的请求：先问一句。
pub fn allow(app: &Entity<AppState>, machine: &str, window: &mut Window, cx: &mut App) {
    let says = act(app, "on", machine, cx);
    let (app, machine) = (app.clone(), machine.to_string());
    confirm(says, window, cx, move |window, cx| {
        answer(&app, &machine, true, window, cx)
    });
}

/// `host.pass`。要核对设备码的弹框核对，要提权的弹 UAC。
pub fn pass(app: &Entity<AppState>, ask: PassAsk, window: &mut Window, cx: &mut App) {
    let Some(conn) = app.read(cx).live_conn(LOCAL) else {
        return;
    };
    let call = conn.host_act::<Passed>(method::HOST_PASS, &ask);
    let app = app.clone();
    (window.spawn(cx, async move |cx| {
        let done = async {
            match call.await?.elevate {
                Some(elevate) => crate::elevate::run_for(&conn, elevate).await,
                None => Ok(()),
            }
        };
        let done = done.await;
        cx.update(|window, cx| {
            let Err(err) = done else {
                return;
            };
            let check = ApiError::from_anyhow(&err).details["check"] == true;
            match check && ask.code.is_empty() {
                true => verify(&app, ask, window, cx),
                false => {
                    let note = crate::failure::from_text(&format!("{err:#}"));
                    window.push_notification(note, cx)
                }
            }
        })
        .ok();
    }))
    .detach();
}

/// 写等着的公钥：要提权的弹 UAC。没成的弹通知，返回的等到办完。
pub fn write_keys(app: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Task<()> {
    let Some(conn) = app.read(cx).live_conn(LOCAL) else {
        return Task::ready(());
    };
    let call = conn.host_act::<Passed>(method::HOST_KEYS, &serde_json::json!({}));
    window.spawn(cx, async move |cx| {
        let done = async {
            match call.await?.elevate {
                Some(elevate) => crate::elevate::run_for(&conn, elevate).await,
                None => Ok(()),
            }
        };
        if let Err(err) = done.await {
            let text = format!("{err:#}");
            cx.update(|window, cx| window.push_notification(crate::failure::from_text(&text), cx))
                .ok();
        }
    })
}

/// 这台没亲自连过它，公钥是别的主机转来的：核对设备码再允许。
fn verify(app: &Entity<AppState>, ask: PassAsk, window: &mut Window, cx: &mut App) {
    let sync = HostSync::of(app, LOCAL, cx);
    let read = sync
        .read(cx)
        .read(cx)
        .map(|(store, status)| roll::check_of(store, status, &ask.machine, &ask.server));
    let Some((name, code)) = read.filter(|(_, code)| !code.is_empty()) else {
        let note = crate::failure::from_text(tr("尚未收到该主机的设备码"));
        return window.push_notification(note, cx);
    };
    let text = tf!(
        "在 {name} 上打开「管理此主机 › 连接」，核对底部的设备码。与下面的不一致时，请勿允许。",
        name = name.as_str()
    );
    let app = app.clone();
    ui::confirm_in(
        tf!("核对 {name} 的设备码", name = name.as_str()),
        format!("{text}\n\n{code}"),
        tr("一致，允许"),
        false,
        window,
        cx,
        move |window, cx| {
            let ask = PassAsk {
                code: code.clone(),
                ..ask.clone()
            };
            pass(&app, ask, window, cx)
        },
    );
}

/// 请本机的 kuaid 做一件不用等结果的事（`host.ask`、`host.leave`），没做成说一声。
pub fn tell(
    app: &Entity<AppState>,
    method: &'static str,
    params: impl Serialize,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(conn) = app.read(cx).live_conn(LOCAL) else {
        return;
    };
    let call = conn.host_act::<serde_json::Value>(method, params);
    (window.spawn(cx, async move |cx| {
        if let Err(err) = call.await {
            let note = crate::failure::from_text(&format!("{err:#}"));
            cx.update(|window, cx| window.push_notification(note, cx))
                .ok();
        }
    }))
    .detach();
}

/// 请求登录其他主机；`cancel` 是撤回。
pub fn ask(app: &Entity<AppState>, cancel: bool, window: &mut Window, cx: &mut App) {
    tell(
        app,
        method::HOST_ASK,
        json!({ "cancel": cancel }),
        window,
        cx,
    );
}

/// 知道被移除了，不用再说。
pub fn dismiss_gone(app: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    tell(app, method::HOST_LEAVE, json!({}), window, cx);
}

/// 「退出主机名单…」、关掉本机的「可连接其他主机」：先问一句。
pub fn leave(app: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let app_ = app.clone();
    confirm(act(app, "leave", "", cx), window, cx, move |window, cx| {
        tell(&app_, method::HOST_LEAVE, json!({}), window, cx)
    });
}

/// 「更换标识…」：本机和另一台标识相同，`run` 见 [`RollView::renew`]。先问一句。
pub fn renew(app: &Entity<AppState>, run: String, window: &mut Window, cx: &mut App) {
    let app_ = app.clone();
    confirm(act(app, "renew", "", cx), window, cx, move |window, cx| {
        tell(&app_, method::HOST_RENEW, json!({ "run": run }), window, cx)
    });
}

pub fn close_own(app: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let app_ = app.clone();
    confirm(act(app, "close", "", cx), window, cx, move |window, cx| {
        ask(&app_, true, window, cx)
    });
}
