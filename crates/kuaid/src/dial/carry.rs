//! 不经 ssh 的主机（[`super::reach`]）没有 `ssh -L`：转发端口在到它的链路上搬字节（`net.open`，带
//! 流量控制）。这台电脑上听着，来一条连接就请那头开一条。

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::socket::Socket;
use fr_core::tf;

use super::link::Link;
use super::pipes::{Ctl, Pipes};
use crate::sync::LockExt as _;

/// 那头连它自己的端口最多等这么久（毫秒）
const WAIT: u64 = 10_000;
/// 一个端口同时最多转这么多条连接。那头和这台电脑共用网络（WSL 的镜像模式、`--network host` 的容器）、
/// 那个端口又没人听时，那头连到的就是这里：一条引出下一条，不拦着就一直开下去
const MOST: usize = 256;
/// 隔这么久看一遍链路断了没有
const LOOK: Duration = Duration::from_millis(200);
/// 看那头是不是共用网络，最多等这么久
const PROBE: Duration = Duration::from_secs(3);

/// 听着的端口。叫停它（[`Ctl::kill`]）就不听了，开着的连接都断开。
pub struct Port {
    address: SocketAddr,
    stopped: AtomicBool,
    /// 开着的连接：这一头，和那头开的那条
    open: Mutex<HashMap<u64, (Socket, Arc<dyn Ctl>)>>,
    next: AtomicU64,
    /// 转着的几条，还没连上那头的也算
    busy: AtomicUsize,
}

impl Ctl for Port {
    fn kill(&self) {
        if self.stopped.swap(true, Ordering::AcqRel) {
            return;
        }
        for (stream, far) in self.open.locked().values() {
            let _ = stream.shutdown(Shutdown::Both);
            far.kill();
        }
        // 正等着下一条连接：自己连一下，让它醒来
        let _ = TcpStream::connect_timeout(&self.address, LOOK);
    }

    fn wait(&self) -> Option<i32> {
        None
    }
}

impl Port {
    /// 在这台电脑的 `port` 上听。
    pub fn listen(port: u16) -> Result<(TcpListener, Arc<Port>)> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .map_err(|_| ApiError::new(ErrorCode::Conflict, tf!("端口 {port} 已被占用", port)))?;
        let port = Arc::new(Port {
            address: listener.local_addr()?,
            stopped: AtomicBool::new(false),
            open: Mutex::default(),
            next: AtomicU64::new(1),
            busy: AtomicUsize::new(0),
        });
        Ok((listener, port))
    }

    /// 来的连接都转到 `link` 那头的 `to`（地址、端口），到叫停、链路断了为止。
    pub fn serve(self: &Arc<Self>, listener: TcpListener, link: &Arc<Link>, to: (&str, u16)) {
        let (port, watched) = (self.clone(), link.clone());
        std::thread::spawn(move || {
            while !port.stopped() {
                if watched.is_down() {
                    port.kill();
                }
                std::thread::sleep(LOOK);
            }
        });
        for stream in listener.incoming() {
            if self.stopped() {
                return;
            }
            let Ok(stream) = stream else {
                // 开着的文件太多这类：歇一下再接
                std::thread::sleep(LOOK);
                continue;
            };
            if self.busy.load(Ordering::Relaxed) >= MOST {
                continue;
            }
            self.busy.fetch_add(1, Ordering::Relaxed);
            let (port, link, host, at) = (self.clone(), link.clone(), to.0.to_string(), to.1);
            std::thread::spawn(move || {
                let _ = port.carry(stream, &link, (&host, at));
                port.busy.fetch_sub(1, Ordering::Relaxed);
            });
        }
    }

    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    /// 一条连接，到两头都关了为止。
    fn carry(&self, stream: TcpStream, link: &Arc<Link>, to: (&str, u16)) -> Result<()> {
        stream.set_nodelay(true)?;
        let stream = Socket::from(stream);
        let (reader, writer) = (stream.clone(), stream.clone());
        let Pipes {
            stdin,
            stdout,
            mut stderr,
            ctl,
        } = link.net(to, WAIT, true)?;
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.open.locked().insert(id, (stream, ctl.clone()));
        // 登记以前就叫停了的，那边没断到这条
        if self.stopped() {
            let _ = writer.shutdown(Shutdown::Both);
            ctl.kill();
        }
        std::thread::spawn(move || std::io::copy(&mut stderr, &mut std::io::sink()));
        // 这一头说完了：那头的标准输入跟着关（`stdin` 丢掉）
        std::thread::spawn(move || copy(reader, stdin));
        if copy(stdout, &*writer).is_err() {
            // 这一头的程序不在了：那头也不用再送
            ctl.kill();
        }
        ctl.wait();
        let _ = writer.shutdown(Shutdown::Both);
        self.open.locked().remove(&id);
        Ok(())
    }
}

/// `link` 那头和这台电脑共用网络（容器用主机的网络、WSL 的镜像网络）：它连它的 `127.0.0.1`，连到的就是
/// 这台电脑。这时在同一个端口上听着转发，那头连的又是这个监听，一层套一层没有头。
///
/// 在这台电脑上临时听一个端口，请那头来连，看它收不收得到这边写的一串随机数。
pub fn same_network(link: &Arc<Link>) -> bool {
    let probe = || -> Result<bool> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let at = listener.local_addr()?.port();
        let mark = fr_core::askpass::random_token();
        let Pipes {
            stdin, stdout, ctl, ..
        } = link.net(("127.0.0.1", at), WAIT, true)?;
        let done = Arc::new(AtomicBool::new(false));
        let answering = {
            let (done, ctl, mark) = (done.clone(), ctl.clone(), mark.clone());
            let until = Instant::now() + PROBE;
            std::thread::spawn(move || {
                while !done.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((mut stream, _)) => drop(stream.write_all(mark.as_bytes())),
                        Err(_) if Instant::now() > until => return ctl.kill(),
                        Err(_) => std::thread::sleep(Duration::from_millis(5)),
                    }
                }
            })
        };
        let mut said = Vec::new();
        let _ = stdout.take(mark.len() as u64).read_to_end(&mut said);
        done.store(true, Ordering::Release);
        drop(stdin);
        ctl.kill();
        let _ = answering.join();
        Ok(said == mark.as_bytes())
    };
    probe().unwrap_or(false)
}

/// 读到头为止，读到一点写一点。
fn copy(mut from: impl Read, mut to: impl Write) -> std::io::Result<()> {
    let mut buf = vec![0u8; 64 << 10];
    loop {
        match from.read(&mut buf)? {
            0 => return Ok(()),
            n => to.write_all(&buf[..n])?,
        }
    }
}
