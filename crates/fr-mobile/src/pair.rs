//! 扫码添加主机（电脑那边见 [`fr_core::pair`]）。
//!
//! 1. 读二维码（[`Core::pair_read`]）：列出将访问的主机和账户。
//! 2. 添加（[`Core::pair_run`]）：按二维码核对主机密钥后用临时密钥登录（有跳板机时先登录它，内网主机
//!    经它转发），各台把此手机的公钥交给 `kuai --pair`，显示确认码，等电脑上「允许」。跳板机是 SSH
//!    主机（不装常驻进程）时只经它转发，手机的公钥由电脑写进去。
//! 3. 各台登记好以后用此手机的密钥逐台试连（内网主机经跳板机：在家添加，出门也能用），通过的写进
//!    主机列表。

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use fr_core::i18n::tr;
use fr_core::pair::{ANSWER, Hello, Qr, QrHost, Reply};
use fr_core::tf;
use russh::ChannelMsg;
use russh::client::Handle;

use crate::app::{Core, CoreError};
use crate::hosts::{Config, HopConfig, HostConfig};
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
    pub hosts: Vec<PairHost>,
    /// 跳板机；没设是 None
    pub jump: Option<PairHost>,
    /// 跳板机也是要添加的主机之一（同一张登记单，只登录一次）
    pub jump_is_host: bool,
}

/// 一台主机添加到哪一步了。
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum PairStep {
    Connecting,
    /// 交了公钥，等电脑上允许
    Waiting,
    /// 电脑上允许了、主机登记了，正在用此手机的密钥试连
    Testing,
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
    /// 第 `index` 台（二维码里的顺序；跳板机是 u32::MAX）到了哪一步
    fn step(&self, index: u32, step: PairStep);
}

/// 添加完的结果。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PairResult {
    /// 加上了几台
    pub added: u32,
    /// 失败的（名字和原因）；全部成功是空的
    pub failed: Vec<PairFailure>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PairFailure {
    pub name: String,
    pub reason: String,
}

/// 跳板机在 [`PairListener::step`] 里的序号
pub const JUMP_INDEX: u32 = u32::MAX;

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

/// 跳板机也是要添加的主机时它的登记单号：电脑上只开了一张，手机只登录、交换一次。
fn shared(qr: &Qr) -> Option<&str> {
    let jump = qr.j.as_ref().filter(|jump| !jump.t.is_empty())?;
    qr.h.iter()
        .any(|host| host.t == jump.t)
        .then_some(jump.t.as_str())
}

/// 跳板机是 SSH 主机：不装常驻进程，没有登记单，只经它转发。
fn forward_only(qr: &Qr) -> bool {
    qr.j.as_ref().is_some_and(|jump| jump.t.is_empty())
}

fn read(text: &str) -> Result<Qr> {
    if Qr::too_new(text) {
        bail!("{}", tr("请更新 Kuai 安卓版后再扫描"));
    }
    let qr = Qr::decode(text)
        .ok_or_else(|| anyhow!("{}", tr("不是 Kuai 的添加主机二维码，或版本不兼容")))?;
    if qr.h.is_empty() {
        bail!("{}", tr("二维码不含主机信息"));
    }
    Ok(qr)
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

#[uniffi::export]
impl Core {
    /// 读二维码的内容。不是添加主机的二维码时报错。
    pub fn pair_read(&self, text: String) -> Result<PairPlan, CoreError> {
        let qr = read(&text)?;
        Ok(PairPlan {
            hosts: qr.h.iter().map(view).collect(),
            jump: qr.j.as_ref().map(view),
            jump_is_host: shared(&qr).is_some(),
        })
    }

    /// 添加二维码里的主机，此手机叫 `name`。会阻塞到做完（电脑上要点「允许」，最多等约 2 分钟）。
    pub fn pair_run(
        &self,
        text: String,
        name: String,
        listener: Arc<dyn PairListener>,
    ) -> Result<PairResult, CoreError> {
        let qr = read(&text)?;
        let (signer, public) = self
            .inner
            .signer
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| anyhow!("{}", tr("此手机尚无密钥")))?;
        let phone_key = crate::keys::openssh_line(&public);
        let temp = ssh::decode_key(&qr.private_key())?;
        let temp = Keys::new(vec![Identity::File(temp)]);
        crate::manage::save_name(&self.inner.dir, &fr_core::pair::clean_name(&name));
        let code = fr_core::pair::confirm_code(&qr.b, &phone_key);
        let hello = Hello {
            key: phone_key,
            name: fr_core::pair::clean_name(&name),
        };
        let registered =
            runtime().block_on(register(&qr, &temp, &hello, &code, listener.as_ref()))?;
        // 用此手机的密钥逐台试连，通过的写进主机列表
        let mine = Keys::new(vec![Identity::Store { public, signer }]);
        let jump = qr.j.as_ref().map(hop).transpose()?;
        let mut config = Config::load(&self.inner.dir)?;
        if let Some(host) = &qr.j {
            config.jump = Some(hop_config(host));
        }
        let mut result = PairResult {
            added: 0,
            failed: Vec::new(),
        };
        for (index, host) in qr.h.iter().enumerate() {
            let index = index as u32;
            if let Some(reason) = registered.get(index as usize).cloned().flatten() {
                result.failed.push(PairFailure {
                    name: host.n.clone(),
                    reason,
                });
                continue;
            }
            listener.step(index, PairStep::Testing);
            let route = Route {
                jump: jump.clone(),
                target: hop(host)?,
            };
            let via = match (&jump, runtime().block_on(ssh::is_private(&host.a, host.p))) {
                (Some(_), true) => Via::Jump,
                _ => Via::Direct,
            };
            match ssh::connect(&route, &mine, via) {
                Ok(_) => {
                    listener.step(index, PairStep::Done);
                    add_host(&mut config, host);
                    result.added += 1;
                }
                Err(err) => {
                    let reason = format!("{err:#}");
                    log::warn!("试连 {} 失败：{reason}", host.n);
                    listener.step(
                        index,
                        PairStep::Failed {
                            reason: reason.clone(),
                        },
                    );
                    result.failed.push(PairFailure {
                        name: host.n.clone(),
                        reason,
                    });
                }
            }
        }
        if result.added > 0 {
            config.save(&self.inner.dir)?;
        }
        Ok(result)
    }
}

fn hop_config(host: &QrHost) -> HopConfig {
    HopConfig {
        address: host.a.clone(),
        port: host.p,
        user: host.u.clone(),
        host_key: host.k.clone(),
    }
}

/// 写进主机列表：同一个地址、端口、账户的换掉，没有的加上。
fn add_host(config: &mut Config, host: &QrHost) {
    let hop = hop_config(host);
    let same = |old: &HostConfig| {
        old.hop.address == hop.address && old.hop.port == hop.port && old.hop.user == hop.user
    };
    match config.hosts.iter_mut().find(|old| same(old)) {
        Some(old) => {
            old.name = host.n.clone();
            old.hop = hop;
            old.enabled = true;
        }
        None => config.hosts.push(HostConfig {
            id: fr_core::askpass::random_token()[..8].to_string(),
            name: host.n.clone(),
            hop,
            enabled: true,
        }),
    }
}

/// 用临时密钥登录各台（和跳板机），交出公钥、等电脑上允许。返回各台的失败原因（成功是 None）。
async fn register(
    qr: &Qr,
    temp: &Keys,
    hello: &Hello,
    code: &str,
    listener: &dyn PairListener,
) -> Result<Vec<Option<String>>> {
    listener.code(code.to_string());
    // 跳板机也是要添加的主机：它那一行的进度跟着跳板机走
    let shared = shared(qr);
    let mirrors: Vec<u32> =
        qr.h.iter()
            .enumerate()
            .filter(|(_, host)| Some(host.t.as_str()) == shared)
            .map(|(index, _)| index as u32)
            .collect();
    let jump_step = |step: PairStep| {
        for index in &mirrors {
            listener.step(*index, step.clone());
        }
        listener.step(JUMP_INDEX, step);
    };
    // 跳板机：先登录，内网主机经它转发；它自己也要登记（只许转发，也是要添加的主机时照常）
    let jump = match &qr.j {
        None => None,
        Some(host) => {
            jump_step(PairStep::Connecting);
            let hop = hop(host)?;
            let handle = ssh::login::<tokio::net::TcpStream>(&hop, temp, None, true)
                .await
                .map_err(|err| {
                    jump_step(PairStep::Failed {
                        reason: format!("{err:#}"),
                    });
                    err
                })?;
            Some(Arc::new(handle))
        }
    };
    let jump_done = async {
        let Some(handle) = &jump else {
            return Ok(());
        };
        if forward_only(qr) {
            // 电脑上允许时写进此手机的公钥；完没完看下面各台
            jump_step(PairStep::Waiting);
            return Ok(());
        }
        let result = exchange(handle, hello, code, || jump_step(PairStep::Waiting)).await;
        match &result {
            // 也是要添加的主机：「完成」等试连过了再报
            Ok(()) => listener.step(JUMP_INDEX, PairStep::Done),
            Err(err) => jump_step(PairStep::Failed {
                reason: format!("{err:#}"),
            }),
        }
        result
    };
    let hosts = qr.h.iter().enumerate().map(|(index, host)| {
        let jump = jump.clone();
        let mirror = Some(host.t.as_str()) == shared;
        async move {
            let index = index as u32;
            if mirror {
                // 跳板机那次登录已经登记了，结果见下面 `jumped`
                return None;
            }
            listener.step(index, PairStep::Connecting);
            let result = async {
                let hop = hop(host)?;
                let handle = match (&jump, ssh::is_private(&host.a, host.p).await) {
                    (Some(jump), true) => {
                        let stream = ssh::forward(jump, &hop).await?;
                        ssh::login(&hop, temp, Some(stream), false).await?
                    }
                    _ => ssh::login::<tokio::net::TcpStream>(&hop, temp, None, false).await?,
                };
                exchange(&handle, hello, code, || {
                    listener.step(index, PairStep::Waiting)
                })
                .await
            }
            .await;
            result.err().map(|err| {
                let reason = format!("{err:#}");
                listener.step(
                    index,
                    PairStep::Failed {
                        reason: reason.clone(),
                    },
                );
                reason
            })
        }
    });
    let (jumped, failed) = futures::join!(jump_done, futures::future::join_all(hosts));
    if let Some(handle) = jump {
        let _ = handle
            .disconnect(russh::Disconnect::ByApplication, "", "")
            .await;
        if forward_only(qr) {
            listener.step(JUMP_INDEX, PairStep::Done);
        }
    }
    if let Err(err) = jumped {
        // 跳板机没登记上：经它的主机都试连不了
        let reason = tf!("跳板机：{err}", err = format!("{err:#}"));
        return Ok(qr
            .h
            .iter()
            .zip(failed)
            .map(|(_, failed)| failed.or_else(|| Some(reason.clone())))
            .collect());
    }
    Ok(failed)
}

/// 在登录上的主机上运行 `kuai --pair`（临时密钥只许运行它）：交出公钥，收确认码、等登记好。
async fn exchange(
    handle: &Handle<Pinned>,
    hello: &Hello,
    code: &str,
    waiting: impl Fn(),
) -> Result<()> {
    let mut channel = handle.channel_open_session().await?;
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
