//! 终端里打印的主机上的本地网址（`http://localhost:3000`）：在本机浏览器里直接打开连的是本机，
//! 不是主机。按住 Ctrl 单击（或右键「在浏览器中打开」）这样的网址时，先问一句，确认后经 SSH 把主机
//! 上的这个端口转到本机（另起一个 `ssh -N -L`，见 [`fr_channel::forward`]），再在浏览器里打开转过来
//! 的地址。
//!
//! - 本机端口尽量和主机上的一样（3000 转到本机 3000），被占了就随便挑一个空的。
//! - 同一台主机的同一个端口只转一次，之后再点直接打开；ssh 退出了（断线、主机重启）下次点重新转。
//! - 转发一直开着，退出 Kuai 时结束（[`stop_all`]）；转好的那条提示里、主机页右上角的 ⋯ 里可以
//!   停掉一个（[`stop`]、[`active`]）。原来建好以后看不到有哪些、也停不掉，只能退出 Kuai。
//! - 经由别的主机连接的主机（它的 kuaid 替这边连）没有这边的 ssh 可用，不转发，说一声、复制地址。

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use fr_channel::Forwarder;
use fr_core::i18n::tr;
use fr_core::tf;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

use crate::app_state::{AppState, connect_options, jump_options};

/// 转发开好以后等本机端口接得通，最多等这么久（要密码时用户还要输入）
const READY_WAIT: Duration = Duration::from_secs(60);

/// 一个开着的转发：本机端口和那个 ssh。
type Forward = (u16, Arc<Mutex<Forwarder>>);

/// 开着的转发：（主机 id、主机上的端口）→ 转发。
#[derive(Default)]
struct Forwards(HashMap<(String, u16), Forward>);

impl Global for Forwards {}

/// SSH 页开着的转发里这台电脑的那一段（见 `ssh::forwards`）：经哪台主机、那个 ssh。页面自己管开关，
/// 这里只为主机停用、改地址、移除和退出 Kuai 时一起结束。
#[derive(Default)]
struct Held(Vec<(String, Weak<Mutex<Option<Forwarder>>>)>);

impl Global for Held {}

/// 记下 SSH 页开的一条（经主机 `host`）。
pub fn hold(host: &str, process: &Arc<Mutex<Option<Forwarder>>>, cx: &mut App) {
    let held = cx.default_global::<Held>();
    held.0.retain(|(_, process)| process.strong_count() > 0);
    held.0.push((host.to_string(), Arc::downgrade(process)));
}

/// 结束 [`hold`] 记下的：`hosts` 是哪几台的，None 是全部。
fn drop_held(hosts: Option<&[String]>, cx: &mut App) {
    if !cx.has_global::<Held>() {
        return;
    }
    for (host, process) in &cx.global::<Held>().0 {
        if hosts.is_none_or(|hosts| hosts.contains(host))
            && let Some(process) = process.upgrade()
        {
            // 丢掉就结束了（见 `Forwarder` 的 Drop）
            process.lock().unwrap().take();
        }
    }
}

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
    // 已经转发着、ssh 还在：直接打开
    let existing = cx.try_global::<Forwards>().and_then(|forwards| {
        let (local, process) = forwards.0.get(&(host.clone(), port))?;
        let alive = process.lock().ok()?.exited().is_none();
        alive.then_some(*local)
    });
    if let Some(local) = existing {
        return open_local(local, &tail, window, cx);
    }
    let Some(server) = app.read(cx).server(&host).cloned() else {
        // 经由别的主机连接的：这边没有能用的 ssh
        cx.write_to_clipboard(ClipboardItem::new_string(url));
        let text = tr("经跳板机连接时暂不支持端口转发，已复制地址。");
        window.push_notification(Notification::warning(text), cx);
        return;
    };
    let name = server.name.clone();
    let description = tf!(
        "将通过 SSH 把 {name} 的端口 {port} 转发到本机，再在浏览器中打开地址。退出 Kuai 时停止转发。",
        name = &name,
        port
    );
    crate::manager::confirm_in(
        tf!("转发主机端口 {port}？", port),
        description,
        tr("转发并打开"),
        false,
        window,
        cx,
        move |window, cx| start(app.clone(), host.clone(), port, tail.clone(), window, cx),
    );
}

/// 起转发、等本机端口接得通、打开浏览器。
fn start(
    app: Entity<AppState>,
    host: String,
    port: u16,
    tail: String,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(server) = app.read(cx).server(&host).cloned() else {
        return;
    };
    if app.read(cx).server_disabled(&host) {
        return;
    }
    let route: Vec<crate::settings::Server> = app
        .read(cx)
        .settings
        .route(&host)
        .into_iter()
        .cloned()
        .collect();
    let mut options = connect_options(&server);
    options.jumps = route.iter().map(jump_options).collect();
    let local = free_port(port);
    let destination = server.destination.clone();
    let started_for = destination.clone();

    let task = cx.background_executor().spawn(async move {
        let mut process = fr_channel::forward(&destination, &options, local, port)
            .map_err(|err| format!("{err:#}"))?;
        // 等本机这一头接得通：ssh 登录上、转发开好以后才接得通；ssh 先退出了就是没成
        let started = Instant::now();
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, local));
        loop {
            if let Some(why) = process.exited() {
                return Err(why);
            }
            if TcpStream::connect_timeout(&address, Duration::from_millis(300)).is_ok() {
                return Ok(process);
            }
            if started.elapsed() > READY_WAIT {
                return Err(tr("等待转发超时").to_string());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    });
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        let result = task.await;
        handle
            .update(cx, |_, window, cx| match result {
                // 等的时候主机停用、改了地址或移除了：这条转发通向旧目标，丢掉（ssh 随之结束）
                Ok(_)
                    if app.read(cx).server_disabled(&host)
                        || app
                            .read(cx)
                            .server(&host)
                            .is_none_or(|now| now.destination != started_for) => {}
                Ok(process) => {
                    let forwards = cx.default_global::<Forwards>();
                    forwards
                        .0
                        .insert((host.clone(), port), (local, Arc::new(Mutex::new(process))));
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

/// 在浏览器里打开转过来的地址。写 localhost：开发服务器常常只认 localhost 这个名字。
fn open_local(local: u16, tail: &str, window: &mut Window, cx: &mut App) {
    let url = format!("http://localhost:{local}{tail}");
    crate::shell::report(crate::shell::open_link(&url), window, cx);
}

/// 本机用哪个端口：和主机上的一样空着就用它，不然让系统挑一个空的。
fn free_port(wanted: u16) -> u16 {
    let bind = |port: u16| TcpListener::bind((Ipv4Addr::LOCALHOST, port)).ok();
    if wanted >= 1024
        && let Some(listener) = bind(wanted)
    {
        drop(listener);
        return wanted;
    }
    bind(0)
        .and_then(|listener| listener.local_addr().ok())
        .map_or(wanted, |address| address.port())
}

/// 这台主机上正在转发的端口：（主机上的端口，本机端口），按主机上的端口排。ssh 已经退出了的不算。
pub fn active(host: &str, cx: &App) -> Vec<(u16, u16)> {
    let Some(forwards) = cx.try_global::<Forwards>() else {
        return Vec::new();
    };
    let mut list: Vec<(u16, u16)> = (forwards.0.iter())
        .filter(|((at, _), (_, process))| {
            at == host
                && process
                    .lock()
                    .is_ok_and(|mut process| process.exited().is_none())
        })
        .map(|((_, port), (local, _))| (*port, *local))
        .collect();
    list.sort_unstable();
    list
}

/// 停掉一个转发（丢掉那个 ssh 就结束了，见 `Forwarder` 的 Drop）。
pub fn stop(host: &str, port: u16, cx: &mut App) {
    if cx.has_global::<Forwards>() {
        cx.global_mut::<Forwards>()
            .0
            .remove(&(host.to_string(), port));
    }
}

/// 停掉这几台主机上的所有转发（停用、改地址、移除时）。
pub fn stop_hosts(hosts: &[String], cx: &mut App) {
    drop_held(Some(hosts), cx);
    if cx.has_global::<Forwards>() {
        cx.global_mut::<Forwards>()
            .0
            .retain(|(at, _), _| !hosts.contains(at));
    }
}

/// 退出 Kuai 时结束所有转发。
pub fn stop_all(cx: &mut App) {
    drop_held(None, cx);
    // 丢掉就结束了（见 `Forwarder` 的 Drop）
    if cx.has_global::<Forwards>() {
        cx.set_global(Forwards::default());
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
