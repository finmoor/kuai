//! 扫码添加电脑（电脑那边见 [`fr_core::pair`]）。手机只登录这一台电脑，别的主机经它连接（见
//! [`crate::app`]）。
//!
//! 1. 读二维码（[`Core::pair_read`]）：电脑、跳板机，和经电脑连接的主机的名字。
//! 2. 添加（[`Core::pair_run`]）：按二维码核对主机密钥后用临时密钥登录（有跳板机时先登录它，内网的电脑
//!    经它转发），把此手机的公钥交给 `kuai --pair`，显示确认码，等电脑上「允许」。跳板机是 SSH 主机
//!    （不装常驻进程）时只经它转发，手机的公钥由电脑写进去。
//! 3. 登记好以后用此手机的密钥试连电脑（内网的经跳板机：在家添加，出门也能用），读主机列表，存下电脑。
//!    试连没成可以重试（[`Core::pair_retry`]），不用重新扫码。
//!
//! 界面上点「取消」（[`PairListener::cancelled`]）：断开连接、不存下电脑。还没交给电脑上的 Kuai 就连不上
//! 跳板机、电脑的，同一个二维码可以再添加一次（[`PairResult::registered`]）。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use fr_core::i18n::tr;
use fr_core::pair::{ANSWER, Hello, Qr, QrHost, Reply};
use fr_core::tf;
use futures::StreamExt as _;
use russh::ChannelMsg;
use russh::client::Handle;

use crate::app::{Core, CoreError};
use crate::hosts::{Config, HopConfig, HubConfig};
use crate::keys::{Identity, Keys};
use crate::ssh::{self, Hop, Pinned, Route, Via, runtime};

/// 二维码里的一台主机（给界面看的）。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PairHost {
    pub name: String,
    /// `账户@地址`（端口不是 22 时带上）
    pub account: String,
}

/// 二维码读出来的。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PairPlan {
    /// 手机登录的电脑
    pub hub: PairHost,
    /// 跳板机；没设是 None
    pub jump: Option<PairHost>,
    /// 经电脑连接的主机（名字）
    pub hosts: Vec<String>,
}

/// 添加到哪一步了。
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum PairStep {
    /// 正在连接电脑（有跳板机时先连它）
    Connecting,
    /// 交了公钥（主机密钥和二维码一致），等电脑上允许
    Waiting,
    /// 电脑上允许了，正在用此手机的密钥试连电脑；`jump`：经跳板机
    Testing {
        jump: bool,
    },
    /// 试连上了，正在读主机列表
    Listing,
    Done,
    Failed {
        reason: String,
    },
}

/// 界面实现：在 Rust 的线程上调用。
#[uniffi::export(with_foreign)]
pub trait PairListener: Send + Sync {
    /// 确认码（两边显示同一个）
    fn code(&self, code: String);
    fn step(&self, step: PairStep);
    /// 界面上点了「取消」：停下，不存下电脑
    fn cancelled(&self) -> bool;
}

/// 添加的结果。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PairResult {
    /// 经电脑连接的主机：电脑上的名单，读不到用二维码里的
    pub hosts: Vec<String>,
    /// 没成的原因；成了是 None
    pub failed: Option<String>,
    /// 电脑上登记好了：没成的是试连，用 [`Core::pair_retry`] 再试。没登记的是连不上跳板机、电脑（二维码
    /// 还没用掉），用 [`Core::pair_run`] 再添加一次
    pub registered: bool,
}

fn account(host: &QrHost) -> String {
    match host.p {
        22 => format!("{}@{}", host.u, host.a),
        port => format!("{}@{}:{port}", host.u, host.a),
    }
}

fn view(host: &QrHost) -> PairHost {
    PairHost {
        name: host.n.clone(),
        account: account(host),
    }
}

/// 跳板机是 SSH 主机：不装常驻进程，没有登记单，只经它转发。
fn forward_only(qr: &Qr) -> bool {
    qr.j.as_ref().is_some_and(|jump| jump.t.is_empty())
}

fn read(text: &str) -> Result<(Qr, QrHost)> {
    if Qr::too_new(text) {
        bail!("{}", tr("请更新 Kuai 安卓版后再扫描"));
    }
    if Qr::too_old(text) {
        bail!("{}", tr("请更新电脑版 Kuai 后重新生成二维码"));
    }
    let qr = Qr::decode(text)
        .ok_or_else(|| anyhow!("{}", tr("不是 Kuai 的添加主机二维码，或版本不兼容")))?;
    let hub = (qr.h.first().cloned()).ok_or_else(|| anyhow!("{}", tr("二维码不含主机信息")))?;
    Ok((qr, hub))
}

fn hop(host: &QrHost) -> Result<Hop> {
    Ok(Hop {
        host: host.a.clone(),
        port: host.p,
        user: host.u.clone(),
        host_key: ssh::parse_public_key(&host.k)
            .with_context(|| tf!("{name} 的主机公钥", name = host.n))?,
    })
}

fn hop_config(host: &QrHost) -> HopConfig {
    HopConfig {
        address: host.a.clone(),
        port: host.p,
        user: host.u.clone(),
        host_key: host.k.clone(),
    }
}

#[uniffi::export]
impl Core {
    /// 读二维码的内容。不是添加主机的二维码时报错。
    pub fn pair_read(&self, text: String) -> Result<PairPlan, CoreError> {
        let (qr, hub) = read(&text)?;
        Ok(PairPlan {
            hub: view(&hub),
            jump: qr.j.as_ref().map(view),
            hosts: qr.s.clone(),
        })
    }

    /// 添加二维码里的电脑，此手机叫 `name`。会阻塞到做完（电脑上要点「允许」，最多等约 2 分钟）。
    /// 登记没成报错；登记好了、试连没成的见 [`PairResult::failed`]。
    pub fn pair_run(
        &self,
        text: String,
        name: String,
        listener: Arc<dyn PairListener>,
    ) -> Result<PairResult, CoreError> {
        let (qr, hub) = read(&text)?;
        let phone_key = crate::keys::openssh_line(&self.signer()?.1);
        let temp = ssh::decode_key(&qr.private_key())?;
        let temp = Keys::new(vec![Identity::File(temp)]);
        let name = fr_core::pair::clean_name(&name);
        crate::manage::save_name(&self.inner.dir, &name);
        let code = fr_core::pair::confirm_code(&qr.b, &phone_key);
        let hello = Hello {
            key: phone_key,
            name,
        };
        // 交给电脑上的 Kuai 以后二维码就用掉了，之前没成的（连不上）可以再试
        let reached = AtomicBool::new(false);
        let registered = runtime().block_on(async {
            tokio::select! {
                done = register(&qr, &hub, &temp, &hello, &code, &reached, listener.as_ref()) => done,
                _ = cancel_requested(listener.as_ref()) => Err(anyhow!("{}", tr("已取消"))),
            }
        });
        if let Err(err) = registered {
            let reason = format!("{err:#}");
            listener.step(PairStep::Failed {
                reason: reason.clone(),
            });
            if listener.cancelled() || !retryable(&err, &reached) {
                return Err(err.into());
            }
            return Ok(PairResult {
                hosts: Vec::new(),
                failed: Some(reason),
                registered: false,
            });
        }
        Ok(self.finish(&qr, &hub, listener.as_ref()))
    }

    /// 试连没成时再试（已经登记过了，不用重新扫码）。
    pub fn pair_retry(
        &self,
        text: String,
        listener: Arc<dyn PairListener>,
    ) -> Result<PairResult, CoreError> {
        let (qr, hub) = read(&text)?;
        Ok(self.finish(&qr, &hub, listener.as_ref()))
    }
}

impl Core {
    fn signer(&self) -> Result<(Arc<dyn crate::keys::KeySigner>, russh::keys::PublicKey)> {
        (self.inner.signer.lock().unwrap().clone())
            .ok_or_else(|| anyhow!("{}", tr("此手机尚无密钥")))
    }

    /// 用此手机的密钥试连电脑、读主机列表；成了存下电脑（旧版逐台添加的主机不再要）、重新连接。
    fn finish(&self, qr: &Qr, hub: &QrHost, listener: &dyn PairListener) -> PairResult {
        let named = qr.s.clone();
        let tried = (|| -> Result<Vec<String>> {
            let (signer, public) = self.signer()?;
            let mine = Keys::new(vec![Identity::Store { public, signer }]);
            let route = Route {
                jump: qr.j.as_ref().map(hop).transpose()?,
                target: hop(hub)?,
            };
            // 内网的电脑经跳板机试：在家添加，出门也能用
            let via = match (
                &route.jump,
                runtime().block_on(ssh::is_private(&hub.a, hub.p)),
            ) {
                (Some(_), true) => Via::Jump,
                _ => Via::Direct,
            };
            listener.step(PairStep::Testing {
                jump: via == Via::Jump,
            });
            stop_if_cancelled(listener)?;
            let (conn, _) = ssh::connect(&route, &mine, via)?;
            listener.step(PairStep::Listing);
            let machine = conn.hello.machine.clone();
            let mut stream = conn.state_watch();
            let first = runtime().block_on(async {
                tokio::time::timeout(Duration::from_secs(15), stream.next()).await
            });
            let hosts = match first {
                Ok(Some(Ok(store))) => (store.servers.iter())
                    .filter(|server| server.machine.as_deref() != Some(machine.as_str()))
                    .map(|server| server.name.clone())
                    .collect(),
                _ => named.clone(),
            };
            stop_if_cancelled(listener)?;
            let mut config = Config::load(&self.inner.dir).unwrap_or_default();
            config.hub = Some(HubConfig {
                name: hub.n.clone(),
                hop: hop_config(hub),
            });
            config.jump = qr.j.as_ref().map(hop_config);
            config.save(&self.inner.dir)?;
            Ok(hosts)
        })();
        match tried {
            Ok(hosts) => {
                listener.step(PairStep::Done);
                if let Err(err) = self.restart() {
                    log::warn!("Could not start connection after adding host: {err}");
                }
                PairResult {
                    hosts,
                    failed: None,
                    registered: true,
                }
            }
            Err(err) => {
                let reason = format!("{err:#}");
                log::warn!("Connection test failed: {reason}");
                listener.step(PairStep::Failed {
                    reason: reason.clone(),
                });
                PairResult {
                    hosts: named,
                    failed: Some(reason),
                    registered: true,
                }
            }
        }
    }
}

/// 等到界面上点了「取消」。
async fn cancel_requested(listener: &dyn PairListener) {
    while !listener.cancelled() {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn stop_if_cancelled(listener: &dyn PairListener) -> Result<()> {
    match listener.cancelled() {
        true => bail!("{}", tr("已取消")),
        false => Ok(()),
    }
}

/// 登记没成时同一个二维码能不能再试：还没交给电脑上的 Kuai（临时密钥在那时作废），也不是主机密钥对不上、
/// 登录被拒（二维码已用掉、已失效）。
fn retryable(err: &anyhow::Error, reached: &AtomicBool) -> bool {
    !reached.load(Ordering::SeqCst)
        && err.downcast_ref::<ssh::KeyChanged>().is_none()
        && err.downcast_ref::<ssh::Rejected>().is_none()
}

/// 用临时密钥登录电脑（和跳板机），交出公钥、等电脑上允许。`reached`：交给了电脑上的 Kuai。
async fn register(
    qr: &Qr,
    hub: &QrHost,
    temp: &Keys,
    hello: &Hello,
    code: &str,
    reached: &AtomicBool,
    listener: &dyn PairListener,
) -> Result<()> {
    listener.code(code.to_string());
    listener.step(PairStep::Connecting);
    // 跳板机：先登录，内网的电脑经它转发；它自己也要登记（只许转发）
    let jump = match &qr.j {
        None => None,
        Some(host) => {
            let handle = ssh::login::<tokio::net::TcpStream>(&hop(host)?, temp, None, true).await?;
            Some(Arc::new(handle))
        }
    };
    let jump_done = async {
        let Some(handle) = &jump else {
            return Ok(());
        };
        // SSH 主机当跳板机：电脑上允许时由电脑写进此手机的公钥
        if forward_only(qr) {
            return Ok(());
        }
        (exchange(handle, hello, code, reached, || {}).await)
            .map_err(|err| anyhow!("{}", tf!("跳板机：{err}", err = format!("{err:#}"))))
    };
    let hub_done = async {
        let target = hop(hub)?;
        let handle = match (&jump, ssh::is_private(&hub.a, hub.p).await) {
            (Some(jump), true) => {
                let stream = ssh::forward(jump, &target).await?;
                ssh::login(&target, temp, Some(stream), false).await?
            }
            _ => ssh::login::<tokio::net::TcpStream>(&target, temp, None, false).await?,
        };
        exchange(&handle, hello, code, reached, || {
            listener.step(PairStep::Waiting)
        })
        .await
    };
    let (jumped, done) = futures::join!(jump_done, hub_done);
    if let Some(handle) = jump {
        let _ = handle
            .disconnect(russh::Disconnect::ByApplication, "", "")
            .await;
    }
    done?;
    jumped
}

/// 在登录上的主机上运行 `kuai --pair`（临时密钥只许运行它）：交出公钥，收确认码、等登记好。
async fn exchange(
    handle: &Handle<Pinned>,
    hello: &Hello,
    code: &str,
    reached: &AtomicBool,
    waiting: impl Fn(),
) -> Result<()> {
    let mut channel = handle.channel_open_session().await?;
    reached.store(true, Ordering::SeqCst);
    channel.exec(true, "kuai --pair").await?;
    let mut line = serde_json::to_vec(hello)?;
    line.push(b'\n');
    channel.data(&line[..]).await?;
    let mut buffer = Vec::new();
    let mut stderr = Vec::new();
    let read = async {
        while let Some(message) = channel.wait().await {
            match message {
                ChannelMsg::Data { data } => {
                    buffer.extend_from_slice(&data);
                    while let Some(end) = buffer.iter().position(|b| *b == b'\n') {
                        let text: Vec<u8> = buffer.drain(..=end).collect();
                        let text = String::from_utf8_lossy(&text);
                        let Ok(reply) = serde_json::from_str::<Reply>(text.trim()) else {
                            continue;
                        };
                        match reply {
                            Reply::Code { code: theirs } => {
                                if theirs != code {
                                    bail!("{}", tr("确认码不一致，已停止"));
                                }
                                waiting();
                            }
                            Reply::Done => return Ok(()),
                            Reply::Error { reason } => bail!("{reason}"),
                        }
                    }
                }
                ChannelMsg::ExtendedData { data, .. } => stderr.extend_from_slice(&data),
                ChannelMsg::Close | ChannelMsg::Eof => break,
                _ => {}
            }
        }
        let why = String::from_utf8_lossy(&stderr).trim().to_string();
        match why.is_empty() {
            true => bail!("{}", tr("主机上的 Kuai 未响应")),
            false => bail!("{why}"),
        }
    };
    match tokio::time::timeout(Duration::from_secs(ANSWER + 30), read).await {
        Ok(result) => result,
        Err(_) => bail!("{}", tr("电脑上 2 分钟内未允许")),
    }
}
