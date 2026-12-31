//! 这台自己的远程桌面（`desktop.info`）：开没开、在哪个端口、证书是哪张。客户端照它连，直接连时拿证书核对
//! （见 [`fr_core::rdp`]）。
//!
//! 不看「允许远程桌面」那个设置，连自己的端口试一下：设置开着、服务没起来的也连不上。只有 Windows 有。

use fr_core::rdp::DesktopInfo;

use crate::facts::Facts;

#[cfg(windows)]
pub fn info(facts: &Facts) -> DesktopInfo {
    use fr_core::rdp;
    use std::net::{Ipv4Addr, SocketAddr};
    use std::time::Duration;

    let port = crate::system::desktop_port().unwrap_or(rdp::PORT);
    let at = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let seen = rdp::certificate(&at, Duration::from_secs(3));
    if let Err(err) = &seen {
        crate::daemon::log(&format!(
            "Remote desktop on port {port} did not answer: {err:#}"
        ));
    }
    // 端口开着、读不出证书的（只用老式加密、关了 TLS 1.2）照样能连，只是认不了证书
    let on = seen.is_ok() || fr_core::pair::reachable(&at.to_string());
    DesktopInfo {
        on,
        port,
        user: facts.user.clone(),
        cert: seen.map(|cert| rdp::fingerprint(&cert)).unwrap_or_default(),
        addrs: facts.addrs.clone(),
    }
}

#[cfg(not(windows))]
pub fn info(_: &Facts) -> DesktopInfo {
    DesktopInfo::default()
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// 跑测试的电脑开没开远程桌面都行，几样对得上。
    #[test]
    fn 这台的远程桌面_读得到证书的一定开着() {
        let facts = Facts {
            user: "dev".into(),
            addrs: vec!["10.0.0.8".into()],
            ..Facts::default()
        };
        let info = info(&facts);
        assert_ne!(info.port, 0);
        assert!([0, 64].contains(&info.cert.len()), "{}", info.cert);
        assert!(info.on || info.cert.is_empty());
        assert_eq!((info.user, info.addrs), (facts.user, facts.addrs));
    }
}
