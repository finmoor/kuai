//! 把主机上的端口转到这台电脑上（`host.forward`）：另起一个只做转发的 ssh（`-N -L`），登录和拨号时
//! 一样——知道的密码、口令自动回答，别的问发起的前端。不占链路的位置，跟着发起它的那个请求走：
//! 取消、前端断开就停。名单里这台主机的设置改了、停用了、删了（[`Hosts::follow`]），常驻进程要退出、
//! 升级（[`Hosts::stop_all`]），开着的也停。
//!
//! 每条转发另登录一次；别的主机名下的主机（`sa>sb`）转不了。之后可以改成在链路上搬字节（不另登录，
//! `sa>sb` 也能用），要先有按 `scope` 的流量控制。

use std::net::{Ipv4Addr, TcpListener};
use std::sync::{Arc, Mutex};

use anyhow::{Context as _, Result, bail};
use fr_core::i18n::tr;
use fr_core::protocol::{ApiError, DialFailure, ErrorCode, HostEvent, HostForward};
use fr_core::store::Store;
use fr_core::tf;

use super::link::Down;
use super::pipes::Ctl;
use super::{Front, Hop, Hosts, Local, Node, Plan, Way, start};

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
            let mut state = self.state.lock().unwrap();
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
        let mut state = self.state.lock().unwrap();
        match state.halted {
            Some(_) => ctl.kill(),
            None => state.ctl = Some(ctl.clone()),
        }
    }

    /// 那个 ssh 结束了。被叫停的话返回原因。
    fn ended(&self) -> Option<Down> {
        let mut state = self.state.lock().unwrap();
        state.ctl = None;
        state.halted.clone()
    }
}

/// 这台电脑上监听哪个端口（见 [`HostForward::listen`]、[`HostForward::strict`]）。
fn pick_port(ask: &HostForward) -> Result<u16> {
    let free = |port: u16| {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).ok()?;
        Some(listener.local_addr().ok()?.port())
    };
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
    // 没点名要哪个的，1024 以下的不用
    let usable = wanted != 0 && (ask.listen.is_some() || wanted >= 1024);
    (usable.then(|| free(wanted)).flatten())
        .or_else(|| free(0))
        .context(tr("无法分配端口"))
}

impl Hosts {
    /// `host.forward`：把主机 `ask.host` 上的端口转到这台电脑上。开起来了经 `front.progress` 报这台
    /// 电脑上监听的端口，然后一直开着：`front` 取消、断开了返回 Ok，ssh 结束了返回 Err（原因）。
    pub fn forward(&self, front: &Front, local: &Local, ask: &HostForward) -> Result<()> {
        let key = ask.host.trim();
        if key.is_empty() || key.split('>').any(|part| part.trim().is_empty()) {
            bail!(ApiError::new(ErrorCode::BadRequest, "host"));
        }
        if key.contains('>') {
            bail!(ApiError::new(
                ErrorCode::Unsupported,
                tr("暂不支持为其他主机名下的主机转发端口")
            ));
        }
        if ask.port == 0 || (ask.strict && ask.listen == Some(0)) {
            bail!(ApiError::new(ErrorCode::BadRequest, "port"));
        }
        let way = Way::of(&local.store, key)?.plain();
        let plan = Plan::new(key, front, local, (None, false))?;
        let listen = pick_port(ask)?;
        let live = Arc::new(Live {
            key: key.to_string(),
            way,
            state: Mutex::default(),
        });
        self.forwards.lock().unwrap().push(live.clone());
        let ended = self.retry_plain(&plan, front, |plain| {
            self.forward_once(&plan, front, plain, (listen, ask.port), &live)
        });
        (self.forwards.lock().unwrap()).retain(|other| !Arc::ptr_eq(other, &live));
        ended
    }

    /// 起一次转发用的 ssh，等到它结束。`plain`：用密钥登录的那几台不自动回答知道的口令。
    fn forward_once(
        &self,
        plan: &Plan,
        front: &Front,
        plain: bool,
        (listen, port): (u16, u16),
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
            format!("127.0.0.1:{listen}:localhost:{port}"),
        ];
        let pipes = (self.runner).spawn(crate::sshx::forward::forwarding(&cmd, &rule))?;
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
        let free = {
            let probe = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            probe.local_addr().unwrap().port()
        };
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
        // 没点名的，1024 以下的不用
        assert!(pick_port(&ask(80, None, false)).unwrap() >= 1024);
    }
}
