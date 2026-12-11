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

/// 网址是不是主机自己的本地地址（localhost、127.0.0.1、0.0.0.0、[::1]）：是的话返回端口和端口后面
/// 那一截（路径、查询、锚点）。没写端口的按 http 80、https 443。
pub fn loopback(url: &str) -> Option<(u16, String)> {
    let (scheme, rest) = url.split_once("://")?;
    let default_port = match scheme.to_ascii_lowercase().as_str() {
        "http" => 80,
        "https" => 443,
        _ => return None,
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    // 带用户名的（user@host）不认
    if authority.contains('@') {
        return None;
    }
    let (host, port) = match authority.strip_prefix('[') {
        Some(v6) => {
            let (host, after) = v6.split_once(']')?;
            (host, after.strip_prefix(':'))
        }
        None => match authority.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        },
    };
    let local = matches!(
        host.to_ascii_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "0.0.0.0" | "::1"
    );
    if !local {
        return None;
    }
    let port = match port {
        Some(port) => port.parse().ok()?,
        None => default_port,
    };
    Some((port, tail.to_string()))
}

/// 主机 `host` 上的终端里点了 `url`（[`loopback`] 认出来的本地地址）：转发好了直接打开，没转发先问。
pub fn open(app: Entity<AppState>, host: String, url: String, window: &mut Window, cx: &mut App) {
    let Some((port, tail)) = loopback(&url) else {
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
        "将通过 SSH 把 {name} 的端口 {port} 转发到本机，再在浏览器中打开地址。退出 Kuai 时停止转发。",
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

/// 请本机的 kuaid 起转发，开起来了打开浏览器。
fn start(
    app: Entity<AppState>,
    host: String,
    port: u16,
    tail: String,
    window: &mut Window,
    cx: &mut App,
) {
    let Some((name, jumps)) = app.read(cx).forward_names(&host) else {
        return;
    };
    if app.read(cx).server_disabled(&host) {
        return;
    }
    // 它照自己那份名单连：这边刚改的先等交到它那里
    let (local, synced) = app.update(cx, |app, cx| (app.connect_local(cx), app.local_synced()));
    let ask = HostForward {
        host: host.clone(),
        port,
        ..HostForward::default()
    };
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        let opened = async {
            let local = local.await.map_err(|err| err.to_string())?;
            synced.await;
            let mut stream = local.host_forward(&ask, Some(&name), &jumps);
            match stream.next().await {
                Some(Ok(local)) => Ok((local, stream)),
                Some(Err(err)) => Err(format!("{err:#}")),
                None => Err(tr("主机连接已断开").to_string()),
            }
        }
        .await;
        handle
            .update(cx, |_, window, cx| match opened {
                Ok((local, stream)) => {
                    keep((host, port), local, stream, handle, cx);
                    // 转发上了不另提示（浏览器打开了就是）；停止在主机页的 ⋯ 里
                    open_local(local, &tail, window, cx);
                }
                Err(err) => {
                    let text = tf!("端口转发失败：{err}", err);
                    window.push_notification(Notification::error(text).autohide(false), cx);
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

#[cfg(test)]
mod tests {
    use super::loopback;

    #[test]
    fn 认出主机自己的本地地址() {
        assert_eq!(
            loopback("http://localhost:3000/app?x=1"),
            Some((3000, "/app?x=1".into()))
        );
        assert_eq!(
            loopback("http://127.0.0.1:5173"),
            Some((5173, String::new()))
        );
        assert_eq!(loopback("http://0.0.0.0:8000/"), Some((8000, "/".into())));
        assert_eq!(
            loopback("http://[::1]:4000/#top"),
            Some((4000, "/#top".into()))
        );
        assert_eq!(loopback("https://localhost/"), Some((443, "/".into())));
        assert_eq!(loopback("http://LOCALHOST:80"), Some((80, String::new())));
        assert_eq!(loopback("https://example.com:3000/"), None);
        assert_eq!(loopback("http://192.168.1.5:3000/"), None);
        assert_eq!(loopback("http://user@localhost:3000/"), None);
        assert_eq!(loopback("ftp://localhost:21/"), None);
    }
}
