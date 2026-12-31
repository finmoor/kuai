//! 到一台主机的远程桌面走哪条路。桌面由这台电脑发起，和窗口看着哪台主机无关：
//!
//! 1. 经连着的 kuaid 问它：开没开、在哪个端口、证书是哪张；
//! 2. 它的地址里有这台电脑直接够得着、证书也对得上的，直接连（能用 UDP，画面最好）；
//! 3. 没有就经它的 SSH 转发到本机的一个端口，两台之间只要 SSH 通就行。
//!
//! 「远程」页的 SSH 主机没有 kuaid 可问：照默认的端口，由连它的那台电脑转发过来（那台不是这台电脑时再转一段）。

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use fr_core::i18n::tr;
use fr_core::protocol::{CAP_DESKTOP, ForwardNow, HostForward};
use fr_core::rdp::{self, DesktopInfo};
use fr_ui::app_state::AppState;
use fr_ui::machines::LOCAL;
use fr_ui::port_forward::{self, Held};
use futures::StreamExt as _;
use gpui_kit::*;

use super::LinkTo;

/// 直接连等这么久：同一个网里的几十毫秒就通，够不着的别耽误转发。
const DIRECT_WAIT: Duration = Duration::from_millis(1200);

pub(super) struct Road {
    pub(super) server: String,
    pub(super) port: u16,
    /// 直接连，不是转发
    pub(super) direct: bool,
    /// 主机上 kuaid 用的账户，登录多半也用它
    pub(super) user: String,
    /// 丢掉就停止转发：到这台电脑的、到 SSH 主机的
    _held: Option<Held>,
    _far: Option<fr_channel::Samples<ForwardNow>>,
}

/// 连不了。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Stop {
    /// 主机没开远程桌面
    Off,
    Failed(SharedString),
}

pub(super) async fn find(
    app: Entity<AppState>,
    to: LinkTo,
    cx: &mut AsyncWindowContext,
) -> Result<Road, Stop> {
    match to {
        LinkTo::Machine(host) => to_machine(app, host, cx).await,
        LinkTo::Ssh { home, id } => to_ssh(app, home, id, cx).await,
    }
}

async fn to_ssh(
    app: Entity<AppState>,
    home: String,
    id: String,
    cx: &mut AsyncWindowContext,
) -> Result<Road, Stop> {
    let gone = || Stop::Failed(tr("主机未连接").into());
    let failed = |text: String| Stop::Failed(text.into());
    let connecting = cx
        .update(|_, cx| app.update(cx, |app, cx| app.ssh_connect(&home, cx)))
        .map_err(|_| gone())?;
    let conn = connecting.await.map_err(Stop::Failed)?;
    if !conn.can(CAP_DESKTOP) {
        return Err(Stop::Failed(tr("此主机的常驻进程版本过旧，请更新").into()));
    }
    let mut far = conn.ssh_forward_to(&id, rdp::PORT);
    let port = match far.next().await {
        Some(Ok(ForwardNow::Port(port))) => port,
        Some(Ok(ForwardNow::Lost(why))) => return Err(failed(why)),
        Some(Err(err)) => return Err(failed(format!("{err:#}"))),
        None => return Err(gone()),
    };
    let held = match home == LOCAL {
        true => None,
        // 那一段只听 127.0.0.1
        false => {
            let near = HostForward {
                host: home.clone(),
                port,
                ipv4: true,
                ..HostForward::default()
            };
            let holding = cx
                .update(|_, cx| port_forward::hold_as(&app, near, cx))
                .map_err(|_| gone())?;
            Some(holding.await.map_err(failed)?)
        }
    };
    let user = cx.update(|_, cx| super::address(app.read(cx), &LinkTo::Ssh { home, id }).user);
    log::info!("Remote desktop: connecting through an SSH host");
    Ok(Road {
        server: "127.0.0.1".to_string(),
        port: held.as_ref().map_or(port, |held| held.local),
        direct: false,
        user: user.unwrap_or_default(),
        _held: held,
        _far: Some(far),
    })
}

async fn to_machine(
    app: Entity<AppState>,
    host: String,
    cx: &mut AsyncWindowContext,
) -> Result<Road, Stop> {
    let gone = |_| Stop::Failed(tr("主机未连接").into());
    let failed = |text: String| Stop::Failed(text.into());
    let connecting = cx
        .update(|_, cx| app.update(cx, |app, cx| app.connect(&host, cx)))
        .map_err(gone)?;
    let conn = connecting.await.map_err(Stop::Failed)?;
    let info = match conn.can(CAP_DESKTOP) {
        true => (conn.desktop_info().await).map_err(|err| failed(format!("{err:#}")))?,
        // 旧版的 kuaid 答不了：照默认的端口转发过去试
        false => DesktopInfo {
            on: true,
            port: rdp::PORT,
            ..DesktopInfo::default()
        },
    };
    if !info.on {
        return Err(Stop::Off);
    }
    let (port, user) = (info.port, info.user.clone());
    let near = cx.background_spawn(async move { near(&info) }).await;
    if let Some(at) = near {
        log::info!("Remote desktop: connecting directly");
        return Ok(Road {
            server: at.ip().to_string(),
            port,
            direct: true,
            user,
            _held: None,
            _far: None,
        });
    }
    // 这边随便挑一个空的，不用和它一样的 3389：控件把 127.0.0.1:3389 当成连自己，不肯连
    let forward = HostForward {
        host: host.clone(),
        port,
        listen: Some(0),
        ..HostForward::default()
    };
    let holding = cx
        .update(|_, cx| port_forward::hold_as(&app, forward, cx))
        .map_err(gone)?;
    let held = holding.await.map_err(failed)?;
    log::info!("Remote desktop: connecting through SSH");
    Ok(Road {
        server: "127.0.0.1".to_string(),
        port: held.local,
        direct: false,
        user,
        _held: Some(held),
        _far: None,
    })
}

/// 直接够得着、又认得出就是它的地址。几个一起试，取先认出来的。
///
/// 证书要和它经 SSH 报来的那张一样：同一个地址在这台电脑的网里可能是别的主机（各家的内网都是那几段）。
fn near(info: &DesktopInfo) -> Option<SocketAddr> {
    if info.cert.is_empty() {
        return None;
    }
    let (found, first) = std::sync::mpsc::channel();
    let addrs = info.addrs.iter();
    for ip in addrs.filter_map(|addr| addr.parse::<IpAddr>().ok()) {
        let (found, cert) = (found.clone(), info.cert.clone());
        let at = SocketAddr::new(ip, info.port);
        std::thread::spawn(move || {
            let seen = rdp::certificate(&at, DIRECT_WAIT);
            if seen.is_ok_and(|seen| rdp::fingerprint(&seen) == cert) {
                let _ = found.send(at);
            }
        });
    }
    drop(found);
    first.recv().ok()
}

#[cfg(test)]
mod tests {
    // 不用 `*`：`gpui_kit::test` 会盖住 `#[test]`
    use super::{DesktopInfo, near};

    #[test]
    fn 认不出证书的不直接连() {
        let info = DesktopInfo {
            on: true,
            port: 9,
            addrs: vec!["127.0.0.1".into(), "不是地址".into()],
            ..DesktopInfo::default()
        };
        assert_eq!(near(&info), None);
        let info = DesktopInfo {
            cert: "00".into(),
            ..info
        };
        assert_eq!(near(&info), None);
    }
}
