//! 手机自带的 SSH（russh）：登录主机（[`Session::open`]）后开通道经主机上的固定入口
//! `~/.kuai/bin/kuai --connect`（Windows 主机是 `kuai.exe`，见 [`Session::connect`]）接上那里的常驻进程，
//! 之后的握手、请求复用、终端都交给 fr-channel（[`fr_channel::Connection::connect_external`]）。一个会话上
//! 可以开好几条通道：手机只登录电脑，经它连接的主机各用一条（见 [`crate::app`]）。
//!
//! 两条线路（[`Line`]）：
//! - 直连：手机直接连主机的 sshd。
//! - 经跳板机：手机登录跳板机（用户的一台公网主机），开一条 direct-tcpip 通道到主机的 sshd，在通道里和
//!   主机再做一次 SSH 握手。手机和主机之间是端到端的 SSH，跳板机只转发字节。
//!
//! 自动选（[`Via::Auto`]）：公网地址直连；内网地址先直连，[`HEAD_START`] 内没登录上就同时经跳板机，
//! 先登录上的用（在家同一个 Wi-Fi 时直连，在外面经跳板机）。直连时主机密钥对不上当作连不上（别的网络里
//! 同一个地址是另一台机器）；经跳板机时对不上就停下，报主机密钥已变化（[`KeyChanged`]）。

use std::io::{Read, Write};
use std::net::IpAddr;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use fr_channel::{Connection, ExternalLink, ExternalPipes};
use fr_core::i18n::tr;
use fr_core::tf;
use russh::client::{self, Handle, Handler};
use russh::keys::{PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};

use crate::keys::{Identity, Keys, StoreSigner};
use russh::{ChannelMsg, ChannelWriteHalf, Disconnect};
use tokio::runtime::Runtime;

/// 每一步（连上、握手、登录、开通道）最多等这么久
const STEP_TIMEOUT: Duration = Duration::from_secs(20);

/// 内网主机先直连这么久，没登录上再同时经跳板机
pub const HEAD_START: Duration = Duration::from_millis(300);

/// 和跳板机赛跑时直连最多等这么久：内网地址这么久连不上就是不在那个网络里，不用等满 [`STEP_TIMEOUT`]
const DIRECT_LIMIT: Duration = Duration::from_secs(6);

/// 整个进程共用一个运行时：SSH 连接的收发都在它上面
pub(crate) fn runtime() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("fr-mobile-ssh")
            .enable_all()
            .build()
            .expect("无法启动 SSH 的运行时")
    })
}

/// 一台要登录的 SSH 服务器。
#[derive(Clone, Debug)]
pub struct Hop {
    /// 地址：直连时手机连它，经跳板机时跳板机连它（内网主机在两边是同一个地址）
    pub host: String,
    pub port: u16,
    pub user: String,
    /// 认得的主机密钥（添加时从电脑带过来）：对不上就不连
    pub host_key: PublicKey,
}

/// 怎么连到主机。
#[derive(Clone, Debug)]
pub struct Route {
    /// 跳板机；没设是空的
    pub jump: Option<Hop>,
    pub target: Hop,
}

impl Route {
    /// 显示、报错用的名字
    pub fn name(&self) -> String {
        format!(
            "{}@{}:{}",
            self.target.user, self.target.host, self.target.port
        )
    }
}

/// 走哪条线路。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    /// 按地址自动选（见模块说明）
    Auto,
    Direct,
    Jump,
}

/// 实际走的线路。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Line {
    #[default]
    Direct,
    Jump,
}

/// 一次连接各段花的时间。
#[derive(Clone, Debug, Default)]
pub struct Timings {
    pub line: Line,
    /// 跳板机：TCP、SSH 握手、登录
    pub jump_login: Option<Duration>,
    /// 跳板机上开 direct-tcpip 通道到主机的 sshd
    pub forward_open: Option<Duration>,
    /// 主机：（直连时含 TCP）SSH 握手、登录
    pub target_login: Duration,
    /// 开 session 通道、执行启动脚本
    pub exec: Duration,
    /// 从开始执行到 kuaid 握手完成（fr-channel 里的那段）
    pub handshake: Duration,
    pub total: Duration,
}

/// 主机密钥和添加时记的不一样（或者出示的是证书）。
#[derive(Debug, Clone)]
pub struct KeyChanged {
    /// 是跳板机的
    pub jump: bool,
    /// 收到的指纹；出示证书时是空的
    pub seen: String,
    pub expected: String,
}

impl std::fmt::Display for KeyChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match (self.jump, self.seen.is_empty()) {
            (false, false) => tf!(
                "主机密钥指纹不符：收到 {seen} · 已记录 {expected}",
                seen = self.seen,
                expected = self.expected
            ),
            (true, false) => tf!(
                "跳板机的主机密钥指纹不符：收到 {seen} · 已记录 {expected}",
                seen = self.seen,
                expected = self.expected
            ),
            (false, true) => tr("主机出示的是证书，而非添加时记录的密钥").to_string(),
            (true, true) => tr("跳板机出示的是证书，而非记录的密钥").to_string(),
        };
        f.write_str(&text)
    }
}

impl std::error::Error for KeyChanged {}

/// 登录被拒绝：手机的公钥没登记在那个账户的 authorized_keys 里。
#[derive(Debug, Clone)]
pub struct Rejected {
    pub jump: bool,
    pub user: String,
}

impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self.jump {
            false => tf!(
                "主机拒绝登录（{user}）：此手机的公钥未登记",
                user = self.user
            ),
            true => tf!(
                "跳板机拒绝登录（{user}）：此手机的公钥未登记",
                user = self.user
            ),
        };
        f.write_str(&text)
    }
}

impl std::error::Error for Rejected {}

/// 只认一把主机密钥。
pub(crate) struct Pinned {
    expected: PublicKey,
    jump: bool,
    /// 看到的主机密钥对不上时记下来，报错时说清楚
    mismatch: Arc<Mutex<Option<KeyChanged>>>,
}

impl Handler for Pinned {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let expected = self.expected.fingerprint(Default::default()).to_string();
        let seen = match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key,
            PublicKeyOrCertificate::Certificate(_) => {
                *self.mismatch.lock().unwrap() = Some(KeyChanged {
                    jump: self.jump,
                    seen: String::new(),
                    expected,
                });
                return Ok(false);
            }
        };
        if seen.key_data() == self.expected.key_data() {
            return Ok(true);
        }
        *self.mismatch.lock().unwrap() = Some(KeyChanged {
            jump: self.jump,
            seen: seen.fingerprint(Default::default()).to_string(),
            expected,
        });
        Ok(false)
    }
}

/// 连接的设置。主机密钥只协商 `host_key` 那一种算法：主机有好几把（ed25519、ECDSA）时，对方出示的
/// 才是记着的那把。
fn config(host_key: &PublicKey) -> Arc<client::Config> {
    let preferred = russh::Preferred {
        key: std::borrow::Cow::Owned(vec![host_key.algorithm()]),
        ..Default::default()
    };
    Arc::new(client::Config {
        preferred,
        // 和电脑上 ssh 的 ServerAliveInterval=10、ServerAliveCountMax=3 一样：线路卡死约 30 秒发现
        keepalive_interval: Some(Duration::from_secs(10)),
        keepalive_max: 3,
        inactivity_timeout: None,
        nodelay: true,
        ..Default::default()
    })
}

/// 一步操作，限时 [`STEP_TIMEOUT`]。`what` 是做什么（已经按界面语言写好的）。
async fn step<T, E: std::fmt::Display>(
    what: &str,
    future: impl Future<Output = Result<T, E>>,
) -> Result<T> {
    match tokio::time::timeout(STEP_TIMEOUT, future).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(err)) => bail!("{}", tf!("{what}失败：{err}", what = what, err = err)),
        Err(_) => bail!(
            "{}",
            tf!(
                "{what}超时（{secs} 秒）",
                what = what,
                secs = STEP_TIMEOUT.as_secs()
            )
        ),
    }
}

/// 握手、核对主机密钥、用 `keys` 依次试着登录。`stream` 为空时自己连 TCP。`jump`：登录的是跳板机。
pub(crate) async fn login<S>(
    hop: &Hop,
    keys: &Keys,
    stream: Option<S>,
    jump: bool,
) -> Result<Handle<Pinned>>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let mismatch = Arc::new(Mutex::new(None));
    let handler = Pinned {
        expected: hop.host_key.clone(),
        jump,
        mismatch: mismatch.clone(),
    };
    let (connect, auth) = match jump {
        false => (tr("连接主机"), tr("登录主机")),
        true => (tr("连接跳板机"), tr("登录跳板机")),
    };
    let connected = match stream {
        Some(stream) => {
            step(
                connect,
                client::connect_stream(config(&hop.host_key), stream, handler),
            )
            .await
        }
        None => {
            step(
                connect,
                client::connect(
                    config(&hop.host_key),
                    (hop.host.as_str(), hop.port),
                    handler,
                ),
            )
            .await
        }
    };
    let mut handle = match connected {
        Ok(handle) => handle,
        Err(err) => match mismatch.lock().unwrap().take() {
            Some(changed) => return Err(changed.into()),
            None => return Err(err),
        },
    };
    let mut success = false;
    for identity in keys.0.iter() {
        let done = match identity {
            Identity::File(key) => {
                step(
                    auth,
                    handle.authenticate_publickey(
                        hop.user.clone(),
                        PrivateKeyWithHashAlg::new(key.clone(), None),
                    ),
                )
                .await?
            }
            Identity::Store { public, signer } => {
                let mut signer = StoreSigner {
                    signer: signer.clone(),
                };
                step(
                    auth,
                    handle.authenticate_publickey_with(
                        hop.user.clone(),
                        public.clone(),
                        None,
                        &mut signer,
                    ),
                )
                .await?
            }
        };
        if done.success() {
            success = true;
            break;
        }
    }
    if !success {
        return Err(Rejected {
            jump,
            user: hop.user.clone(),
        }
        .into());
    }
    Ok(handle)
}

/// 地址是不是内网的（家里、公司、Tailscale 这种）：手机不一定直连得到。认不出的主机名去解析，解析不了
/// 也算内网（跳板机那边也许解析得了）。
pub(crate) async fn is_private(host: &str, port: u16) -> bool {
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
        return private_ip(ip);
    }
    if host.ends_with(".local") || host.ends_with(".lan") || !host.contains('.') {
        return true;
    }
    match tokio::time::timeout(
        Duration::from_secs(3),
        tokio::net::lookup_host((host, port)),
    )
    .await
    {
        Ok(Ok(addrs)) => {
            let addrs: Vec<_> = addrs.collect();
            addrs.is_empty() || addrs.iter().any(|addr| private_ip(addr.ip()))
        }
        _ => true,
    }
}

pub(crate) fn private_ip(ip: IpAddr) -> bool {
    fr_core::pair::private_ip(ip)
}

/// 登录上的主机：经跳板机时连着跳板机。
struct Reached {
    jump: Option<Handle<Pinned>>,
    target: Handle<Pinned>,
    timings: Timings,
}

async fn direct(route: &Route, key: &Keys) -> Result<Reached> {
    let started = Instant::now();
    let target = login::<tokio::net::TcpStream>(&route.target, key, None, false).await?;
    Ok(Reached {
        jump: None,
        target,
        timings: Timings {
            line: Line::Direct,
            target_login: started.elapsed(),
            ..Timings::default()
        },
    })
}

async fn through(hop: &Hop, route: &Route, key: &Keys) -> Result<Reached> {
    let started = Instant::now();
    let jump = login::<tokio::net::TcpStream>(hop, key, None, true).await?;
    let jump_login = started.elapsed();
    let at = Instant::now();
    let tunnel = forward(&jump, &route.target).await?;
    let forward_open = at.elapsed();
    let at = Instant::now();
    let target = login(&route.target, key, Some(tunnel), false).await?;
    Ok(Reached {
        jump: Some(jump),
        target,
        timings: Timings {
            line: Line::Jump,
            jump_login: Some(jump_login),
            forward_open: Some(forward_open),
            target_login: at.elapsed(),
            ..Timings::default()
        },
    })
}

/// 在跳板机上开一条 direct-tcpip 通道到 `target` 的 sshd。
pub(crate) async fn forward(
    jump: &Handle<Pinned>,
    target: &Hop,
) -> Result<russh::ChannelStream<client::Msg>> {
    let open =
        jump.channel_open_direct_tcpip(target.host.clone(), u32::from(target.port), "127.0.0.1", 0);
    let tunnel = match tokio::time::timeout(STEP_TIMEOUT, open).await {
        Ok(Ok(tunnel)) => tunnel,
        Ok(Err(russh::Error::ChannelOpenFailure(why))) => bail!(
            "{}",
            match why {
                russh::ChannelOpenFailure::AdministrativelyProhibited => {
                    tr("跳板机不允许转发到该主机").to_string()
                }
                russh::ChannelOpenFailure::ConnectFailed => tr("跳板机无法连接该主机").to_string(),
                other => tf!("跳板机转发失败：{why}", why = format!("{other:?}")),
            }
        ),
        Ok(Err(err)) => bail!("{}", tf!("跳板机转发失败：{why}", why = err)),
        Err(_) => bail!("{}", tr("跳板机转发超时")),
    };
    Ok(tunnel.into_stream())
}

/// 登录到主机，线路按 `via` 选（见模块说明）。
async fn reach(route: &Route, key: &Keys, via: Via) -> Result<Reached> {
    let jump = route.jump.as_ref();
    match (via, jump) {
        (Via::Direct, _) | (Via::Auto, None) => return direct(route, key).await,
        (Via::Jump, None) => bail!("{}", tr("未设置跳板机")),
        (Via::Jump, Some(hop)) => return through(hop, route, key).await,
        (Via::Auto, Some(_)) => {}
    }
    let hop = jump.expect("上面判断过");
    if !is_private(&route.target.host, route.target.port).await {
        return direct(route, key).await;
    }
    let first = async {
        match tokio::time::timeout(DIRECT_LIMIT, direct(route, key)).await {
            Ok(reached) => reached,
            Err(_) => bail!("{}", tr("直连超时")),
        }
    };
    tokio::pin!(first);
    match tokio::time::timeout(HEAD_START, &mut first).await {
        Ok(Ok(reached)) => return Ok(reached),
        // 直连不上（不在这个网络里、密钥对不上是别的机器）：只经跳板机
        Ok(Err(_)) => return through(hop, route, key).await,
        Err(_) => {}
    }
    let second = through(hop, route, key);
    tokio::pin!(second);
    tokio::select! {
        reached = &mut first => match reached {
            Ok(reached) => Ok(reached),
            Err(_) => second.await,
        },
        reached = &mut second => match reached {
            Ok(reached) => Ok(reached),
            Err(err) => first.await.map_err(|_| err),
        },
    }
}

/// 登录上的 SSH 会话（经跳板机时连着跳板机）。上面可以开好几条通道，每条接一个常驻进程连接
/// （[`Session::connect`]）：电脑自己一条，经它连接的主机各一条。手机和各条通道都放下了才断开。
pub struct Session {
    jump: Option<Arc<Handle<Pinned>>>,
    target: Arc<Handle<Pinned>>,
    /// 显示、报错用的名字（[`Route::name`]）
    name: String,
    /// 登录各段花的时间、走的线路
    timings: Timings,
}

impl Session {
    /// 登录（线路按 `via` 选，见模块说明）。会阻塞，不要在运行时的线程上调用。
    pub fn open(route: &Route, key: &Keys, via: Via) -> Result<Arc<Session>> {
        let Reached {
            jump,
            target,
            timings,
        } = runtime().block_on(reach(route, key, via))?;
        Ok(Arc::new(Session {
            jump: jump.map(Arc::new),
            target: Arc::new(target),
            name: route.name(),
            timings,
        }))
    }

    /// 走的哪条线路。
    pub fn line(&self) -> Line {
        self.timings.line
    }

    /// 在主机上开一条 direct-tcpip 通道连它那边的 `host:port`（转发主机上的本机网址，见
    /// [`crate::forward`]）。
    pub(crate) async fn direct(
        &self,
        host: &str,
        port: u16,
    ) -> Result<russh::Channel<client::Msg>> {
        let open = self.target.channel_open_direct_tcpip(
            host.to_string(),
            u32::from(port),
            "127.0.0.1",
            0,
        );
        Ok(tokio::time::timeout(STEP_TIMEOUT, open).await??)
    }

    /// 还连着（跳板机那段也是）。
    pub fn is_alive(&self) -> bool {
        !self.target.is_closed() && self.jump.as_ref().is_none_or(|jump| !jump.is_closed())
    }

    /// 开一条通道接上主机上的常驻进程，返回 fr-channel 的连接（终端、git、文件这些接口都在上面）和
    /// 各段耗时（登录的那几段是这个会话登录时的）。会阻塞，不要在运行时的线程上调用。
    ///
    /// 主机是 Linux 还是 Windows 事先不知道（同电脑上 kuaid 的拨号）：先按 Linux 的写法启动（连上过、
    /// 是 Windows 的先按 Windows），启动脚本没接上就换另一种再开一条。都不行报头一次的错；其中一次说的
    /// 是没装 kuaid 就报那一句（另一种写法在那台上本来就跑不了）。
    ///
    /// `start`：常驻进程被人关闭了也启动。上一次说了被关闭了才带，更早的 kuaid 不认这个参数。
    pub fn connect(self: &Arc<Self>, start: bool) -> Result<(Connection, Timings)> {
        let windows = windows_hosts().lock().unwrap().contains(&self.name);
        let first = match self.connect_once(windows, start) {
            Ok(done) => return Ok(done),
            Err((false, err)) => return Err(err),
            Err((true, err)) => err,
        };
        if fr_core::protocol::ApiError::closed_in(&first) {
            return Err(first);
        }
        match self.connect_once(!windows, start) {
            Ok(done) => {
                let mut known = windows_hosts().lock().unwrap();
                match !windows {
                    true => known.insert(self.name.clone()),
                    false => known.remove(&self.name),
                };
                Ok(done)
            }
            Err((_, second)) if missing(&second) && !missing(&first) => Err(second),
            Err(_) => Err(first),
        }
    }

    /// 按一种写法接一次。失败时带着「执行了启动脚本」（是启动脚本、握手没成，换一种写法可能行）。
    fn connect_once(
        self: &Arc<Self>,
        windows: bool,
        start: bool,
    ) -> std::result::Result<(Connection, Timings), (bool, anyhow::Error)> {
        let started = Instant::now();
        let mut timings = self.timings.clone();
        let mut exec_done = None;
        // 手机连主机上在用的那一套（电脑上的正式版 Kuai 装的）
        let release = fr_core::profile::Profile::Release;
        let script = match windows {
            true => fr_core::boot::windows_entry_script_for(&release),
            false => fr_core::boot::entry_script_for(&release),
        };
        let script = match start {
            true => fr_core::boot::starting(&script),
            false => script,
        };
        let connected = Connection::connect_external(&self.name, &script, |script| {
            let pipes = runtime().block_on(self.exec(script, &mut timings))?;
            exec_done = Some(Instant::now());
            Ok(pipes)
        });
        let connection = connected.map_err(|err| (exec_done.is_some(), err))?;
        timings.handshake = exec_done.map(|at| at.elapsed()).unwrap_or_default();
        timings.total = started.elapsed();
        Ok((connection, timings))
    }

    /// 开 session 通道执行 `script`，把它的输入输出接成 fr-channel 要的样子。
    async fn exec(self: &Arc<Self>, script: &str, timings: &mut Timings) -> Result<ExternalPipes> {
        let at = Instant::now();
        let channel = step(tr("打开会话通道"), self.target.channel_open_session()).await?;
        // 不等主机回「开始执行了」：fr-channel 紧接着就发握手，省一个往返（和 OpenSSH 一样）。
        // 执行不了的话通道会关，握手那头读到结尾，照样报错
        step(tr("执行启动脚本"), channel.exec(false, script)).await?;
        timings.exec = at.elapsed();

        let (mut read, write) = channel.split();
        let write = Arc::new(write);
        let (out_tx, out_rx) = std::sync::mpsc::channel::<Vec<u8>>();
        let (err_tx, err_rx) = std::sync::mpsc::channel::<Vec<u8>>();
        let exit = Arc::new(Exit::default());
        let reader_exit = exit.clone();
        // 技术验证用：设了 FR_MOBILE_TRACE 就打出每块输出什么时候到、多大
        let trace = std::env::var_os("FR_MOBILE_TRACE").map(|_| Instant::now());
        runtime().spawn(async move {
            let mut code = None;
            while let Some(message) = read.wait().await {
                match message {
                    ChannelMsg::Data { data } => {
                        if let Some(since) = trace {
                            let head =
                                String::from_utf8_lossy(&data[..data.len().min(24)]).into_owned();
                            eprintln!(
                                "[trace] +{:>4} ms received {:>5} bytes {head:?}",
                                since.elapsed().as_millis(),
                                data.len()
                            );
                        }
                        let _ = out_tx.send(data.to_vec());
                    }
                    ChannelMsg::ExtendedData { data, ext: 1 } => {
                        let _ = err_tx.send(data.to_vec());
                    }
                    ChannelMsg::ExitStatus { exit_status } => {
                        code = i32::try_from(exit_status).ok()
                    }
                    ChannelMsg::Close => break,
                    _ => {}
                }
            }
            drop(out_tx);
            drop(err_tx);
            reader_exit.set(code);
        });
        let (in_tx, mut in_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
        let writer = write.clone();
        runtime().spawn(async move {
            while let Some(bytes) = in_rx.recv().await {
                if writer.data_bytes(bytes).await.is_err() {
                    return;
                }
            }
            let _ = writer.eof().await;
        });

        Ok(ExternalPipes {
            stdin: Box::new(ChunkWriter { tx: Some(in_tx) }),
            stdout: Box::new(ChunkReader {
                rx: out_rx,
                chunk: Vec::new(),
                at: 0,
            }),
            stderr: Box::new(ChunkReader {
                rx: err_rx,
                chunk: Vec::new(),
                at: 0,
            }),
            link: Box::new(ChannelLink {
                session: Mutex::new(Some(self.clone())),
                write,
                exit,
            }),
        })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let (target, jump) = (self.target.clone(), self.jump.clone());
        // 不在这里等：可能是在运行时的线程上被丢弃的
        runtime().spawn(async move {
            let _ = target.disconnect(Disconnect::ByApplication, "", "").await;
            if let Some(jump) = jump {
                let _ = jump.disconnect(Disconnect::ByApplication, "", "").await;
            }
        });
    }
}

/// 远程命令的退出码：通道关了才有。
#[derive(Default)]
struct Exit {
    code: Mutex<Option<Option<i32>>>,
    done: Condvar,
}

impl Exit {
    fn set(&self, code: Option<i32>) {
        let mut slot = self.code.lock().unwrap();
        if slot.is_none() {
            *slot = Some(code);
        }
        self.done.notify_all();
    }

    fn wait(&self) -> Option<i32> {
        let mut slot = self.code.lock().unwrap();
        while slot.is_none() {
            slot = self.done.wait(slot).unwrap();
        }
        slot.unwrap()
    }
}

/// 一条通道（接着一个常驻进程连接）：结束时只关这条通道，SSH 会话别的通道还在用。
struct ChannelLink {
    /// 用着的会话：通道关了就放下
    session: Mutex<Option<Arc<Session>>>,
    write: Arc<ChannelWriteHalf<client::Msg>>,
    exit: Arc<Exit>,
}

impl ChannelLink {
    fn close(&self) {
        let Some(session) = self.session.lock().unwrap().take() else {
            return;
        };
        let write = self.write.clone();
        // 不在这里等：可能是在运行时的线程上被丢弃的
        runtime().spawn(async move {
            let _ = write.close().await;
            // 最后一个用它的：断开
            drop(session);
        });
        // 通道的读那头会因为通道关了收到结尾；万一没有，也别让等退出码的一直等
        let exit = self.exit.clone();
        runtime().spawn(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            exit.set(None);
        });
    }
}

impl ExternalLink for ChannelLink {
    fn kill(&self) {
        self.close();
    }

    fn wait(&self) -> Option<i32> {
        self.exit.wait()
    }
}

impl Drop for ChannelLink {
    fn drop(&mut self) {
        self.close();
    }
}

/// 从收到的一块块数据里读，像读管子一样。送的那头丢弃了就是读到结尾。
struct ChunkReader {
    rx: std::sync::mpsc::Receiver<Vec<u8>>,
    chunk: Vec<u8>,
    at: usize,
}

impl Read for ChunkReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.at >= self.chunk.len() {
            match self.rx.recv() {
                Ok(chunk) => {
                    self.chunk = chunk;
                    self.at = 0;
                }
                Err(_) => return Ok(0),
            }
        }
        let n = out.len().min(self.chunk.len() - self.at);
        out[..n].copy_from_slice(&self.chunk[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// 写给远程命令的标准输入：交给运行时上的写任务。丢弃时关掉对面的标准输入。
struct ChunkWriter {
    tx: Option<tokio::sync::mpsc::Sender<Vec<u8>>>,
}

impl Write for ChunkWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let tx = self.tx.as_ref().ok_or(std::io::ErrorKind::BrokenPipe)?;
        // fr-channel 的写线程是普通线程，可以在这里等
        tx.blocking_send(bytes.to_vec())
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe))?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for ChunkWriter {
    fn drop(&mut self) {
        // 关掉发送端，写任务发 EOF 后结束
        self.tx.take();
    }
}

/// 连上过的 Windows 主机（[`Route::name`]）：下次先按 Windows 的写法启动。
fn windows_hosts() -> &'static Mutex<std::collections::HashSet<String>> {
    static HOSTS: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    HOSTS.get_or_init(Mutex::default)
}

/// 登录主机、接上那里的常驻进程（[`Session::open`]、[`Session::connect`]），返回连接和各段耗时（含走的
/// 哪条线路）。连接关了会话跟着断开。会阻塞，不要在运行时的线程上调用。
pub fn connect(route: &Route, key: &Keys, via: Via) -> Result<(Connection, Timings)> {
    let started = Instant::now();
    let session = Session::open(route, key, via)?;
    let (connection, mut timings) = session.connect(false)?;
    timings.total = started.elapsed();
    Ok((connection, timings))
}

/// 报的是主机上没装 kuaid。
fn missing(err: &anyhow::Error) -> bool {
    format!("{err:#}").contains(tr("主机上未安装 kuaid。请先用电脑上的 Kuai 连接此主机。"))
}

/// 读 OpenSSH 格式的私钥文件（调试用；正式的在密钥库里）。
pub fn load_key(path: &std::path::Path) -> Result<Arc<PrivateKey>> {
    let key = russh::keys::load_secret_key(path, None)
        .map_err(|err| anyhow!("读不了私钥 {}：{err}", path.display()))?;
    Ok(Arc::new(key))
}

/// 读二维码里的临时私钥（OpenSSH 格式）。
pub fn decode_key(pem: &str) -> Result<Arc<PrivateKey>> {
    let key = russh::keys::decode_secret_key(pem, None)
        .map_err(|err| anyhow!("读不了临时私钥：{err}"))?;
    Ok(Arc::new(key))
}

/// 读一行 OpenSSH 格式的公钥（`ssh-ed25519 AAAA… 注释`，前面带主机名的 known_hosts、ssh-keyscan
/// 的写法也认）。
pub fn parse_public_key(line: &str) -> Result<PublicKey> {
    let line = line.trim();
    if let Ok(key) = PublicKey::from_openssh(line) {
        return Ok(key);
    }
    // 去掉开头的主机名再试
    match line.split_once(' ') {
        Some((_, rest)) => {
            PublicKey::from_openssh(rest.trim()).map_err(|err| anyhow!("认不出这行公钥：{err}"))
        }
        None => bail!("认不出这行公钥"),
    }
}

#[cfg(test)]
mod tests {
    use super::private_ip;

    #[test]
    fn 内网地址() {
        let private = |text: &str| private_ip(text.parse().unwrap());
        for ip in [
            "192.168.1.20",
            "10.0.0.5",
            "172.16.0.1",
            "100.100.1.2",
            "127.0.0.1",
            "fd7a::1",
            "fe80::1",
        ] {
            assert!(private(ip), "{ip}");
        }
        for ip in [
            "203.0.113.10",
            "8.8.8.8",
            "100.128.0.1",
            "172.32.0.1",
            "2001:db8::1",
        ] {
            assert!(!private(ip), "{ip}");
        }
    }
}
