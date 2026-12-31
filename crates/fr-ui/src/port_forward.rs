//! 终端里打印的主机上的本地网址（`http://localhost:3000`）：在本机浏览器里直接打开连的是本机，
//! 不是主机。按住 Ctrl 单击（或右键「在浏览器中打开」）这样的网址时，先问一句，确认后请本机的 kuaid
//! 把主机上的这个端口转到本机（它另起一个只做转发的 ssh，见 [`Connection::host_forward`]），再在
//! 浏览器里打开转过来的地址。
//!
//! - 本机端口尽量和主机上的一样（3000 转到本机 3000），被占了就随便挑一个空的（本机的 kuaid 挑）。
//! - 同一台主机的同一个端口只转一次，之后再点直接打开；转发断了（断线、主机重启，主机的设置改了、
//!   停用了由本机的 kuaid 停掉）下次点重新转。
//! - 转发一直开着，退出 Kuai 时结束（[`stop_all`]）；主机页右上角的 ⋯ 里可以停掉一个（[`stop`]、
//!   [`active`]）。
//! - 经由别的主机连接的主机（`sa>sb`）也一样：本机的 kuaid 请那台把端口转过去，再转过来。
//!
//! [`Connection::host_forward`]: fr_channel::Connection::host_forward

use std::collections::HashMap;

use fr_channel::ForwardStream;
use fr_core::i18n::tr;
use fr_core::protocol::HostForward;
use fr_core::tf;
use futures::StreamExt as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

use crate::app_state::AppState;

/// 一个开着的转发。
struct Forward {
    /// 本机端口
    local: u16,
    /// 第几条：断了的那条只拿掉自己，不碰同一个端口上后开的
    serial: u64,
    /// 守着它的任务：丢掉就是停下（流跟着丢弃，本机的 kuaid 结束那个 ssh）
    _keep: Task<()>,
}

/// 开着的转发：（主机 id、主机上的端口）→ 转发。
#[derive(Default)]
struct Forwards {
    open: HashMap<(String, u16), Forward>,
    serial: u64,
}

impl Global for Forwards {}

/// 主机 `host` 上的终端里点了 `url`（[`fr_core::term_link::loopback`] 认出来的本地地址）：转发好了直接打开，没转发先问。
pub fn open(app: Entity<AppState>, host: String, url: String, window: &mut Window, cx: &mut App) {
    let Some((port, tail)) = fr_core::term_link::loopback(&url) else {
        return crate::shell::report(crate::shell::open_link(&url), window, cx);
    };
    if app.read(cx).server_disabled(&host) {
        let text = tr("主机已停用");
        window.push_notification(Notification::warning(text), cx);
        return;
    }
    // 已经转发着：直接打开
    let existing = cx
        .try_global::<Forwards>()
        .and_then(|forwards| Some(forwards.open.get(&(host.clone(), port))?.local));
    if let Some(local) = existing {
        return open_local(local, &tail, window, cx);
    }
    let Some((name, _)) = app.read(cx).forward_names(&host) else {
        let text = tr("未找到主机设置");
        window.push_notification(Notification::warning(text), cx);
        return;
    };
    let description = tf!(
        "将把 {name} 的端口 {port} 转发到本机并在浏览器中打开。退出 Kuai 时停止转发。",
        name = &name,
        port
    );
    crate::ui::confirm_in(
        tf!("转发主机端口 {port}？", port),
        description,
        tr("转发并打开"),
        false,
        window,
        cx,
        move |window, cx| start(app.clone(), host.clone(), port, tail.clone(), window, cx),
    );
}

/// 悄悄转着的一条（插件页面里的网页）：不进主机页的清单，丢掉就停。
pub struct Held {
    pub local: u16,
    _stream: ForwardStream,
}

/// 把主机 `host` 的端口 `port` 转到本机，给看着的网页用。
pub fn hold(
    app: &Entity<AppState>,
    host: &str,
    port: u16,
    cx: &mut App,
) -> impl Future<Output = Result<Held, String>> + 'static + use<> {
    hold_as(app, plain(host, port), cx)
}

/// 同 [`hold`]，怎么转自己定。
pub fn hold_as(
    app: &Entity<AppState>,
    forward: HostForward,
    cx: &mut App,
) -> impl Future<Output = Result<Held, String>> + 'static + use<> {
    let asked = ask(app, forward, cx);
    async move {
        let (local, stream) = asked?.await?;
        Ok(Held {
            local,
            _stream: stream,
        })
    }
}

fn plain(host: &str, port: u16) -> HostForward {
    HostForward {
        host: host.to_string(),
        port,
        ..HostForward::default()
    }
}

/// 请本机的 kuaid 起转发：回本机端口和守着它的流。
#[allow(clippy::type_complexity)]
fn ask(
    app: &Entity<AppState>,
    ask: HostForward,
    cx: &mut App,
) -> Result<impl Future<Output = Result<(u16, ForwardStream), String>> + 'static + use<>, String> {
    let Some((name, jumps)) = app.read(cx).forward_names(&ask.host) else {
        return Err(tr("未找到主机设置").to_string());
    };
    if app.read(cx).server_disabled(&ask.host) {
        return Err(tr("主机已停用").to_string());
    }
    // 它照自己那份名单连：这边刚改的先等交到它那里
    let (local, synced) = app.update(cx, |app, cx| (app.connect_local(cx), app.local_synced()));
    Ok(async move {
        let local = local.await.map_err(|err| err.to_string())?;
        synced.await;
        let mut stream = local.host_forward(&ask, Some(&name), &jumps);
        match stream.next().await {
            Some(Ok(local)) => Ok((local, stream)),
            Some(Err(err)) => Err(format!("{err:#}")),
            None => Err(tr("主机连接已断开").to_string()),
        }
    })
}

/// 请本机的 kuaid 起转发，开起来了打开浏览器。
fn start(
    app: Entity<AppState>,
    host: String,
    port: u16,
    tail: String,
    window: &mut Window,
    cx: &mut App,
) {
    let Ok(asked) = ask(&app, plain(&host, port), cx) else {
        return;
    };
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        let opened = asked.await;
        handle
            .update(cx, |_, window, cx| match opened {
                Ok((local, stream)) => {
                    keep((host, port), local, stream, handle, cx);
                    // 转发上了不另提示（浏览器打开了就是）；停止在主机页的 ⋯ 里
                    open_local(local, &tail, window, cx);
                }
                Err(err) => {
                    let text = tf!("端口转发失败：{err}", err);
                    window.push_notification(crate::failure::from_text(&text), cx);
                }
            })
            .ok();
    })
    .detach();
}

/// 记下开起来的一条，守着它：自己断了就从表里拿掉、在发起的窗口 `window` 里说一声（停止的是先从表里
/// 拿掉，不提示），下次点重新转。
fn keep(
    key: (String, u16),
    local: u16,
    mut stream: ForwardStream,
    window: AnyWindowHandle,
    cx: &mut App,
) {
    let forwards = cx.default_global::<Forwards>();
    forwards.serial += 1;
    let serial = forwards.serial;
    let at = key.clone();
    let keep = cx.spawn(async move |cx| {
        let ended = loop {
            match stream.next().await {
                Some(Ok(_)) => continue,
                Some(Err(err)) => break Some(format!("{err:#}")),
                None => break None,
            }
        };
        cx.update(|cx| {
            let forwards = cx.default_global::<Forwards>();
            if !(forwards.open.get(&at)).is_some_and(|forward| forward.serial == serial) {
                return;
            }
            forwards.open.remove(&at);
            // 列着转发的地方跟着重画
            cx.refresh_windows();
            let text = match ended {
                Some(err) => tf!("端口转发已断开：{err}", err),
                None => tr("端口转发已断开").to_string(),
            };
            let shown = window.update(cx, |_, window, cx| {
                window.push_notification(Notification::warning(text), cx)
            });
            drop(shown);
        });
    });
    let forward = Forward {
        local,
        serial,
        _keep: keep,
    };
    cx.default_global::<Forwards>().open.insert(key, forward);
}

/// 在浏览器里打开转过来的地址。写 localhost：开发服务器常常只认 localhost 这个名字。
fn open_local(local: u16, tail: &str, window: &mut Window, cx: &mut App) {
    let url = format!("http://localhost:{local}{tail}");
    crate::shell::report(crate::shell::open_link(&url), window, cx);
}

/// 这台主机上正在转发的端口：（主机上的端口，本机端口），按主机上的端口排。
pub fn active(host: &str, cx: &App) -> Vec<(u16, u16)> {
    let Some(forwards) = cx.try_global::<Forwards>() else {
        return Vec::new();
    };
    let mut list: Vec<(u16, u16)> = (forwards.open.iter())
        .filter(|((at, _), _)| at == host)
        .map(|((_, port), forward)| (*port, forward.local))
        .collect();
    list.sort_unstable();
    list
}

/// 停掉一个转发。
pub fn stop(host: &str, port: u16, cx: &mut App) {
    if cx.has_global::<Forwards>() {
        let forwards = cx.global_mut::<Forwards>();
        forwards.open.remove(&(host.to_string(), port));
    }
}

/// 退出 Kuai 时结束所有转发。
pub fn stop_all(cx: &mut App) {
    if cx.has_global::<Forwards>() {
        cx.global_mut::<Forwards>().open.clear();
    }
}
