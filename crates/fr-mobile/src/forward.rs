//! 主机上的本机网址（`http://localhost:5173` 这类开发服务器）在手机上打开：手机上监听 127.0.0.1 的一个
//! 端口，每来一个连接就在电脑的 SSH 会话上开一条 direct-tcpip 通道转过去。
//!
//! - 会话在电脑上：通道直接到电脑的本机地址（`localhost` 先试 127.0.0.1，不通再试 ::1：Windows 上的
//!   Node 常只听 ::1）。
//! - 经电脑连接的主机：先请电脑的 kuaid 把那台的端口转到电脑上（`host.forward`，同电脑版终端里点本机
//!   网址），再从电脑的 127.0.0.1 转过来。
//! - 手机上尽量用同一个端口号（页面里写死的地址照常可用），被占了换一个。
//! - 只在 Kuai 里打开（App 到后台连接会断）；界面放下 [`WebForward`] 就停。

use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fr_core::i18n::tr;
use fr_core::protocol::HostForward;
use fr_core::tf;
use futures::StreamExt as _;
use tokio::net::{TcpListener, TcpStream};

use crate::app::{Core, CoreError, HUB, Inner};
use crate::ssh::runtime;

/// 等电脑把别的主机的端口转过来最多这么久
const FORWARD_WAIT: Duration = Duration::from_secs(30);

fn failed(reason: impl Into<String>) -> CoreError {
    CoreError::Failed {
        reason: reason.into(),
    }
}

/// 一个转发开着的任务，放下就停：开到一半没成的，已经开了的那段也停。
#[derive(Default)]
struct Running(Mutex<Vec<tokio::task::JoinHandle<()>>>);

impl Running {
    fn add(&self, task: tokio::task::JoinHandle<()>) {
        self.0.lock().unwrap().push(task);
    }

    fn stop(&self) {
        for task in self.0.lock().unwrap().drain(..) {
            task.abort();
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 开着的一个转发：界面显示网页时拿着，离开时 `stop()`（或放下）。
#[derive(uniffi::Object)]
pub struct WebForward {
    url: String,
    port: u16,
    running: Running,
    /// 到电脑的那段断了（电脑的 kuaid 停了转发）
    broken: Arc<AtomicBool>,
}

#[uniffi::export]
impl WebForward {
    /// 手机上打开的地址。
    pub fn url(&self) -> String {
        self.url.clone()
    }

    /// 手机上监听的端口。
    pub fn port(&self) -> u16 {
        self.port
    }

    /// 转发断了（主机上的转发停了）：要重新打开。
    pub fn broken(&self) -> bool {
        self.broken.load(Ordering::Relaxed)
    }

    /// 停止转发（Kotlin 的 `close()` 是放下对象，名字让给它）。
    pub fn stop(&self) {
        self.running.stop();
    }
}

/// 电脑那边连哪：（地址的几种写法，依次试；端口）。
struct Target {
    hosts: Vec<&'static str>,
    port: u16,
    /// 是插件的网页：它在主机上的端口，头照 [`crate::webpage`] 改
    page: Option<u16>,
}

#[uniffi::export]
impl Core {
    /// 在手机上打开主机 `host` 上的本机网址 `url`（[`fr_core::term_link::loopback`] 认得出的）。要等
    /// 一会儿（别的主机要先转到电脑上）：在后台线程上调。
    pub fn forward_url(&self, host: String, url: String) -> Result<Arc<WebForward>, CoreError> {
        self.forward(&host, &url, false)
    }

    /// 在手机上打开主机 `host` 上插件的网页（端口、路径照 [`fr_front::view::ViewWeb`]），放在沙盒的框里。要等
    /// 一会儿：在后台线程上调。
    pub fn forward_page(
        &self,
        host: String,
        port: u16,
        path: String,
    ) -> Result<Arc<WebForward>, CoreError> {
        self.forward(&host, &format!("http://127.0.0.1:{port}{path}"), true)
    }
}

impl Core {
    fn forward(&self, host: &str, url: &str, page: bool) -> Result<Arc<WebForward>, CoreError> {
        let (port, tail) =
            fr_core::term_link::loopback(url).ok_or_else(|| failed(tr("不是主机上的本机地址")))?;
        let scheme = url
            .split("://")
            .next()
            .unwrap_or("http")
            .to_ascii_lowercase();
        let inner = self.inner.clone();
        if inner.hub_session().is_none() {
            return Err(failed(tr("主机未连接")));
        }
        let broken = Arc::new(AtomicBool::new(false));
        let running = Running::default();
        let target = match host == HUB {
            true => Target {
                hosts: match url_host(url).as_str() {
                    "[::1]" | "::1" => vec!["::1", "127.0.0.1"],
                    _ => vec!["127.0.0.1", "::1"],
                },
                port,
                page: page.then_some(port),
            },
            false => {
                let (forwarded, keep) = forward_on_hub(self, host, port, broken.clone())?;
                running.add(keep);
                Target {
                    hosts: vec!["127.0.0.1"],
                    port: forwarded,
                    page: page.then_some(port),
                }
            }
        };
        let listener = runtime()
            .block_on(bind(port))
            .map_err(|err| failed(tf!("无法监听手机上的端口：{err}", err = err.to_string())))?;
        let local = listener
            .local_addr()
            .map_err(|err| failed(err.to_string()))?
            .port();
        running.add(runtime().spawn(serve(inner, listener, target)));
        // 原地址写的是 localhost 的照旧（页面里的地址对得上），别的写法换成 127.0.0.1
        let shown_host = match url_host(url).to_ascii_lowercase().as_str() {
            "localhost" => "localhost",
            _ => "127.0.0.1",
        };
        Ok(Arc::new(WebForward {
            url: format!("{scheme}://{shown_host}:{local}{tail}"),
            port: local,
            running,
            broken,
        }))
    }
}

/// 网址里的主机那一段（`localhost`、`127.0.0.1`、`[::1]`）。
fn url_host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    match authority.strip_prefix('[') {
        Some(v6) => format!("[{}]", v6.split(']').next().unwrap_or_default()),
        None => authority
            .rsplit_once(':')
            .map_or(authority, |(host, _)| host)
            .to_string(),
    }
}

/// 请电脑的 kuaid 把主机 `host` 上的端口 `port` 转到电脑上：返回电脑上的端口和守着转发的任务（放下
/// 就停）。
fn forward_on_hub(
    core: &Core,
    host: &str,
    port: u16,
    broken: Arc<AtomicBool>,
) -> Result<(u16, tokio::task::JoinHandle<()>), CoreError> {
    let hub = core.live(HUB)?;
    let name = core
        .inner
        .with_hosts(|_, servers| {
            servers
                .iter()
                .find(|server| server.id == host)
                .map(|server| server.name.clone())
        })
        .ok_or_else(|| failed(tr("未找到主机设置")))?;
    let ask = HostForward {
        host: host.to_string(),
        port,
        listen: None,
        strict: false,
        ipv4: false,
    };
    let mut stream = hub.host_forward(&ask, Some(&name), &[]);
    let first =
        runtime().block_on(async { tokio::time::timeout(FORWARD_WAIT, stream.next()).await });
    let forwarded = match first {
        Ok(Some(Ok(port))) => port,
        Ok(Some(Err(err))) => return Err(err.into()),
        Ok(None) => return Err(failed(tr("端口转发已断开"))),
        Err(_) => return Err(failed(tr("端口转发超时"))),
    };
    let keep = runtime().spawn(async move {
        while let Some(item) = stream.next().await {
            if let Err(err) = item {
                log::warn!("Local URL: port forwarding stopped on the computer: {err:#}");
                break;
            }
        }
        broken.store(true, Ordering::Relaxed);
    });
    Ok((forwarded, keep))
}

/// 手机上监听 127.0.0.1：尽量用 `port`（1024 以下的、浏览器不肯连的不用），被占了换一个。
async fn bind(port: u16) -> std::io::Result<TcpListener> {
    if port >= 1024
        && fr_core::web::browsable(port)
        && let Ok(listener) = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await
    {
        return Ok(listener);
    }
    let listener = fr_core::web::listen()?;
    listener.set_nonblocking(true)?;
    TcpListener::from_std(listener)
}

/// 收手机上来的连接，各开一条通道转到电脑那边。
async fn serve(inner: Arc<Inner>, listener: TcpListener, target: Target) {
    let target = Arc::new(target);
    // 上次通的那种写法先试
    let preferred = Arc::new(AtomicUsize::new(0));
    loop {
        let Ok((socket, _)) = listener.accept().await else {
            continue;
        };
        let (inner, target, preferred) = (inner.clone(), target.clone(), preferred.clone());
        tokio::spawn(async move {
            if let Err(err) = pipe(&inner, socket, &target, &preferred).await {
                log::warn!("Local URL: connection forwarding failed: {err:#}");
            }
        });
    }
}

async fn pipe(
    inner: &Inner,
    mut socket: TcpStream,
    target: &Target,
    preferred: &AtomicUsize,
) -> anyhow::Result<()> {
    if let Some(own) = target.page {
        return crate::webpage::relay(socket, own, open(inner, target, preferred)).await;
    }
    let mut stream = open(inner, target, preferred).await?;
    let _ = tokio::io::copy_bidirectional(&mut socket, &mut stream).await;
    Ok(())
}

/// 开一条到电脑那边的通道，地址的几种写法依次试。
async fn open(
    inner: &Inner,
    target: &Target,
    preferred: &AtomicUsize,
) -> anyhow::Result<russh::ChannelStream<russh::client::Msg>> {
    let session = inner
        .hub_session()
        .ok_or_else(|| anyhow::anyhow!(tr("主机未连接")))?;
    let first = preferred
        .load(Ordering::Relaxed)
        .min(target.hosts.len() - 1);
    let order = std::iter::once(first).chain((0..target.hosts.len()).filter(|&at| at != first));
    let mut last = None;
    for at in order {
        match session.direct(target.hosts[at], target.port).await {
            Ok(channel) => {
                preferred.store(at, Ordering::Relaxed);
                return Ok(channel.into_stream());
            }
            Err(err) => last = Some(err),
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("no target")))
}

#[cfg(test)]
mod tests {
    use super::{Running, bind, runtime, url_host};

    #[test]
    fn 手机上的端口_浏览器不肯连的换一个() {
        let got = |port| {
            runtime()
                .block_on(async { bind(port).await?.local_addr() })
                .unwrap()
                .port()
        };
        let free = fr_core::web::listen().unwrap().local_addr().unwrap().port();
        assert_eq!(got(free), free);
        assert!(got(6000) != 6000 && fr_core::web::browsable(got(6000)));
        assert!(got(80) >= 1024);
    }

    #[test]
    fn 开到一半没成的_开了的那段也停() {
        let (alive, gone) = tokio::sync::oneshot::channel::<()>();
        let open = || -> Result<Running, ()> {
            let running = Running::default();
            running.add(runtime().spawn(async move {
                let _alive = alive;
                std::future::pending::<()>().await
            }));
            Err(())
        };
        assert!(open().is_err());
        let wait = async { tokio::time::timeout(std::time::Duration::from_secs(5), gone).await };
        // 任务停了，它拿着的跟着放下
        assert!(runtime().block_on(wait).unwrap().is_err());
    }

    #[test]
    fn 网址里的主机() {
        assert_eq!(url_host("http://localhost:5173/a?b"), "localhost");
        assert_eq!(url_host("http://127.0.0.1:3000"), "127.0.0.1");
        assert_eq!(url_host("http://[::1]:4000/#x"), "[::1]");
        assert_eq!(url_host("https://localhost/"), "localhost");
    }
}
