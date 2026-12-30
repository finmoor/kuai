//! 把主机上的端口转到这台电脑上（`host.forward`）：另起一个只做转发的 ssh（`-N -L`），登录和拨号时
//! 一样——知道的密码、口令自动回答，别的问发起的前端。不占链路的位置，跟着发起它的那个请求走：
//! 取消、前端断开就停。名单里这台主机的设置改了、停用了、删了（[`Hosts::follow`]），常驻进程要退出、
//! 升级（[`Hosts::stop_all`]），开着的也停。
//!
//! 别的主机名下的主机（`sa>sb`）：请 `sa` 把 `sb` 上的端口转到它那边一个空着的端口（它的
//! `host.forward`，发在到它的链路上），再把那个端口转过来；更往后的一层层往前转。各段各登录各的，
//! 一段停了整条停。
//!
//! 每条转发另登录一次。不经 ssh 的主机（[`super::reach`]）没有这个 ssh：在到它的链路上搬字节，见
//! [`super::carry`]。

use crate::sync::LockExt as _;
use std::net::{Ipv4Addr, TcpListener};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, bail};
use fr_core::i18n::tr;
use fr_core::protocol::{ApiError, DialFailure, ErrorCode, HostEvent, HostForward, method as m};
use fr_core::store::Store;
use fr_core::tf;
use serde_json::{Value, json};

use super::link::{Down, Stream, Streamed};
use super::pipes::Ctl;
use super::{Front, Hop, Hosts, Local, Node, Plan, Way, carry, start};

/// 在这台电脑的哪个端口上听，是不是非它不可。
type Listen = (u16, bool);

/// 一条开着（或者正在开）的转发。
pub(super) struct Live {
    /// 哪台主机
    key: String,
    /// 照什么连的
    way: Way,
    state: Mutex<LiveState>,
}

#[derive(Default)]
struct LiveState {
    /// 现在跑着的那个 ssh
    ctl: Option<Arc<dyn Ctl>>,
    /// 被叫停了：为什么
    halted: Option<Down>,
}

impl Live {
    /// 叫停：结束它的 ssh，之后起的也马上结束。
    pub(super) fn halt(&self, why: Down) {
        let ctl = {
            let mut state = self.state.locked();
            state.halted.get_or_insert(why);
            state.ctl.take()
        };
        if let Some(ctl) = ctl {
            ctl.kill();
        }
    }

    /// 名单成了 `store`：它是不是照旧设置连的（主机删了、停用了也算）。
    pub(super) fn stale(&self, store: &Store) -> bool {
        Way::of(store, &self.key).ok().map(Way::plain).as_ref() != Some(&self.way)
    }

    /// 现在跑着的是 `ctl`；已经被叫停了就马上结束它。
    fn running(&self, ctl: &Arc<dyn Ctl>) {
        let mut state = self.state.locked();
        match state.halted {
            Some(_) => ctl.kill(),
            None => state.ctl = Some(ctl.clone()),
        }
    }

    /// 那个 ssh 结束了。被叫停的话返回原因。
    fn ended(&self) -> Option<Down> {
        let mut state = self.state.locked();
        state.ctl = None;
        state.halted.clone()
    }
}

/// 这台电脑的 `port` 空着就是它。
fn free(port: u16) -> Option<u16> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).ok()?;
    Some(listener.local_addr().ok()?.port())
}

/// 这台电脑上监听哪个端口（见 [`HostForward::listen`]、[`HostForward::strict`]）。
fn pick_port(ask: &HostForward) -> Result<u16> {
    let wanted = ask.listen.unwrap_or(ask.port);
    if ask.strict {
        let taken = || {
            ApiError::new(
                ErrorCode::Conflict,
                tf!("端口 {port} 已被占用", port = wanted),
            )
        };
        return Ok(free(wanted).ok_or_else(taken)?);
    }
    // 没点名要哪个的，1024 以下的不用；转过来多半是用浏览器看，它不肯连的也不用
    let usable = ask.listen.is_some() || (wanted >= 1024 && fr_core::web::browsable(wanted));
    if let Some(port) = (usable && wanted != 0).then(|| free(wanted)).flatten() {
        return Ok(port);
    }
    crate::sshx::forward::free_port()
}

impl Hosts {
    /// `host.forward`：把主机 `ask.host` 上的端口转到这台电脑上。开起来了经 `front.progress` 报这台
    /// 电脑上监听的端口，然后一直开着：`front` 取消、断开了返回 Ok，ssh 结束了返回 Err（原因）。
    pub fn forward(&self, front: &Front, local: &Local, ask: &HostForward) -> Result<()> {
        let key = ask.host.trim();
        if key.is_empty() || key.split('>').any(|part| part.trim().is_empty()) {
            bail!(ApiError::new(ErrorCode::BadRequest, "host"));
        }
        if ask.port == 0 || (ask.strict && ask.listen == Some(0)) {
            bail!(ApiError::new(ErrorCode::BadRequest, "port"));
        }
        let way = Way::of(&local.store, key)?.plain();
        // 这台电脑起的 ssh 连的总是名单里的那台：别的主机名下的，是最前面那台
        let first = key.split('>').next().unwrap_or(key);
        // 不经 ssh 的没有它：在链路上搬
        let reach = (local.store.server(first)).is_some_and(|server| server.reach.is_some());
        let plan = match reach {
            true => None,
            false => Some(self.plan(first, front, local, (None, false))?),
        };
        let listen = (pick_port(ask)?, ask.strict);
        let live = Arc::new(Live {
            key: key.to_string(),
            way,
            state: Mutex::default(),
        });
        self.forwards.locked().push(live.clone());
        let to = (if ask.ipv4 { "127.0.0.1" } else { "localhost" }, ask.port);
        let ended = self.forward_to((plan.as_ref(), local), front, key, (listen, to), &live);
        (self.forwards.locked()).retain(|other| !Arc::ptr_eq(other, &live));
        ended
    }

    /// 把 `key` 上的 `to`（地址、端口）转到这台电脑的 `listen`，到结束为止（`plan`：怎么连名单里
    /// 最前面那台；不经 ssh 的没有）。名单里的主机另起一个 ssh；别的主机名下的（`via>server`），先请
    /// `via` 把它转到 `via` 上一个空着的端口，再把那个端口转过来（`via` 也可以是名下的，一层层往前）。
    fn forward_to(
        &self,
        (plan, local): (Option<&Plan>, &Local),
        front: &Front,
        key: &str,
        (listen, to): (Listen, (&str, u16)),
        live: &Arc<Live>,
    ) -> Result<()> {
        let (host, port) = to;
        let Some((via, server)) = key.rsplit_once('>') else {
            let Some(plan) = plan else {
                return self.forward_over(local, front, key, (listen, to), live);
            };
            let (mut listen, strict) = listen;
            for left in (0..3).rev() {
                let ended = self.retry_plain(plan, front, |plain| {
                    self.forward_once(plan, front, plain, (listen, (host, port)), live)
                });
                // 挑好以后、ssh 听上以前被别的程序占走了：换一个
                let taken = (ended.as_ref().err())
                    .is_some_and(|err| ApiError::code_of(err) == Some(ErrorCode::Conflict));
                match free(0).filter(|_| taken && !strict && left > 0) {
                    Some(port) => listen = port,
                    None => return ended,
                }
            }
            unreachable!("最后一次总是返回");
        };
        let stream = self.forward_on(local, front, (via, server), to)?;
        // 等它那边开起来：第一块是它那边监听的端口
        let far = loop {
            if front.abort.fired() {
                return Ok(());
            }
            match stream.next(Duration::from_millis(100)) {
                Ok(Streamed::Chunk(event)) => {
                    let port = event.get("port").and_then(Value::as_u64);
                    if let Some(port) = port.and_then(|port| u16::try_from(port).ok()) {
                        break port;
                    }
                }
                Ok(Streamed::End(Err(err))) => return Err(err.into()),
                Ok(Streamed::End(Ok(_))) => {
                    bail!(ApiError::new(ErrorCode::Failed, tr("主机连接已断开")))
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    bail!(ApiError::new(ErrorCode::Failed, stream.down().message()))
                }
            }
        };
        // 它那边停了（ssh 断了、它的名单改了、到它的链路断了）：这边的也停，带上原因
        let stream = Arc::new(stream);
        let watcher = (stream.clone(), live.clone());
        std::thread::spawn(move || {
            let (stream, live) = watcher;
            if let Some(why) = stream.ended() {
                live.halt(why);
            }
        });
        // 它那边只听 127.0.0.1：写 localhost 的话，Windows 版的 sshd 先连 ::1，连不上不再试 127.0.0.1
        let to = (listen, ("127.0.0.1", far));
        let ended = self.forward_to((plan, local), front, via, to, live);
        stream.close();
        ended
    }

    /// 请 `via` 把它名单里 `server` 上的 `to`（地址、端口）转到它那边（随便一个空着的端口）：在到它
    /// 的链路上发 `host.forward`。
    fn forward_on(
        &self,
        local: &Local,
        front: &Front,
        (via, server): (&str, &str),
        (host, port): (&str, u16),
    ) -> Result<Stream> {
        let way = Way::of(&local.store, via)?;
        let ask = HostForward {
            host: server.to_string(),
            port,
            listen: Some(0),
            strict: false,
            ipv4: host == "127.0.0.1",
        };
        let mut retried = false;
        loop {
            // 接不通的是 `via`：细节（卡在登录的哪一步）不带，免得算到要转的这台头上（同拨号）
            let (link, dialed) = self.link((via, &way), front, local).map_err(|err| {
                let ApiError { code, message, .. } = ApiError::from_anyhow(&err);
                ApiError::new(code, message)
            })?;
            match link.stream(m::HOST_FORWARD, json!(ask), front.relay_asker(via)) {
                Ok(stream) => return Ok(stream),
                // 拿到的是一条刚断、正在收的旧链路：重新拨一次
                Err(_) if link.is_down() && !dialed && !retried => {
                    retried = true;
                    self.drop_link(via, &link);
                }
                Err(err) => return Err(err),
            }
        }
    }

    /// 名单里不经 ssh 的 `key`：在到它的链路上转，到叫停、链路断了为止。
    fn forward_over(
        &self,
        local: &Local,
        front: &Front,
        key: &str,
        ((mut listen, strict), to): (Listen, (&str, u16)),
        live: &Arc<Live>,
    ) -> Result<()> {
        let way = Way::of(&local.store, key)?;
        let (link, _) = self.link((key, &way), front, local)?;
        let lost = || match link.down() {
            Some(down) => ApiError::new(ErrorCode::Failed, down.message()),
            None => ApiError::new(ErrorCode::Failed, tr("连接已断开")),
        };
        // 转着的时候链路算有人用
        let _hold = link.hold().ok_or_else(lost)?;
        if listen == to.1 && carry::same_network(&link) {
            // 换一个听：在那个端口上听着，转过去的连接又连回这里，那头的程序也用不了它
            listen = free(0).filter(|_| !strict).ok_or_else(|| {
                ApiError::new(
                    ErrorCode::Conflict,
                    tf!("主机与此电脑共用网络，无需转发端口 {port}", port = listen),
                )
            })?;
        }
        let (listener, port) = carry::Port::listen(listen).or_else(|err| match strict {
            true => Err(err),
            false => carry::Port::listen(0),
        })?;
        let listen = listener.local_addr()?.port();
        let ctl: Arc<dyn Ctl> = port.clone();
        front.abort.watch(&ctl);
        live.running(&ctl);
        (front.progress)(HostEvent {
            port: Some(listen),
            ..Default::default()
        });
        port.serve(listener, &link, to);
        front.abort.clear();
        let halted = live.ended();
        if front.abort.fired() {
            return Ok(());
        }
        Err(match halted {
            Some(why) => ApiError::new(ErrorCode::Failed, why.message()),
            None => lost(),
        }
        .into())
    }

    /// 起一次转发用的 ssh，等到它结束。`plain`：用密钥登录的那几台不自动回答知道的口令。
    fn forward_once(
        &self,
        plan: &Plan,
        front: &Front,
        plain: bool,
        (listen, (host, port)): (u16, (&str, u16)),
        live: &Live,
    ) -> Result<()> {
        // 只做转发的不带 ssh-agent
        let Hop::Ssh { target, route } = &plan.hop else {
            bail!(ApiError::new(ErrorCode::Unsupported, "host"));
        };
        let target = Node {
            forward_agent: false,
            ..target.clone()
        };
        let (cmd, tags) = self.login(plan, front, (&target, route), "", plain);
        let rule = [
            "-L".to_string(),
            format!("127.0.0.1:{listen}:{host}:{port}"),
        ];
        let ssh = crate::sshx::forward::forwarding(&cmd, &rule);
        let pipes = self.runner.spawn_forward(ssh)?;
        front.abort.watch(&pipes.ctl);
        live.running(&pipes.ctl);
        let started = start::forward(pipes, &plan.watch, listen);
        // 登录上了的，输入的密码、口令这就记下：断了再开、开别的端口不用再问
        self.learn(plan, &tags, started.as_ref().err().map(DialFailure::of));
        drop(tags);
        let said = started.map(|forwarding| {
            (front.progress)(HostEvent {
                port: Some(listen),
                ..Default::default()
            });
            forwarding.wait()
        });
        front.abort.clear();
        let halted = live.ended();
        if front.abort.fired() {
            return Ok(());
        }
        let down = match halted {
            Some(why) => why,
            None => Down::Closed(said?),
        };
        bail!(ApiError::new(ErrorCode::Failed, down.message()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(port: u16, listen: Option<u16>, strict: bool) -> HostForward {
        HostForward {
            port,
            listen,
            strict,
            ..Default::default()
        }
    }

    #[test]
    fn 挑这台电脑上监听的端口() {
        let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let taken = held.local_addr().unwrap().port();
        let free = crate::files::tests::spare_port();
        // 空着的：和主机上的一样，点名要的照给
        assert_eq!(pick_port(&ask(free, None, false)).unwrap(), free);
        assert_eq!(pick_port(&ask(80, Some(free), false)).unwrap(), free);
        assert_eq!(pick_port(&ask(80, Some(free), true)).unwrap(), free);
        // 被占着：换一个空着的；说了非它不可的算冲突
        let other = pick_port(&ask(taken, None, false)).unwrap();
        assert!(other != taken && other != 0, "{other}");
        let other = pick_port(&ask(80, Some(taken), false)).unwrap();
        assert!(other != taken && other != 0, "{other}");
        let err = pick_port(&ask(80, Some(taken), true)).unwrap_err();
        assert_eq!(ApiError::code_of(&err), Some(ErrorCode::Conflict));
        let err = pick_port(&ask(taken, None, true)).unwrap_err();
        assert_eq!(ApiError::code_of(&err), Some(ErrorCode::Conflict));
        // 没点名的，1024 以下的不用，浏览器不肯连的不用；点名要的照给
        assert!(pick_port(&ask(80, None, false)).unwrap() >= 1024);
        let blocked = (6665..6670)
            .find(|port| super::free(*port).is_some())
            .unwrap();
        assert_ne!(pick_port(&ask(blocked, None, false)).unwrap(), blocked);
        assert_eq!(pick_port(&ask(80, Some(blocked), true)).unwrap(), blocked);
    }
}
