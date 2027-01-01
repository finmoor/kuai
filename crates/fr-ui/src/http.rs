//! 桌面端自己发的请求（检查更新、下载更新、Markdown 里网址上的图片）都用这里的客户端：经本机设的代理
//! （[`fr_core::proxy`]），没设的照环境变量。

use fr_core::proxy::Proxy;
use ureq::config::ConfigBuilder;
use ureq::typestate::AgentScope;

type Config = ConfigBuilder<AgentScope>;

/// `with` 加上自己的设置（等多久）。代理是现在的，改了以后要另起一个。
pub fn agent(with: impl FnOnce(Config) -> Config) -> ureq::Agent {
    let proxy = match fr_core::proxy::followed() {
        Some(proxy) => through(&proxy, &direct()),
        None => ureq::Proxy::try_from_env(),
    };
    let config = ureq::Agent::config_builder()
        .proxy(proxy)
        .user_agent(concat!("Kuai/", env!("CARGO_PKG_VERSION")));
    with(config).build().into()
}

/// 不经代理的地址，逗号隔开。
fn direct() -> String {
    (fr_core::proxy::overlay(Vec::new()).into_iter())
        .find(|(name, _)| name == "NO_PROXY")
        .map_or(String::new(), |(_, hosts)| hosts)
}

fn through(proxy: &Proxy, direct: &str) -> Option<ureq::Proxy> {
    let read = ureq::Proxy::new(&proxy.url).ok()?;
    let mut made = ureq::Proxy::builder(read.protocol())
        .host(read.host())
        .port(read.port());
    if let Some(user) = read.username() {
        made = made.username(user);
    }
    if let Some(password) = read.password() {
        made = made.password(password);
    }
    let made = (direct.split(',').map(str::trim)).fold(made, |made, host| made.no_proxy(host));
    made.build().ok()
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader};
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Duration;

    use super::*;

    /// 收下请求的头就断开，说头是什么。
    fn listen() -> (String, Receiver<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = listener.local_addr().unwrap().to_string();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let lines = BufReader::new(&stream).lines().map_while(Result::ok);
                let head: Vec<String> = lines.take_while(|line| !line.is_empty()).collect();
                let _ = tx.send(head.join("\n"));
            }
        });
        (at, rx)
    }

    #[test]
    fn 经设的代理_本机地址不经过() {
        let (at, proxied) = listen();
        let (here, straight) = listen();
        let proxy = Proxy::parse(&format!("http://me:p%40ss@{at}")).unwrap();
        let ask = |url: &str| {
            let config = ureq::Agent::config_builder()
                .proxy(through(&proxy, "localhost,127.0.0.1"))
                .timeout_global(Some(Duration::from_secs(10)));
            let agent: ureq::Agent = config.build().into();
            assert!(agent.get(url).call().is_err());
        };
        let heard = |from: &Receiver<String>| from.recv_timeout(Duration::from_secs(10)).unwrap();
        ask("https://kuai.invalid/x");
        let head = heard(&proxied);
        assert!(head.starts_with("CONNECT kuai.invalid:443 "), "{head}");
        // me:p@ss
        let login = "proxy-authorization: basic bwu6cebzcw==";
        assert!(head.to_lowercase().contains(login), "{head}");
        ask(&format!("http://{here}/x"));
        assert!(heard(&straight).starts_with("GET /x "));
        assert!(proxied.try_recv().is_err());
    }
}
