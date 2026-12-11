//! 手机客户端的 Rust 核心，经 UniFFI 导出给安卓。
//!
//! 手机就是又一个 Kuai 客户端：App 里自带 SSH（russh），登录主机后经主机上的固定入口
//! `~/.kuai/bin/kuai --connect` 接上那里的常驻进程，之后的握手、请求复用、终端都交给 fr-channel
//! （[`fr_channel::Connection::connect_external`]）。
//!
//! 两条路：
//! - 直连：公网上的主机。
//! - 经跳板机：内网的主机。手机登录跳板机（用户的一台公网主机），开一条 direct-tcpip 通道到主机的
//!   sshd（跳板机看到的地址），在通道里和主机再做一次 SSH 握手。手机和主机之间是端到端的 SSH，
//!   跳板机只转发字节。

use std::io::{Read, Write};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use fr_channel::{Connection, ExternalLink, ExternalPipes};
use russh::client::{self, Handle, Handler};
use russh::keys::{PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{ChannelMsg, Disconnect};
use tokio::runtime::Runtime;

uniffi::setup_scaffolding!();

/// 核心的版本：和电脑版、kuaid 同一个版本号
#[uniffi::export]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").into()
}

/// 每一步（连上、握手、登录、开通道）最多等这么久
const STEP_TIMEOUT: Duration = Duration::from_secs(20);

/// 整个进程共用一个运行时：SSH 连接的收发都在它上面
fn runtime() -> &'static Runtime {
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
    /// 直连的主机、跳板机：手机看到的地址。经跳板机的主机：跳板机看到的地址
    pub host: String,
    pub port: u16,
    pub user: String,
    /// 认得的主机密钥（配对时从电脑带过来）：对不上就不连
    pub host_key: PublicKey,
}

/// 怎么连到主机。
#[derive(Clone, Debug)]
pub struct Route {
    /// 经哪台跳板机；直连时为空
    pub jump: Option<Hop>,
    pub target: Hop,
}

impl Route {
    /// 显示、报错用的名字
    pub fn name(&self) -> String {
        let target = format!(
            "{}@{}:{}",
            self.target.user, self.target.host, self.target.port
        );
        match &self.jump {
            Some(jump) => format!("{target}（经由 {}@{}）", jump.user, jump.host),
            None => target,
        }
    }
}

/// 一次连接各段花的时间。
#[derive(Clone, Debug, Default)]
pub struct Timings {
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

/// 只认一把主机密钥。
struct Pinned {
    expected: PublicKey,
    /// 看到的主机密钥对不上时记下来，报错时说清楚
    mismatch: Arc<Mutex<Option<String>>>,
}

impl Handler for Pinned {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let seen = match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key,
            PublicKeyOrCertificate::Certificate(_) => {
                *self.mismatch.lock().unwrap() =
                    Some("主机出示的是证书，而非配对时记录的密钥".into());
                return Ok(false);
            }
        };
        if seen.key_data() == self.expected.key_data() {
            return Ok(true);
        }
        *self.mismatch.lock().unwrap() = Some(format!(
            "主机密钥与配对时记录的不一致：收到 {}，记录的是 {}",
            seen.fingerprint(Default::default()),
            self.expected.fingerprint(Default::default())
        ));
        Ok(false)
    }
}

fn config() -> Arc<client::Config> {
    Arc::new(client::Config {
        // 和电脑上 ssh 的 ServerAliveInterval=10、ServerAliveCountMax=3 一样：线路卡死约 30 秒发现
        keepalive_interval: Some(Duration::from_secs(10)),
        keepalive_max: 3,
        inactivity_timeout: None,
        nodelay: true,
        ..Default::default()
    })
}

async fn step<T, E: std::fmt::Display>(
    what: &str,
    future: impl Future<Output = Result<T, E>>,
) -> Result<T> {
    match tokio::time::timeout(STEP_TIMEOUT, future).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(err)) => bail!("{what}失败：{err}"),
        Err(_) => bail!("{what}超时（{} 秒）", STEP_TIMEOUT.as_secs()),
    }
}

/// 握手、核对主机密钥、用 `key` 登录。`stream` 为空时自己连 TCP。
async fn login<S>(
    hop: &Hop,
    key: &Arc<PrivateKey>,
    stream: Option<S>,
    what: &str,
) -> Result<Handle<Pinned>>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let mismatch = Arc::new(Mutex::new(None));
    let handler = Pinned {
        expected: hop.host_key.clone(),
        mismatch: mismatch.clone(),
    };
    let connected = match stream {
        Some(stream) => {
            step(
                &format!("和{what}握手"),
                client::connect_stream(config(), stream, handler),
            )
            .await
        }
        None => {
            step(
                &format!("连接{what}"),
                client::connect(config(), (hop.host.as_str(), hop.port), handler),
            )
            .await
        }
    };
    let mut handle = match connected {
        Ok(handle) => handle,
        Err(err) => match mismatch.lock().unwrap().take() {
            Some(why) => bail!("{what}：{why}"),
            None => return Err(err),
        },
    };
    let auth = step(
        &format!("登录{what}"),
        handle.authenticate_publickey(
            hop.user.clone(),
            PrivateKeyWithHashAlg::new(key.clone(), None),
        ),
    )
    .await?;
    if !auth.success() {
        bail!(
            "登录{what}被拒绝（{}）：手机的公钥未登记在其 authorized_keys 中",
            hop.user
        );
    }
    Ok(handle)
}

/// 连接底下的 SSH 会话：结束时关掉，退出码在这里等。
struct Sessions {
    jump: Option<Handle<Pinned>>,
    target: Handle<Pinned>,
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

struct MobileLink {
    sessions: Mutex<Option<Sessions>>,
    exit: Arc<Exit>,
}

impl MobileLink {
    fn close(&self) {
        let Some(sessions) = self.sessions.lock().unwrap().take() else {
            return;
        };
        // 不在这里等：可能是在运行时的线程上被丢弃的
        runtime().spawn(async move {
            let _ = sessions
                .target
                .disconnect(Disconnect::ByApplication, "", "")
                .await;
            if let Some(jump) = sessions.jump {
                let _ = jump.disconnect(Disconnect::ByApplication, "", "").await;
            }
        });
        // 通道的读那头会因为连接断了收到结尾；万一没有，也别让等退出码的一直等
        let exit = self.exit.clone();
        runtime().spawn(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            exit.set(None);
        });
    }
}

impl ExternalLink for MobileLink {
    fn kill(&self) {
        self.close();
    }

    fn wait(&self) -> Option<i32> {
        self.exit.wait()
    }
}

impl Drop for MobileLink {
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

/// 登录（直连或经跳板机），开 session 通道执行 `script`，把它的输入输出接成 fr-channel 要的样子。
async fn open(
    route: &Route,
    key: &Arc<PrivateKey>,
    script: &str,
    timings: &mut Timings,
) -> Result<ExternalPipes> {
    let started = Instant::now();
    let (jump, target) = match &route.jump {
        None => {
            let target = login::<tokio::net::TcpStream>(&route.target, key, None, "主机").await?;
            timings.target_login = started.elapsed();
            (None, target)
        }
        Some(hop) => {
            let jump = login::<tokio::net::TcpStream>(hop, key, None, "跳板机").await?;
            timings.jump_login = Some(started.elapsed());
            let at = Instant::now();
            let tunnel = step(
                "在跳板机上打开到主机的通道",
                jump.channel_open_direct_tcpip(
                    route.target.host.clone(),
                    u32::from(route.target.port),
                    "127.0.0.1",
                    0,
                ),
            )
            .await
            .context("跳板机无法连接主机的 sshd，或不允许转发到该地址")?;
            timings.forward_open = Some(at.elapsed());
            let at = Instant::now();
            let target = login(&route.target, key, Some(tunnel.into_stream()), "主机").await?;
            timings.target_login = at.elapsed();
            (Some(jump), target)
        }
    };

    let at = Instant::now();
    let channel = step("打开会话通道", target.channel_open_session()).await?;
    // 不等主机回「开始执行了」：fr-channel 紧接着就发握手，省一个往返（和 OpenSSH 一样）。
    // 执行不了的话通道会关，握手那头读到结尾，照样报错
    step("执行启动脚本", channel.exec(false, script)).await?;
    timings.exec = at.elapsed();

    let (mut read, write) = channel.split();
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
                            "[trace] +{:>4} ms 收到 {:>5} 字节 {head:?}",
                            since.elapsed().as_millis(),
                            data.len()
                        );
                    }
                    let _ = out_tx.send(data.to_vec());
                }
                ChannelMsg::ExtendedData { data, ext: 1 } => {
                    let _ = err_tx.send(data.to_vec());
                }
                ChannelMsg::ExitStatus { exit_status } => code = i32::try_from(exit_status).ok(),
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        drop(out_tx);
        drop(err_tx);
        reader_exit.set(code);
    });
    let (in_tx, mut in_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
    runtime().spawn(async move {
        while let Some(bytes) = in_rx.recv().await {
            if write.data_bytes(bytes).await.is_err() {
                return;
            }
        }
        let _ = write.eof().await;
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
        link: Box::new(MobileLink {
            sessions: Mutex::new(Some(Sessions { jump, target })),
            exit,
        }),
    })
}

/// 连上主机上的 kuaid，返回 fr-channel 的连接（终端、git、文件这些接口都在上面）和各段耗时。
/// 会阻塞，不要在运行时的线程上调用。
pub fn connect(route: &Route, key: &Arc<PrivateKey>) -> Result<(Connection, Timings)> {
    let started = Instant::now();
    let mut timings = Timings::default();
    let mut exec_done = None;
    let connection = Connection::connect_external(&route.name(), |script| {
        let pipes = runtime().block_on(open(route, key, script, &mut timings))?;
        exec_done = Some(Instant::now());
        Ok(pipes)
    })?;
    timings.handshake = exec_done.map(|at| at.elapsed()).unwrap_or_default();
    timings.total = started.elapsed();
    Ok((connection, timings))
}

/// 读 OpenSSH 格式的私钥文件（技术验证用；App 里换成 Keystore 签名）。
pub fn load_key(path: &std::path::Path) -> Result<Arc<PrivateKey>> {
    let key = russh::keys::load_secret_key(path, None)
        .map_err(|err| anyhow!("读不了私钥 {}：{err}", path.display()))?;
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
