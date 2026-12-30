//! 连名单里的主机（[`Store::servers`]）。
//!
//! 到每台主机只有一条 ssh（[`Link`]），这台电脑上的各个前端共用：谁要连就在上面开一条虚拟连接
//! （[`Tunnel`]）。没有就先拨：起 ssh 登录上去（可能经几台跳板机），那一版的 kuaid 没装就装上，启动
//! 它的转接程序，握手。同时来连同一台的并成一次拨号。最后一条虚拟连接关掉以后链路再留一会儿
//! （[`IDLE`]），没人用了才断开。链路是照拨的时候名单里的设置连的（[`Way`]）：之后地址、登录方式、
//! 跳板机改了，或者主机停用、删掉了，它就不算数，断开（[`Hosts::follow`]）。
//!
//! 密码、口令：先用知道的（[`Hosts::secret`]：这次运行期间输入过、登录上了的，没有就是存着的）自动
//! 回答一次，没有、不对的问发起这次连接的前端；不许问人的（后台重连）直接失败。
//!
//! 只连（[`Hosts::attach`]）：不问人，也不装、不升级、不启动对面的 kuaid，在跑就连上看一眼。这样连着的
//! 另放一处（对面可能是旧的），有平常的链路时用平常的。
//!
//! 测试连接（[`Hosts::test`]）照给的设置另起一个 ssh 登录一次，只问主机的情况：不占链路，不装、不启动
//! kuaid。
//!
//! 不经 ssh 的主机（[`fr_core::store::Reach`]）：起的是插件给的命令，其余一样，见 [`reach`]。
//!
//! 名单里的主机名下的主机（键是 `sa>sb`，可以再往后）：不逐级转发。先接通 `sa`，在那条链路自己的
//! 连接上请它起 ssh 连 `sb`（[`Link::relay`]：怎么登录照它的名单、用它知道的密码，没有的经这边问
//! 前端），在这个 ssh 的管子上照常装、启动、握手，成了另一条链路，各占连接池里的一个位置。

pub mod boot;
mod carry;
pub mod forward;
pub mod kit;
pub mod link;
pub mod pick;
pub mod pipes;
pub mod reach;
pub mod start;
pub mod window;

use crate::sync::{CondvarExt as _, LockExt as _};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use fr_core::exec::Killer;
use fr_core::i18n::tr;
use fr_core::protocol::{
    ApiError, Ask, Bundle, CAP_HOSTS, CAP_LOGON, DialFailure, ErrorCode, HelloAsk, HostEvent,
    HostTested, Scope, ScopeOpen, method as m,
};
use fr_core::secrets::SecretRef;
use fr_core::store::{Server, Store};
use fr_core::tf;
use fr_plugin::proto::ReachCommand;
use serde_json::{Value, json};

use self::boot::Os;
use self::kit::Kit;
use self::link::{Asker as RelayAsker, Down, Hold, Link, Sink};
use self::pipes::{Ctl, Pipes};
use self::start::{Jump, Ready, Started, Watch};
use crate::secrets::{self, Secrets};
use crate::sshx::answers;
use crate::sshx::login::{self, Asker, Node};

/// 最后一条虚拟连接关掉以后，链路再留这么久：前端重连、接着开别的窗口不用重新登录
const IDLE: Duration = Duration::from_secs(60);
/// 直连不通，找一台能经的一共花多久
const VIA: Duration = Duration::from_secs(20);
/// 每隔这么久看一遍有没有该收的链路
const SWEEP: Duration = Duration::from_secs(5);
/// 首次安装上传 kuaid：这么久没有进展（写不进去，或者写完以后主机上的安装一直不结束）就放弃，
/// 结束 ssh、让出这台主机的拨号（同一台的别的前端在等它）
const UPLOAD_STALL: Duration = Duration::from_secs(120);

/// 怎么起 ssh。平时是 [`Ssh`]，测试时换成不经 ssh 的。
pub trait Runner: Send + Sync {
    /// 起一条命令、接上它的管子。
    fn spawn(&self, cmd: Command) -> Result<Pipes>;

    /// 同 [`Self::spawn`]，起的是只做转发的 ssh（[`crate::sshx::forward::forwarding`]）。
    fn spawn_forward(&self, cmd: Command) -> Result<Pipes> {
        self.spawn(cmd)
    }

    /// 密码转发要的环境变量（见 `Shared::start_askpass`）；没开成是空的。
    fn askpass_env(&self) -> Vec<(String, String)> {
        fr_core::git::extra_env().to_vec()
    }
}

/// 系统的 ssh。
pub struct Ssh;

impl Runner for Ssh {
    fn spawn(&self, cmd: Command) -> Result<Pipes> {
        pipes::spawn(cmd)
    }

    fn spawn_forward(&self, cmd: Command) -> Result<Pipes> {
        pipes::spawn_tied(cmd)
    }
}

/// 这台电脑到各台主机的链路。
pub struct Hosts {
    slots: Mutex<HashMap<String, Slot>>,
    /// 只连的那些（[`Self::attach`]）
    attached: Mutex<HashMap<String, Slot>>,
    /// 这次运行期间前端输入过、登录上了的密码和口令，按主机 id：同一次连接后面的 ssh、之后的重连
    /// 不用再问。只在内存里，没有前端连着时清掉
    typed: Mutex<HashMap<String, Typed>>,
    /// 存着的密码、口令
    secrets: Arc<Secrets>,
    /// 已经知道是 Windows 的主机（按链路的键记）：再连时直接用 Windows 的写法，不先按 Linux 试一次
    windows: Mutex<HashSet<String>>,
    /// 开着、正在开的端口转发（见 [`forward`]）
    forwards: Mutex<Vec<Arc<forward::Live>>>,
    runner: Box<dyn Runner>,
    /// 不经 ssh 的怎么进去
    reacher: std::sync::OnceLock<reach::Reacher>,
}

/// 输入过的一条。
struct Typed {
    /// 它对哪种登录作数（[`secrets::binding_of`]）：主机的地址、登录方式之后改了就不用
    binding: String,
    secret: String,
}

enum Slot {
    Dialing(Arc<Dialing>),
    /// 连着的链路，和它是照什么拨的
    Up(Arc<Link>, Way),
}

/// 怎么走到一台主机：依次经过的跳板机，最后是它自己。链路照它拨；名单里这几项改了，原来的链路连的
/// 就不算「这台主机」了。名单里的主机名下的（`sa>sb`）是到名单里那台（`sa`）怎么走：后面的在它的
/// 名单里，这边看不到。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Way(Vec<Node>);

impl Way {
    /// 照名单 `store`。主机不在名单里、停用着（它自己，或者要经过的哪一台）是 Err。
    pub(crate) fn of(store: &Store, key: &str) -> Result<Way> {
        let listed = key.split('>').next().unwrap_or(key);
        let (target, route) = routed(store, listed)?;
        // 跳板机上不转发 ssh-agent（见 `login::command`），它的这一项改了不算
        let jumps = route.into_iter().map(|jump| Node {
            forward_agent: false,
            ..Node::of(store, jump)
        });
        Ok(Way(jumps.chain([Node::of(store, target)]).collect()))
    }

    /// 目标主机，和依次经过的跳板机。
    pub(crate) fn nodes(&self) -> (&Node, &[Node]) {
        // 至少有目标主机这一台
        self.0.split_last().expect("Way 不为空")
    }

    /// 照名单 `store` 现在还是不是这么走（它是名单里的主机，不是谁名下的）。
    pub(crate) fn holds(&self, store: &Store) -> bool {
        Way::of(store, &self.nodes().0.id).is_ok_and(|now| now == *self)
    }

    /// 不看目标主机转不转发 ssh-agent 的：只做端口转发的 ssh 不带它，这一项改了不用重起。
    fn plain(mut self) -> Way {
        for node in &mut self.0 {
            node.forward_agent = false;
        }
        self
    }
}

/// 要收的几条链路排个先后：别的主机名下的（`sa>sb`）在前、它经过的那条（`sa`）在后。先收后面那条，
/// 前面的会跟着断，上面的前端看到的就是「连接已断开」，不是真正的原因。
fn inner_first(mut slots: Vec<(String, Slot)>) -> Vec<Slot> {
    slots.sort_by_key(|(key, _)| std::cmp::Reverse(key.matches('>').count()));
    slots.into_iter().map(|(_, slot)| slot).collect()
}

/// 名单 `store` 里的主机 `id` 和它依次经过的跳板机。不在名单里、停用着（它自己，或者要经过的哪一台）
/// 是 Err。
fn routed<'a>(store: &'a Store, id: &str) -> Result<(&'a Server, Vec<&'a Server>)> {
    let (target, route) =
        (store.route(id)).map_err(|err| ApiError::new(ErrorCode::NotFound, format!("{err:#}")))?;
    if target.disabled || route.iter().any(|jump| jump.disabled) {
        bail!(ApiError::new(ErrorCode::Conflict, tr("主机已停用")));
    }
    Ok((target, route))
}

/// 正在拨的一次。同时来连同一台主机的等它的结果。
struct Dialing {
    /// 照什么拨的
    way: Way,
    /// 发起的前端不许问人
    quiet: bool,
    /// 拨的途中名单改了（[`Hosts::follow`]）：拨好的不算数
    outdated: AtomicBool,
    outcome: Mutex<Option<Result<Arc<Link>, Failed>>>,
    done: Condvar,
}

#[derive(Clone)]
struct Failed {
    error: ApiError,
    /// 发起的前端取消了、走了：不是真的连不上
    aborted: bool,
}

/// 一次拨号的「停下」：发起的前端取消、断开时结束正在跑的那个 ssh。
#[derive(Default)]
pub struct Abort {
    fired: Arc<AtomicBool>,
    current: Mutex<Option<Arc<dyn Ctl>>>,
}

impl Abort {
    pub fn fire(&self) {
        self.fired.store(true, Ordering::Release);
        if let Some(ctl) = self.current.locked().take() {
            ctl.kill();
        }
    }

    pub fn fired(&self) -> bool {
        self.fired.load(Ordering::Acquire)
    }

    /// 停下了没有的标记：替它等的（问插件的）照着看。
    pub fn flag(&self) -> Arc<AtomicBool> {
        self.fired.clone()
    }

    /// 同 [`Self::watch`]，在跑的是一个进程树（不经 [`Pipes`] 起的 ssh）。
    pub fn hold(&self, killer: Killer) {
        self.watch(&(Arc::new(killer) as Arc<dyn Ctl>));
    }

    /// 现在在跑的是 `ctl`；已经要停了就马上结束它。
    fn watch(&self, ctl: &Arc<dyn Ctl>) {
        *self.current.locked() = Some(ctl.clone());
        if self.fired() {
            ctl.kill();
        }
    }

    fn clear(&self) {
        self.current.locked().take();
    }
}

/// 要连主机、要测试连接的那个前端。
pub struct Front<'a> {
    /// 它的连接号，和引起这次连接的请求（握手、`host.test`）的编号：提问发给它、带上这个编号
    pub conn: u64,
    pub request: u64,
    /// 不许问人（后台重连）
    pub quiet: bool,
    /// 只连：不装、不升级、不启动主机上的 kuaid（见 [`Hosts::attach`]）
    pub attach: bool,
    /// 主机的常驻进程被关闭了也拉起来（见 [`HelloAsk::start`]）
    pub start: bool,
    /// 它随带的安装包
    pub bundle: Option<&'a Bundle>,
    /// 它的环境变量：它那条连接转发过来的 ssh-agent
    pub env: Vec<(String, String)>,
    /// 它取消、断开时停下
    pub abort: &'a Abort,
    /// 进度报给它
    pub progress: Arc<dyn Fn(HostEvent) + Send + Sync>,
    /// 是不是正等着它回答密码、口令
    pub asking: Arc<dyn Fn() -> bool + Send + Sync>,
    /// 别的主机替它那边的 ssh 问的话（经转接连它名下的主机时）转给它问：编号、引起的请求换成这边的，
    /// 返回回答
    pub ask: RelayAsker,
}

impl<'a> Front<'a> {
    /// 后台自己连，没有前端：不问人，进度没人看。
    fn nobody(abort: &'a Abort) -> Front<'a> {
        Front {
            conn: 0,
            request: 0,
            quiet: true,
            attach: false,
            start: false,
            bundle: None,
            env: Vec::new(),
            abort,
            progress: Arc::new(|_| {}),
            asking: Arc::new(|| false),
            ask: Arc::new(|_| None),
        }
    }
}

impl Front<'_> {
    /// 经 `via` 转接、转发时，它替 ssh 问的话怎么问：问的是它名单里的哪台，前面加上它的键，前端认得
    /// 出是目标主机还是它那边的跳板机。
    fn relay_asker(&self, via: &str) -> RelayAsker {
        let (ask, via) = (self.ask.clone(), via.to_string());
        Arc::new(move |asked: Ask| {
            let server = (asked.server.as_deref()).map(|server| format!("{via}>{server}"));
            ask(Ask { server, ..asked })
        })
    }
}

/// 这台电脑自己的情况。
pub struct Local {
    /// 名单
    pub store: Store,
    /// 自己装在哪个目录里（`<版本>-<哈希>`；不是装出来的是空的）、程序在哪：没有随带的安装包时往
    /// 同平台的主机上装自己这份；转接跳板机也用它
    pub build: String,
    pub exe: PathBuf,
}

/// 一个前端通到主机的那条虚拟连接。
pub struct Tunnel {
    link: Arc<Link>,
    scope: Scope,
    /// 主机的握手结果
    pub hello: Value,
    /// 主机要知道前端收下了多少；还没报的有多少
    acks: Option<AtomicUsize>,
}

impl Tunnel {
    /// 前端发来的一条消息，原样转给主机。写不进去：链路断了。
    pub fn send(&self, line: &str, payload: &[u8]) -> std::io::Result<()> {
        self.link.write(self.scope, line, payload)
    }

    /// 前端又收下了 `size` 字节的负载：攒够了告诉主机。
    pub fn acked(&self, size: usize) {
        let Some(waiting) = &self.acks else {
            return;
        };
        if waiting.fetch_add(size, Ordering::AcqRel) + size >= crate::out::ACK_EVERY {
            self.link.ack(self.scope, waiting.swap(0, Ordering::AcqRel));
        }
    }

    /// 前端断开了。
    pub fn close(&self) {
        self.link.close_scope(self.scope);
    }
}

/// 一次拨号（测试连接）里不变的那些：连的是谁、怎么走。
struct Plan<'a> {
    /// 链路的键
    key: &'a str,
    hop: Hop,
    watch: Watch,
    local: &'a Local,
    /// 目标主机这次用的密码、口令（测试连接时填了没存的）：有就不用知道的
    given: Option<&'a str>,
    /// 目标主机知道的密码、口令不用（测试连接时表单里点了「清除」）：没有 `given` 就问
    no_saved: bool,
    /// 经转接的：转接的那台用知道的私钥口令只试了公钥认证，被拒绝了（见 [`Dialer::retry_plain`]）
    relay_keyed: AtomicBool,
    /// 主机是什么系统，接入的插件说了的：不用两种写法来回试
    os: Option<Os>,
}

/// 怎么到目标主机上执行一条命令。
enum Hop {
    /// 这台电脑起 ssh：照名单登录，密码、口令归这台电脑管
    Ssh {
        target: Node,
        /// 依次经过的跳板机
        route: Vec<Node>,
    },
    /// 经另一台主机转接：`link` 通到它，请它起 ssh 连它名单里的 `server`。怎么登录、密码和口令
    /// 都归它管
    Relay {
        link: Arc<Link>,
        server: String,
        /// 它替 ssh 问的话转给前端时，问的是哪台（它名单里的 id）前面加上这一段，成了这边的键
        via: String,
        /// 这次拨号期间占着 `link`：前后几个 ssh 之间不让它因为没人用被收掉
        _hold: Hold,
    },
    /// 这台电脑起插件给的命令，不经 ssh
    Reach(ReachCommand),
}

impl Hosts {
    /// 照 `local` 的名单连 `key`，进度报给 `front`。`(given, no_saved)` 见 [`Plan`] 同名的两项。
    fn plan<'a>(
        &self,
        key: &'a str,
        front: &Front,
        local: &'a Local,
        (given, no_saved): (Option<&'a str>, bool),
    ) -> Result<Plan<'a>> {
        let (target, route) = (local.store.route(key))
            .map_err(|err| ApiError::new(ErrorCode::NotFound, format!("{err:#}")))?;
        let mut watch = watch(front, &local.store, target, &route);
        let (hop, os) = match &target.reach {
            Some(reach) => {
                // 后台重连、只看一眼的不把它开起来：多半是人关的
                let reached = self.reach(reach, !front.quiet && !front.attach)?;
                watch.keep = reached.keep;
                let os = reach::os(&reached);
                (Hop::Reach(reached), os)
            }
            None => {
                let first = route.first().copied().unwrap_or(target);
                let mut target = Node::of(&local.store, target);
                let mut route: Vec<Node> = (route.into_iter())
                    .map(|jump| Node::of(&local.store, jump))
                    .collect();
                self.settle(
                    front,
                    local,
                    first,
                    route.first_mut().unwrap_or(&mut target),
                )?;
                (Hop::Ssh { target, route }, None)
            }
        };
        Ok(Plan {
            key,
            watch,
            hop,
            local,
            given,
            no_saved,
            relay_keyed: AtomicBool::new(false),
            os,
        })
    }

    /// 名单里的 `server`（要直接连的那台）连哪个地址、经不经别的主机，记在 `node` 上（见 [`pick`]）。认不出它的照名单里
    /// 填的连。都连不上的也照填的连一次，由 ssh 说为什么。
    fn settle(&self, front: &Front, local: &Local, server: &Server, node: &mut Node) -> Result<()> {
        let unreachable = || {
            let name = &server.name;
            ApiError::new(
                ErrorCode::Failed,
                tf!("无法连接 {name}：没有可用的地址", name = name),
            )
        };
        let filled = !server.destination.is_empty();
        // `~/.ssh/config` 里配了怎么转的照它的。集成测试里替身的 ssh 只认填的地址，几台又都是这台电脑：开着真的 SSH 服务时
        // 会连到它上面去
        let test = cfg!(debug_assertions) && std::env::var_os("FR_TEST_SSH").is_some();
        let picks = !filled || !test && crate::sshx::route::routable(&server.destination);
        let Some(known) = pick::Known::of(&local.store, server).filter(|_| picks) else {
            return if filled {
                Ok(())
            } else {
                Err(unreachable().into())
            };
        };
        let spots = pick::spots(&local.store, server, &fr_core::pair::resolve);
        node.known = Some(known.alias.clone());
        let miss = match pick::direct(&spots, &known) {
            Ok((spot, _)) => {
                node.destination = spot.destination;
                return Ok(());
            }
            Err(miss) => miss,
        };
        let until = Instant::now() + VIA;
        for peer in self.peers(front, &local.store, server) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() || front.abort.fired() {
                break;
            }
            let Some((link, _hold)) = self.peer_link(&peer, local, left) else {
                continue;
            };
            if let Ok((spot, _)) = pick::through(&link, &spots, &known) {
                node.destination = spot.destination;
                node.through = Some(peer);
                return Ok(());
            }
        }
        match miss {
            pick::Miss::Other => bail!(ApiError::new(
                ErrorCode::Conflict,
                tr("该地址现在是另一台主机。如果它更换了 SSH 主机密钥，请移除后重新添加。")
            )),
            pick::Miss::Silent if !filled => bail!(unreachable()),
            pick::Miss::Silent => Ok(()),
        }
    }

    /// 能经哪几台（名单里的编号）去 `server`：连着的在前；没人等着的（后台同步）只用连着的，不为它去连别的。
    fn peers(&self, front: &Front, store: &Store, server: &Server) -> Vec<String> {
        let phases = self.phases();
        let up = |one: &Server| phases.get(&one.id).copied();
        let mut peers: Vec<&Server> = (store.servers.iter())
            .filter(|one| one.id != server.id && !one.disabled && one.reach.is_none())
            .filter(|one| match up(one) {
                Some(up) => up,
                None => !front.quiet && !front.attach && !one.manual_connect,
            })
            .collect();
        peers.sort_by_key(|one| up(one).is_none());
        peers.into_iter().map(|one| one.id.clone()).collect()
    }

    /// 到名单里 `id` 的链路，没连着的不问人地连，最多等 `wait`。
    fn peer_link(&self, id: &str, local: &Local, wait: Duration) -> Option<(Arc<Link>, Hold)> {
        let abort = Arc::new(Abort::default());
        let (timer, over) = (abort.clone(), Arc::new(AtomicBool::new(false)));
        let done = over.clone();
        std::thread::spawn(move || {
            std::thread::sleep(wait);
            if !done.load(Ordering::Acquire) {
                timer.fire();
            }
        });
        let linked = self.unattended(id, local, &Front::nobody(&abort));
        over.store(true, Ordering::Release);
        linked.ok()
    }

    /// 先用哪种写法问：接入的插件说了的照它，上次是 Windows 的用 Windows 的，不然是 Linux 的。
    fn windows_first(&self, plan: &Plan) -> bool {
        match plan.os {
            Some(os) => os == Os::Windows,
            None => self.windows.locked().contains(plan.key),
        }
    }
}

impl Plan<'_> {
    /// 这台电脑登录的那几台：依次的跳板机，最后是目标主机。经转接的没有。
    fn nodes(&self) -> impl Iterator<Item = &Node> {
        let (target, route): (Option<&Node>, &[Node]) = match &self.hop {
            Hop::Ssh { target, route } => (Some(target), route),
            Hop::Relay { .. } | Hop::Reach(_) => (None, &[]),
        };
        route.iter().chain(target)
    }

    /// 目标主机是不是这台电脑名单里的 `id`。
    fn targets(&self, id: &str) -> bool {
        matches!(&self.hop, Hop::Ssh { target, .. } if target.id == id)
    }

    /// 这次给 `id` 那台用的密码、口令：带来的（只给目标主机），不然是 `hosts` 知道的；目标主机说了
    /// 不用知道的就没有。
    fn secret(&self, hosts: &Hosts, id: &str) -> Option<String> {
        let server = self.local.store.server(id)?;
        match (self.targets(id), self.given) {
            (true, Some(given)) => Some(given.to_string()),
            (true, None) if self.no_saved => None,
            _ => {
                // 认得出是这台机器的：给它别的地址存的密码也作数
                let known = (self.nodes()).any(|node| node.id == id && node.known.is_some());
                let others = server.also.iter().filter(|_| known).map(|other| Server {
                    destination: other.clone(),
                    ..server.clone()
                });
                (hosts.secret(server))
                    .or_else(|| others.into_iter().find_map(|one| hosts.secret(&one)))
            }
        }
    }
}

/// 等的是 `target`（经 `route`）、进度报给 `front`。
fn watch(front: &Front, store: &Store, target: &Server, route: &[&Server]) -> Watch {
    let progress = front.progress.clone();
    Watch {
        destination: match target.reach {
            None if !target.destination.is_empty() => target.destination.clone(),
            _ => target.name.clone(),
        },
        reach: target.reach.is_some(),
        me: (store.own.as_ref())
            .and_then(|own| own.machine.clone())
            .unwrap_or_default(),
        keep: false,
        jumps: (route.iter())
            .map(|jump| Jump {
                name: jump.name.clone(),
                destination: jump.destination.clone(),
            })
            .collect(),
        on_stage: Some(Arc::new(move |stage| {
            progress(HostEvent {
                stage: Some(stage),
                ..Default::default()
            })
        })),
        asking: front.asking.clone(),
    }
}

impl Hosts {
    pub fn with_runner(runner: Box<dyn Runner>, secrets: Arc<Secrets>) -> Arc<Hosts> {
        let hosts = Arc::new(Hosts {
            slots: Mutex::default(),
            attached: Mutex::default(),
            typed: Mutex::default(),
            secrets,
            windows: Mutex::default(),
            forwards: Mutex::default(),
            runner,
            reacher: Default::default(),
        });
        let weak = Arc::downgrade(&hosts);
        let _ = std::thread::Builder::new()
            .name("kuaid-links".into())
            .spawn(move || sweep(weak));
        hosts
    }

    /// 连这台主机用的密码、口令（用密码登录的是密码，不然是私钥口令）：这次运行期间输入过、登录上了
    /// 的，没有就是存着的。
    pub fn secret(&self, server: &Server) -> Option<String> {
        let typed = (self.typed.locked().get(&server.id))
            .filter(|typed| typed.binding == secrets::binding_of(server))
            .map(|typed| typed.secret.clone());
        typed.or_else(|| self.secrets.get(server))
    }

    /// 主机 `id` 输入过的不留：它删掉了，密码、口令另存了、清除了。
    pub fn forget(&self, id: &str) {
        self.typed.locked().remove(id);
    }

    /// 主机的登录方式改了（现在是 `server`）：输入过的不是给现在这种的就不留。测试连接时照新设置输入
    /// 的对得上，留着，存了设置以后连接不用再问。
    pub fn forget_stale(&self, server: &Server) {
        let mut typed = self.typed.locked();
        let stale = (typed.get(&server.id))
            .is_some_and(|typed| typed.binding != secrets::binding_of(server));
        if stale {
            typed.remove(&server.id);
        }
    }

    /// 没有前端连着了：输入过的密码、口令不留。
    pub fn forget_typed(&self) {
        self.typed.locked().clear();
    }

    /// 有链路连着、正在拨，有端口转发开着：常驻进程不算闲着。
    pub fn busy(&self) -> bool {
        self.pools().iter().any(|pool| !pool.locked().is_empty())
            || !self.forwards.locked().is_empty()
    }

    /// 平常的链路、只连的链路各放一处。
    fn pools(&self) -> [&Mutex<HashMap<String, Slot>>; 2] {
        [&self.slots, &self.attached]
    }

    fn pool(&self, attach: bool) -> &Mutex<HashMap<String, Slot>> {
        match attach {
            true => &self.attached,
            false => &self.slots,
        }
    }

    /// 各条链路都断开、端口转发都停（要退出、升级）。
    pub fn stop_all(&self) {
        let drained = self.pools().map(|pool| pool.locked().drain().collect());
        for slot in drained.into_iter().flat_map(inner_first) {
            if let Slot::Up(link, _) = slot {
                link.retire(Down::Retired);
            }
        }
        let forwards = self.forwards.locked().clone();
        for live in forwards {
            live.halt(Down::Retired);
        }
    }

    /// 名单变了（现在是 `store`）：照旧设置连着的链路断开，上面的前端收到原因、被挂断，再连就照新的
    /// 拨。照旧设置正在拨的让出位置（拨好了也不留），新来的马上照新的拨。照旧设置开着的端口转发停掉。
    pub fn follow(&self, store: &Store) {
        let moved = |key: &String, slot: &mut Slot| {
            let way = match slot {
                Slot::Up(_, way) => &*way,
                Slot::Dialing(dialing) => &dialing.way,
            };
            Way::of(store, key).ok().as_ref() != Some(way)
        };
        let outdated = (self.pools()).map(|pool| pool.locked().extract_if(moved).collect());
        for slot in outdated.into_iter().flat_map(inner_first) {
            match slot {
                Slot::Up(link, _) => link.retire(Down::Changed),
                Slot::Dialing(dialing) => dialing.outdated.store(true, Ordering::Release),
            }
        }
        let forwards = self.forwards.locked().clone();
        for live in forwards.iter().filter(|live| live.stale(store)) {
            live.halt(Down::Changed);
        }
    }

    /// 替 `front` 接通主机（握手 `ask` 里的 `host`）：有现成的链路就用（`ask.redial` 的不用，断开
    /// 重拨），没有就拨；在上面开一条虚拟连接，主机发来的消息交给 `sink`。
    pub fn open(
        &self,
        front: &Front,
        local: &Local,
        ask: &HelloAsk,
        sink: Arc<dyn Sink>,
    ) -> Result<Tunnel> {
        let key = ask.host.trim();
        // 主机的 id 里没有空白（见 `Server::checked`）
        let odd = |part: &str| part.is_empty() || part.contains(char::is_whitespace);
        if key.split('>').any(odd) {
            bail!(ApiError::new(ErrorCode::BadRequest, "host"));
        }
        let way = Way::of(&local.store, key)?;
        // 要重拨：现成的那条断开，上面的前端收到原因、被挂断，各自再连。正在拨的就是新的，等它
        if ask.redial {
            let up = {
                let mut slots = self.slots.locked();
                match slots.get(key) {
                    Some(Slot::Up(..)) => slots.remove(key),
                    _ => None,
                }
            };
            if let Some(Slot::Up(link, _)) = up {
                link.retire(Down::Retired);
            }
        }
        let ask = ScopeOpen {
            scope: 0,
            api: ask.api,
            client: ask.client.clone(),
            lang: ask.lang.clone(),
            ack: true,
        };
        let mut retried = false;
        loop {
            let (link, dialed) = self.link((key, &way), front, local)?;
            match link.open_scope(&ask, sink.clone()) {
                Ok((scope, mut hello)) => {
                    let acks = (hello.as_object_mut()).and_then(|hello| hello.remove("ack"));
                    return Ok(Tunnel {
                        link,
                        scope,
                        hello,
                        acks: acks.map(|_| AtomicUsize::new(0)),
                    });
                }
                // 拿到的是一条刚断、正在收的旧链路：重新拨一次
                Err(_) if link.is_down() && !dialed && !retried => {
                    retried = true;
                    self.drop_link(key, &link);
                }
                Err(err) => return Err(err),
            }
        }
    }

    /// 后台用（同步）：接通名单里的 `key`，有现成的链路就用。不许问人：要密码、要确认主机密钥而没存着
    /// 的直接失败。返回链路和占着它的 [`Hold`]（丢掉才算没人用）。
    pub fn quiet_link(&self, key: &str, local: &Local) -> Result<(Arc<Link>, Hold)> {
        self.unattended(key, local, &Front::nobody(&Abort::default()))
    }

    /// 只连名单里的 `key`：有平常的链路就用它，没有就不问人地连一条，主机上的 kuaid 没装、没在跑、
    /// 太旧都是 Err，不去动它。`abort`：不等了。
    pub fn attach(&self, key: &str, local: &Local, abort: &Abort) -> Result<(Arc<Link>, Hold)> {
        let live = {
            let way = Way::of(&local.store, key)?;
            match self.slots.locked().get(key) {
                Some(Slot::Up(link, dialed)) if *dialed == way => Some(link.clone()),
                _ => None,
            }
        };
        if let Some(link) = live
            && let Some(hold) = link.hold()
        {
            return Ok((link, hold));
        }
        let front = Front {
            attach: true,
            ..Front::nobody(abort)
        };
        self.unattended(key, local, &front)
    }

    /// `link` 是只连的那条，而到 `key` 已经有平常的链路了：该换过去。
    pub fn superseded(&self, key: &str, link: &Arc<Link>) -> bool {
        self.usual(key)
            .is_some_and(|usual| !Arc::ptr_eq(&usual, link))
    }

    fn unattended(&self, key: &str, local: &Local, front: &Front) -> Result<(Arc<Link>, Hold)> {
        let way = Way::of(&local.store, key)?;
        let (link, _) = self.link((key, &way), front, local)?;
        let hold = link.hold().ok_or_else(|| anyhow!("{}", tr("连接已断开")))?;
        Ok((link, hold))
    }

    /// 到 `key` 平常的那条链路，连着的才有。
    pub fn usual(&self, key: &str) -> Option<Arc<Link>> {
        match self.slots.locked().get(key) {
            Some(Slot::Up(link, _)) if !link.is_down() => Some(link.clone()),
            _ => None,
        }
    }

    /// 正在拨的、连着的（true）：主机的键。
    pub fn phases(&self) -> HashMap<String, bool> {
        (self.slots.locked().iter())
            .filter_map(|(key, slot)| match slot {
                Slot::Up(link, _) => (!link.is_down()).then(|| (key.clone(), true)),
                Slot::Dialing(_) => Some((key.clone(), false)),
            })
            .collect()
    }

    /// 现在连着的链路（主机的键）。
    pub fn live(&self) -> Vec<String> {
        (self.slots.locked().iter())
            .filter_map(|(key, slot)| match slot {
                Slot::Up(link, _) if !link.is_down() => Some(key.clone()),
                _ => None,
            })
            .collect()
    }

    /// 到 `key` 的链路（照 `way` 连的）；第二项是这条是不是刚拨出来的。
    fn link(
        &self,
        (key, way): (&str, &Way),
        front: &Front,
        local: &Local,
    ) -> Result<(Arc<Link>, bool)> {
        let pool = self.pool(front.attach);
        loop {
            if front.abort.fired() {
                bail!(ApiError::new(ErrorCode::Cancelled, tr("已取消")));
            }
            let (mine, replaced) = {
                let mut slots = pool.locked();
                match slots.get(key) {
                    Some(Slot::Up(link, dialed)) if !link.is_down() && dialed == way => {
                        return Ok((link.clone(), false));
                    }
                    Some(Slot::Dialing(theirs)) => (Err(theirs.clone()), None),
                    _ => {
                        let mine = Arc::new(Dialing {
                            way: way.clone(),
                            quiet: front.quiet,
                            outdated: AtomicBool::new(false),
                            outcome: Mutex::new(None),
                            done: Condvar::new(),
                        });
                        let replaced = slots.insert(key.to_string(), Slot::Dialing(mine.clone()));
                        (Ok(mine), replaced)
                    }
                }
            };
            // 占着位置的是照旧设置连着的（名单刚改，还没来得及收）：断开它
            if let Some(Slot::Up(link, _)) = replaced {
                link.retire(Down::Changed);
            }
            let theirs = match mine {
                Ok(mine) => {
                    // 出去的时候一定交代结果：等着的不会一直等
                    let mut pending = Pending {
                        pool,
                        key,
                        dialing: &mine,
                        abort: front.abort,
                        result: None,
                    };
                    let dialed = self.dial(key, front, local);
                    pending.result = Some(match &dialed {
                        Ok(link) => Ok(link.clone()),
                        Err(err) => Err(ApiError::from_anyhow(err)),
                    });
                    drop(pending);
                    return dialed.map(|link| (link, true));
                }
                Err(theirs) => theirs,
            };
            match theirs.wait(front.abort) {
                Some(Ok(link)) if theirs.way == *way => return Ok((link, true)),
                // 照别的设置拨的（名单刚改过）：不用它的，回头再看
                Some(Ok(_)) => {}
                // 发起的走了，或者它不许问人而我可以、它不启动被关闭了的而我要启动：自己拨
                Some(Err(failed))
                    if failed.aborted
                        || (theirs.quiet && !front.quiet)
                        || (front.start && failed.error.is_closed()) => {}
                Some(Err(failed)) => return Err(failed.error.into()),
                // 自己被取消了
                None => {}
            }
        }
    }

    /// `link` 还占着 `key` 的位置就让出来。
    fn drop_link(&self, key: &str, link: &Arc<Link>) {
        let mut slots = self.slots.locked();
        if matches!(slots.get(key), Some(Slot::Up(current, _)) if Arc::ptr_eq(current, link)) {
            slots.remove(key);
        }
    }

    /// 拨号：登录、必要时安装、启动、握手。
    fn dial(&self, key: &str, front: &Front, local: &Local) -> Result<Arc<Link>> {
        if front.attach {
            let plan = self.plan(key, front, local, (None, false))?;
            return Ok(Link::start(self.establish_running(&plan, front)?));
        }
        let kit = Kit::pick(front.bundle, (&local.build, &local.exe))?;
        let ready = match key.rsplit_once('>') {
            None => {
                let plan = self.plan(key, front, local, (None, false))?;
                self.retry_plain(&plan, front, |plain| {
                    self.establish(&plan, &kit, front, plain)
                })?
            }
            // 登录归转接的那台管；它知道的口令答不上（要第二步验证）时同直连，不用它再拨一次
            Some(relay) => {
                let plan = self.relayed(key, relay, front, local)?;
                self.retry_plain(&plan, front, |plain| {
                    self.establish(&plan, &kit, front, plain)
                })?
            }
        };
        let logon = self.logon_password(key, local, &ready);
        let link = Link::start(ready);
        // Windows 主机：用保存着的 SSH 密码设置它的 Windows 密码（主机无人登录时常驻进程用，见
        // kuaid 的 `logon`）。不耽误连接，结果不报给人
        if let Some(password) = logon {
            let (link, key) = (link.clone(), key.to_string());
            let _ = std::thread::Builder::new()
                .name("kuaid-logon-auto".into())
                .spawn(move || {
                    let ask = json!({ "password": password, "auto": true });
                    if let Err(err) = link.call(m::DAEMON_LOGON, ask) {
                        crate::daemon::log(&format!(
                            "Could not save Windows password automatically for {key}: {err:#}"
                        ));
                    }
                });
        }
        Ok(link)
    }

    /// 连上的是 Windows 主机（这台电脑名单里的，不是谁名下的）、用保存着的密码登录、那一版 kuaid 认得
    /// `daemon.logon`：返回这个密码。只是这次输入、没保存的不用。
    fn logon_password(&self, key: &str, local: &Local, ready: &Ready) -> Option<String> {
        let windows = !key.contains('>') && self.windows.locked().contains(key);
        let capable = (ready.capabilities.iter()).any(|name| name == CAP_LOGON);
        let server = local
            .store
            .server(key)
            .filter(|server| server.password_auth)?;
        (windows && capable)
            .then(|| self.secrets.get(server))
            .flatten()
            // 引用不是密码
            .filter(|secret| SecretRef::read(secret).is_none())
    }

    /// 连 `via`（链路的键）名下的主机 `server`（`key` 是两段合起来）怎么走：先接通 `via`，问它名单
    /// 里这台叫什么、经哪几台跳板机（进度、报错里用）。`via` 接不通、它的名单里没有这台或停用着是 Err。
    fn relayed<'a>(
        &self,
        key: &'a str,
        (via, server): (&str, &str),
        front: &Front,
        local: &'a Local,
    ) -> Result<Plan<'a>> {
        let way = Way::of(&local.store, via)?;
        let mut retried = false;
        let (link, hold, listed) = loop {
            // 接不通的是 `via`，不是要连的这台：细节（卡在登录的哪一步）不带，免得算到这台头上
            let (link, dialed) = self.link((via, &way), front, local).map_err(|err| {
                let ApiError { code, message, .. } = ApiError::from_anyhow(&err);
                ApiError::new(code, message)
            })?;
            let asked = match link.hold() {
                Some(hold) => (link.call(m::STATE_GET, json!({}))).map(|listed| (hold, listed)),
                None => Err(anyhow!(Down::Retired.message())),
            };
            match asked {
                Ok((hold, listed)) => break (link, hold, listed),
                // 拿到的是一条刚断、正在收的旧链路：重新拨一次
                Err(_) if link.is_down() && !dialed && !retried => {
                    retried = true;
                    self.drop_link(via, &link);
                }
                Err(err) => return Err(err),
            }
        };
        let listed: Store =
            serde_json::from_value(listed).context(tr("常驻进程返回的结果格式错误"))?;
        let (target, route) = routed(&listed, server)?;
        let mut watch = watch(front, &local.store, target, &route);
        // 不经 ssh 的：它那边的插件说是什么系统、要不要一直连着
        let mut os = None;
        if target.reach.is_some() {
            let told = reach::ask(&link, front, (via, server))?;
            watch.keep = told.keep;
            os = reach::told_os(&told);
        }
        Ok(Plan {
            key,
            watch,
            hop: Hop::Relay {
                link,
                server: server.to_string(),
                via: via.to_string(),
                _hold: hold,
            },
            local,
            given: None,
            no_saved: false,
            relay_keyed: AtomicBool::new(false),
            os,
        })
    }

    /// 测试连接：照 `server` 的设置登录一次，问主机是什么系统、有没有 git、连接时要用的那一版 kuaid
    /// 装了没有。另起一个 ssh，不占链路的位置；不装、不启动 kuaid；名单不动。`server` 可以是还没存
    /// 的，也可以是名单里哪一台改了没存的（它自己停用着也照试）；跳板机照 `local` 的名单。
    /// `given`：填了、还没存的密码或口令；`no_saved`：它知道的不用，没有 `given` 就问。
    pub fn test(
        &self,
        front: &Front,
        local: &Local,
        server: &Server,
        (given, no_saved): (Option<&str>, bool),
    ) -> Result<HostTested> {
        let bad = |err: anyhow::Error| ApiError::new(ErrorCode::BadRequest, format!("{err:#}"));
        let server = Server {
            disabled: false,
            ..server.checked().map_err(bad)?
        };
        let id = server.id.clone();
        // 照「名单里换上这一台」的样子连
        let mut store = local.store.clone();
        match store.servers.iter_mut().find(|listed| listed.id == id) {
            Some(listed) => *listed = server,
            None => store.servers.push(server),
        }
        let (_, route) = store.route(&id).map_err(bad)?;
        if let Some(jump) = route.iter().find(|jump| jump.disabled) {
            bail!(ApiError::new(
                ErrorCode::Conflict,
                tf!("跳板机 {name} 已停用", name = jump.name)
            ));
        }
        let local = Local {
            store,
            build: local.build.clone(),
            exe: local.exe.clone(),
        };
        let plan = self.plan(&id, front, &local, (given, no_saved))?;
        let kit = Kit::pick(front.bundle, (&local.build, &local.exe))?;
        self.retry_plain(&plan, front, |plain| self.probe(&plan, &kit, front, plain))
    }

    /// 做一件要登录的事（`run`，参数是 `plain`：用密钥登录的那几台不自动回答知道的口令）。
    ///
    /// 知道的私钥口令只在只用公钥认证的那次 ssh 里自动回答（见 `login::command`）：主机在键盘交互
    /// 认证里也能问一句像解私钥的话，8.3 以前的 OpenSSH 分不出是谁在问。只用公钥登录不上（主机还要
    /// 键盘交互的第二步，比如动态口令）时，不带知道的口令再来一次：ssh 问的每一句都交给前端。
    /// 不许问人的不再来。经转接的，口令是转接的那台知道的：它说用了、被拒绝了才再来。
    fn retry_plain<T>(
        &self,
        plan: &Plan,
        front: &Front,
        run: impl Fn(bool) -> Result<T>,
    ) -> Result<T> {
        let first = run(false);
        let keyed = match &plan.hop {
            Hop::Relay { .. } => plan.relay_keyed.load(Ordering::Acquire),
            Hop::Ssh { .. } | Hop::Reach(_) => (plan.nodes())
                .any(|node| !node.password_auth && plan.secret(self, &node.id).is_some()),
        };
        // 口令没取到的不算：再来一次就成了请他手工输入
        let denied = matches!(&first, Err(err) if DialFailure::of(err)
            .is_some_and(|failure| failure.denied && !failure.unfetched));
        match denied && keyed && !front.quiet {
            true => run(true),
            false => first,
        }
    }

    /// 登录上去问一遍主机的情况（见 [`Self::test`]）。
    fn probe(&self, plan: &Plan, kit: &Kit, front: &Front, plain: bool) -> Result<HostTested> {
        // 和连接时一样：先按 Linux 的写法问（已经知道是 Windows 的先按 Windows），跑不了再换另一种
        let mut windows = self.windows_first(plan);
        let (mut tried_sh, mut tried_cmd) = (false, false);
        let mut refused: Option<String> = None;
        // sh 那一遍问出来是 Windows（Git Bash、MSYS）时的结果：cmd 的写法跑不了就用它
        let mut by_sh: Option<HostTested> = None;
        loop {
            let script = match windows {
                true => boot::windows_probe_script(Some(&kit.build)),
                false => boot::probe_script(Some(&kit.build)),
            };
            let started = self.session(plan, front, (&script, false), plain, |pipes| {
                start::start(pipes, true, &plan.watch)
            })?;
            match started {
                Started::Missing {
                    os,
                    arch,
                    installed,
                    entry,
                    git,
                    ..
                } => {
                    let kind = boot::server_os(&os);
                    // 装不了的系统只报系统那一项
                    let packed = kind.is_none_or(|kind| kit.supports(kind, &arch));
                    let mut tested = HostTested {
                        os: kind.map_or(os, |kind| kind.label().to_string()),
                        arch_supported: packed,
                        arch,
                        supported: kind.is_some(),
                        // 没有给这种主机装的安装包：连接时经固定入口用它已有的那一版（见
                        // `establish`），有入口就算装了。那一版够不够新要到连接时握手才知道
                        kuaid: match (packed, installed, entry) {
                            (false, Some(false), Some(true)) => Some(true),
                            _ => installed,
                        },
                        git,
                    };
                    // Windows 主机上 ssh 进的是 sh：sh 的脚本按 $HOME 找不带 .exe 的 kuaid，和连接时
                    // （cmd 的写法，%USERPROFILE% 下的 kuaid.exe）查的不是一个，按 Windows 的写法再问
                    if kind == Some(Os::Windows) && !windows && !tried_cmd {
                        tried_sh = true;
                        windows = true;
                        tested.kuaid = None;
                        by_sh = Some(tested);
                        continue;
                    }
                    // cmd 那一遍没问出 git 的版本：用 sh 那一遍的
                    if tested.git.is_none()
                        && let Some(sh) = &by_sh
                    {
                        tested.git = sh.git.clone();
                    }
                    let mut known = self.windows.locked();
                    match windows {
                        true => known.insert(plan.key.to_string()),
                        false => known.remove(plan.key),
                    };
                    return Ok(tested);
                }
                Started::Refused(message) => {
                    match windows {
                        true => tried_cmd = true,
                        false => tried_sh = true,
                    }
                    if let Some(tested) = by_sh.take() {
                        return Ok(tested);
                    }
                    let first = refused.get_or_insert(message).clone();
                    if (tried_sh && tried_cmd) || plan.os.is_some() {
                        bail!("{first}");
                    }
                    windows = !windows;
                }
                // 这两条脚本不启动 kuaid，不会走到握手
                Started::Ready(_) | Started::Silent { .. } | Started::Rejected(_) => {
                    bail!(tr("连接失败"))
                }
            }
        }
    }

    /// 连上去、握手。主机上没有这一版的 kuaid 就先装（装的时候告诉前端一声）；没有给这种主机装的
    /// 安装包（前端没随带、主机又和这台电脑不是一种平台），就用主机上已有的那一版，它得有 `hosts`
    /// 这项功能。`plain`：用密钥登录的那几台不自动回答存着的口令。
    fn establish(&self, plan: &Plan, kit: &Kit, front: &Front, plain: bool) -> Result<Ready> {
        let mut installed = false;
        // 主机是 Linux 还是 Windows 事先不知道：先按 Linux 的写法问（上次是 Windows 的先按 Windows），
        // 主机跑不了这种写法再换另一种。两种都不行，报头一次的错
        let mut windows = self.windows_first(plan);
        let (mut tried_sh, mut tried_cmd) = (false, false);
        let mut refused: Option<String> = None;
        // 没有给这种主机装的安装包（里面是那句报错）：改经主机上的固定入口，用它已有的那一版。入口
        // 也没有、那一版太旧，就报这一句
        let mut unpacked: Option<anyhow::Error> = None;
        loop {
            let script = match (windows, unpacked.is_some()) {
                (true, false) => boot::windows_bootstrap_script(&kit.build),
                (false, false) => boot::bootstrap_script(&kit.build),
                (true, true) => boot::windows_entry_script(),
                (false, true) => boot::entry_script(),
            };
            let script = match front.start {
                true => boot::starting(&script),
                false => script,
            };
            // 启动 kuaid 的这一次才转发 ssh-agent（经转接的由转接的那台照它的名单定）
            let agent = matches!(&plan.hop, Hop::Ssh { target, .. } if target.forward_agent);
            let started = self.session(plan, front, (&script, agent), plain, |pipes| {
                start::start(pipes, true, &plan.watch)
            })?;
            match started {
                Started::Ready(ready) => {
                    // 已有的那一版得分得出虚拟连接（`scope`），不然这条链路上开不了
                    let capable = (ready.capabilities.iter()).any(|name| name == CAP_HOSTS);
                    if let Some(err) = unpacked.take_if(|_| !capable) {
                        ready.ctl.kill();
                        let _ = ready.ctl.wait();
                        return Err(err);
                    }
                    let mut known = self.windows.locked();
                    match windows {
                        true => known.insert(plan.key.to_string()),
                        false => known.remove(plan.key),
                    };
                    return Ok(ready);
                }
                Started::Refused(message) => {
                    match windows {
                        true => tried_cmd = true,
                        false => tried_sh = true,
                    }
                    let first = refused.get_or_insert(message).clone();
                    if (tried_sh && tried_cmd) || plan.os.is_some() {
                        bail!("{first}");
                    }
                    windows = !windows;
                }
                Started::Missing { os, arch, gzip, .. } => {
                    if installed {
                        bail!(tr("上传 kuaid 后仍无法启动"));
                    }
                    if let Some(err) = unpacked.take() {
                        return Err(err);
                    }
                    // 问对了写法（Windows 上经 sh 问出来的下面先换写法再问）、又没有给它装的
                    let kind =
                        boot::server_os(&os).filter(|kind| (*kind == Os::Windows) == windows);
                    if let Some(kind) = kind.filter(|kind| !kit.supports(*kind, &arch)) {
                        let lacking = kit.files(kind, &arch).err();
                        let lacking =
                            lacking.unwrap_or_else(|| anyhow!(tr("未找到本机可用的 kuaid")));
                        unpacked = Some(lacking);
                        continue;
                    }
                    let (script, data) = match boot::server_os(&os) {
                        Some(Os::Linux) => {
                            let files = kit.files(Os::Linux, &arch)?;
                            let binary = files.into_iter().next().map(|(_, bytes)| bytes);
                            let binary = binary.context(tr("未找到本机可用的 kuaid"))?;
                            let data = match gzip {
                                true => boot::gzip(&binary),
                                false => binary,
                            };
                            (boot::install_script(&kit.build, data.len(), gzip), data)
                        }
                        Some(Os::Windows) if windows => {
                            let files = kit.files(Os::Windows, &arch)?;
                            let files: Vec<(&str, Vec<u8>)> = (files.iter())
                                .map(|(name, bytes)| (name.as_str(), bytes.clone()))
                                .collect();
                            (
                                boot::windows_install_script(&kit.build),
                                boot::gzip(&boot::tar_files(&files)),
                            )
                        }
                        // Windows 上 PATH 里有 Git 带的 sh，头一种写法跑得了：按 Windows 的写法再问一次
                        Some(Os::Windows) => {
                            windows = true;
                            continue;
                        }
                        None => bail!("{}", tf!("不支持 {os}，仅支持 Linux 和 Windows 主机", os)),
                    };
                    (front.progress)(HostEvent {
                        installing: true,
                        ..Default::default()
                    });
                    self.session(plan, front, (&script, false), plain, |pipes| {
                        upload(pipes, data)
                    })?;
                    installed = true;
                }
                failed @ (Started::Silent { .. } | Started::Rejected(_)) => {
                    return Err(failed.failure().unwrap_or_else(|| anyhow!(tr("连接失败"))));
                }
            }
        }
    }

    /// 连上去、握手，主机上的 kuaid 得已经在跑（见 [`Self::attach`]）。连不上的原因是一句短的，
    /// 直接给人看。
    fn establish_running(&self, plan: &Plan, front: &Front) -> Result<Ready> {
        let mut windows = self.windows_first(plan);
        let mut refused: Option<String> = None;
        loop {
            let script = match windows {
                true => boot::windows_attach_script(),
                false => boot::attach_script(),
            };
            let started = self.session(plan, front, (&script, false), false, |pipes| {
                start::start(pipes, true, &plan.watch)
            })?;
            match started {
                Started::Ready(ready) => {
                    let mut known = self.windows.locked();
                    match windows {
                        true => known.insert(plan.key.to_string()),
                        false => known.remove(plan.key),
                    };
                    return Ok(ready);
                }
                // 两种写法各试一次，见 `establish`
                Started::Refused(message) if plan.os.is_some() => bail!("{message}"),
                Started::Refused(message) => match refused.take() {
                    Some(first) => bail!("{first}"),
                    None => {
                        refused = Some(message);
                        windows = !windows;
                    }
                },
                Started::Missing { os, .. } => {
                    if boot::server_os(&os) == Some(Os::Windows) && !windows {
                        windows = true;
                        continue;
                    }
                    bail!(ApiError::new(ErrorCode::NotFound, tr("尚未安装 Kuai")));
                }
                Started::Silent {
                    timed_out: true, ..
                } => bail!(tr("常驻进程无响应")),
                // 不认 `--attach` 的旧版
                Started::Silent { .. } => {
                    bail!(ApiError::new(
                        ErrorCode::Unsupported,
                        tr("此主机的常驻进程版本过旧，请更新")
                    ))
                }
                // 没在跑，由 `--attach` 说的（见 `bridge::attach`）：那边不知道这边的语言，自己写
                Started::Rejected(err) if err.code == ErrorCode::NotFound => {
                    bail!(ApiError::new(err.code, tr("常驻进程未运行")))
                }
                Started::Rejected(err) => bail!(err),
            }
        }
    }

    /// 在主机上执行 `script`，管子交给 `body`：这台电脑起一个 ssh（`agent`：这次转不转发 ssh-agent），
    /// 或者插件给的命令，或者请转接的那台起（见 [`Hop`]）。这台电脑起的，登录上了就把这次输入的密码、口令记下（同一次
    /// 连接里后面的 ssh、之后重连不用再问），被拒绝的把自动回答过的那个丢掉；转接的那台自己记。
    fn session<T>(
        &self,
        plan: &Plan,
        front: &Front,
        (script, agent): (&str, bool),
        plain: bool,
        body: impl FnOnce(Pipes) -> Result<T>,
    ) -> Result<T> {
        let mut relay_keyed = None;
        let (pipes, tags) = match &plan.hop {
            Hop::Ssh { target, route } => {
                let target = Node {
                    forward_agent: agent,
                    ..target.clone()
                };
                let (cmd, tags) = self.login(plan, front, (&target, route), script, plain);
                (self.runner.spawn(cmd)?, Some(tags))
            }
            Hop::Relay {
                link, server, via, ..
            } => {
                let asker = front.relay_asker(via);
                let (pipes, keyed) = link.relay((server, script), (front.quiet, plain), asker)?;
                relay_keyed = Some(keyed);
                (pipes, None)
            }
            Hop::Reach(reached) => (self.runner.spawn(reach::command(reached, script))?, None),
        };
        front.abort.watch(&pipes.ctl);
        let result = body(pipes);
        front.abort.clear();
        if let Some(keyed) = relay_keyed
            && result.is_err()
            && keyed.load(Ordering::Acquire)
        {
            plan.relay_keyed.store(true, Ordering::Release);
        }
        if let Some(tags) = &tags {
            self.learn(plan, tags, result.as_ref().err().map(DialFailure::of));
        }
        if front.abort.fired() && result.is_err() {
            bail!(ApiError::new(ErrorCode::Cancelled, tr("已取消")));
        }
        result
    }

    /// 登录 `target`（经 `route`）、在上面执行 `script` 的 ssh 命令，和它的 askpass 标记。`plain`：用
    /// 密钥登录的那几台不自动回答知道的口令。
    fn login(
        &self,
        plan: &Plan,
        front: &Front,
        (target, route): (&Node, &[Node]),
        script: &str,
        plain: bool,
    ) -> (Command, Tags) {
        let secret_of = |id: &str| -> Option<String> {
            let keyed = (plan.nodes()).any(|node| node.id == id && !node.password_auth);
            plan.secret(self, id).filter(|_| !(plain && keyed))
        };
        let asker = Asker {
            conn: front.conn,
            request: front.request,
            env: &front.env,
            helper: &plan.local.exe,
            quiet: front.quiet,
        };
        let askpass_env = self.runner.askpass_env();
        let (cmd, tags) = login::command((target, route), &secret_of, &asker, &askpass_env, script);
        (cmd, Tags(tags))
    }

    /// 带着标记 `tags` 的那个 ssh 登录得怎么样，照着记。`failure`：没出错是 None；出了错、不在登录
    /// 阶段的（登录上了）是 Some(None)。
    fn learn(&self, plan: &Plan, tags: &Tags, failure: Option<Option<DialFailure>>) {
        match failure {
            // 登录上了（之后装不上、起不来是另一回事）
            None | Some(None) => self.remember(&plan.local.store, &tags.0),
            // 带来的那个不是记着的
            Some(Some(failure)) if failure.denied => {
                self.distrust(&tags.0, |host| plan.given.is_some() && plan.targets(host));
            }
            Some(Some(_)) => {}
        }
    }

    /// 带着标记 `tags` 的那个 ssh 登录上了：前端这次输入的密码、口令记下（照名单 `store` 里各台
    /// 现在的登录方式）。
    pub fn remember(&self, store: &Store, tags: &[String]) {
        let mut typed = self.typed.locked();
        for (host, secret) in answers::learned(tags) {
            if let Some(server) = store.server(&host) {
                let binding = secrets::binding_of(server);
                typed.insert(host, Typed { binding, secret });
            }
        }
    }

    /// 带着标记 `tags` 的那个 ssh 登录被拒绝：自动回答过的那几台，输入过的不留（`keep` 说留的除外）。
    pub fn distrust(&self, tags: &[String], keep: impl Fn(&str) -> bool) {
        let mut typed = self.typed.locked();
        for host in answers::used(tags) {
            if !keep(&host) {
                typed.remove(&host);
            }
        }
    }

    /// 起一条 ssh 命令、接上它的管子（转接别的电脑要连的主机时用；测试时不经 ssh）。
    pub fn spawn(&self, cmd: Command) -> Result<Pipes> {
        self.runner.spawn(cmd)
    }

    /// 密码转发要的环境变量（见 [`Runner::askpass_env`]）。
    pub fn askpass_env(&self) -> Vec<(String, String)> {
        self.runner.askpass_env()
    }
}

/// 一次 ssh 的 askpass 标记：丢掉时撤掉登记。
pub(crate) struct Tags(pub(crate) Vec<String>);

impl Drop for Tags {
    fn drop(&mut self) {
        for tag in &self.0 {
            answers::forget(tag);
        }
    }
}

/// 正在拨的那一次的收尾：把结果交代给等着的，位置换成拨好的链路（没拨成就让出来）。
struct Pending<'a> {
    pool: &'a Mutex<HashMap<String, Slot>>,
    key: &'a str,
    dialing: &'a Arc<Dialing>,
    abort: &'a Abort,
    /// 没填就是半路出了意外（线程崩了）
    result: Option<Result<Arc<Link>, ApiError>>,
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        let result = self
            .result
            .take()
            .unwrap_or_else(|| Err(ApiError::new(ErrorCode::Internal, tr("连接失败"))));
        let mut slots = self.pool.locked();
        let mine = matches!(slots.get(self.key), Some(Slot::Dialing(current)) if Arc::ptr_eq(current, self.dialing));
        match (&result, mine) {
            (Ok(link), true) => {
                let up = Slot::Up(link.clone(), self.dialing.way.clone());
                slots.insert(self.key.to_string(), up);
            }
            (Err(_), true) => {
                slots.remove(self.key);
            }
            // 位置已经不是这一次的了（要退出、升级，或者名单改了）：拨好的也不留
            (Ok(link), false) => link.retire(match self.dialing.outdated.load(Ordering::Acquire) {
                true => Down::Changed,
                false => Down::Retired,
            }),
            (Err(_), false) => {}
        }
        drop(slots);
        let outcome = result.map_err(|error| Failed {
            error,
            aborted: self.abort.fired(),
        });
        *self.dialing.outcome.locked() = Some(outcome);
        self.dialing.done.notify_all();
    }
}

impl Dialing {
    /// 等这一次拨完。自己被取消了（`abort`）返回 None。
    fn wait(&self, abort: &Abort) -> Option<Result<Arc<Link>, Failed>> {
        let mut outcome = self.outcome.locked();
        loop {
            if let Some(outcome) = outcome.as_ref() {
                return Some(outcome.clone());
            }
            if abort.fired() {
                return None;
            }
            outcome = (self.done)
                .wait_timeout_locked(outcome, Duration::from_millis(200))
                .0;
        }
    }
}

impl Hosts {
    /// 看一遍：没人用满了 `idle` 的链路收掉，断了的让出位置。
    pub(crate) fn sweep(&self, idle: Duration) {
        for pool in self.pools() {
            pool.locked().retain(|_, slot| match slot {
                Slot::Up(link, _) => !link.retire_if_idle(idle),
                Slot::Dialing(_) => true,
            });
        }
    }
}

/// 隔一会儿看一遍（[`Hosts::sweep`]）。
fn sweep(hosts: Weak<Hosts>) {
    loop {
        std::thread::sleep(SWEEP);
        let Some(hosts) = hosts.upgrade() else {
            return;
        };
        hosts.sweep(IDLE);
    }
}

/// 经 ssh 的标准输入把 kuaid 传上去，由主机上的安装脚本收（见 [`boot::install_script`]、
/// [`boot::windows_install_script`]）：先写临时文件再改名，免得留下半个文件；装好以后删掉 `~/.kuai/`
/// 下别的版本的目录，只留刚装的和常驻进程正在用的那一版。`data` 是喂给脚本标准输入的内容。
fn upload(pipes: Pipes, data: Vec<u8>) -> Result<()> {
    upload_within(pipes, data, UPLOAD_STALL)
}

/// 同 [`upload`]：`stall` 这么久没有进展就结束、报超时（见 [`UPLOAD_STALL`]）。
fn upload_within(pipes: Pipes, data: Vec<u8>, stall: Duration) -> Result<()> {
    let Pipes {
        mut stdin,
        mut stdout,
        mut stderr,
        ctl,
    } = pipes;
    // 最近一次有进展的时候：写进去一块、写完了
    let moved = Arc::new(Mutex::new(std::time::Instant::now()));
    let (done, stalled) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    // 写完就关掉标准输入：安装脚本读到结尾才往下走
    let writer = {
        let moved = moved.clone();
        std::thread::spawn(move || {
            let mut written = Ok(());
            for chunk in data.chunks(64 * 1024) {
                written = stdin.write_all(chunk);
                if written.is_err() {
                    break;
                }
                *moved.locked() = std::time::Instant::now();
            }
            let written = written.and_then(|()| stdin.flush());
            drop(stdin);
            *moved.locked() = std::time::Instant::now();
            written
        })
    };
    let watchdog = {
        let (done, stalled, ctl) = (done.clone(), stalled.clone(), ctl.clone());
        std::thread::spawn(move || {
            while !done.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(100).min(stall));
                if moved.locked().elapsed() > stall && !done.load(Ordering::Acquire) {
                    stalled.store(true, Ordering::Release);
                    ctl.kill();
                    return;
                }
            }
        })
    };
    let drain = std::thread::spawn(move || std::io::copy(&mut stdout, &mut std::io::sink()));
    let mut errors = Vec::new();
    let _ = stderr.read_to_end(&mut errors);
    let _ = drain.join();
    let code = ctl.wait();
    done.store(true, Ordering::Release);
    let _ = watchdog.join();
    if stalled.load(Ordering::Acquire) {
        bail!(tr("上传 kuaid 超时"));
    }
    let written = writer.join();
    if code == Some(boot::INSTALL_INCOMPLETE) {
        bail!(tr("上传 kuaid 时连接中断"));
    }
    if code != Some(0) {
        bail!(
            "{}",
            tf!(
                "上传 kuaid 失败：{stderr}",
                stderr = String::from_utf8_lossy(&errors).trim()
            )
        );
    }
    if !matches!(written, Ok(Ok(()))) {
        bail!(tr("上传 kuaid 时连接中断"));
    }
    Ok(())
}

#[cfg(test)]
mod upload_tests {
    use super::*;

    /// 卡住的 ssh：写不进去、不出声、不退出，直到被结束。
    #[derive(Default)]
    struct Stuck {
        killed: Mutex<bool>,
        changed: Condvar,
    }

    impl Stuck {
        fn block(&self) {
            let mut killed = self.killed.locked();
            while !*killed {
                killed = self.changed.wait_locked(killed);
            }
        }
    }

    impl Ctl for Stuck {
        fn kill(&self) {
            *self.killed.locked() = true;
            self.changed.notify_all();
        }

        fn wait(&self) -> Option<i32> {
            self.block();
            None
        }
    }

    struct Blocked(Arc<Stuck>);

    impl Write for Blocked {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            self.0.block();
            Err(std::io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Read for Blocked {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            self.0.block();
            Ok(0)
        }
    }

    #[test]
    fn 上传卡住_到时结束_ssh_并报超时() {
        let stuck = Arc::new(Stuck::default());
        let pipes = Pipes {
            stdin: Box::new(Blocked(stuck.clone())),
            stdout: Box::new(Blocked(stuck.clone())),
            stderr: Box::new(Blocked(stuck.clone())),
            ctl: stuck.clone(),
        };
        let started = std::time::Instant::now();
        let err = upload_within(pipes, vec![0; 10], Duration::from_millis(300)).unwrap_err();
        assert_eq!(err.to_string(), "上传 kuaid 超时");
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(*stuck.killed.locked());
    }
}
