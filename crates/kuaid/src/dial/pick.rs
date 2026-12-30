//! 选地址：名单里的主机有好几个地址（几台主机各自填的、它自己报的网卡地址），连哪个，直连不通时经谁连。
//!
//! 只用于知道是哪台机器、它报过 SSH 主机公钥的（[`Known::of`]）。各个地址错开着一起试，先问主机密钥（不登录），对得上它报的
//! 才用：家里和公司都有 192.168.1.5，靠这个分清。选好以后 ssh 自己再照 Kuai 的 `known_hosts` 严格核对一遍
//! （[`args`]），问的时候冒充得了，登录的时候冒充不了；所以连这些主机不再问「是否信任」。
//!
//! 直连都不通的，经连得上的别的主机：它只搬字节，ssh 还是这台到那台（[`crate::sshx::route::through_command`]）。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::pair::Address;
use fr_core::socket::Socket;
use fr_core::ssh::Target;
use fr_core::ssh_hello;
use fr_core::store::{Server, Store};

use super::link::Link;

/// 直连各个地址一共等多久
const DIRECT: Duration = Duration::from_secs(3);
/// 经一台主机连各个地址一共等多久
const THROUGH: Duration = Duration::from_secs(5);
/// 隔这么久还没通，就接着试下一个地址
const STAGGER: Duration = Duration::from_millis(250);

/// 认得出一台主机：它报的 SSH 主机公钥。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    /// 它在 Kuai 的 `known_hosts` 里的名字
    pub alias: String,
    /// 主机公钥（只有内容，base64）
    keys: Vec<String>,
}

fn alias(machine: &str) -> String {
    format!("kuai-{machine}")
}

/// 公钥的内容（`类型 内容`）。
fn blob(key: &str) -> Option<&str> {
    key.split(' ').nth(1).filter(|blob| !blob.is_empty())
}

impl Known {
    pub fn of(store: &Store, server: &Server) -> Option<Known> {
        let machine = server.machine.as_ref().filter(|_| server.reach.is_none())?;
        let keys = &store.replica.members.get(machine)?.ssh.keys;
        let keys: Vec<String> = keys
            .iter()
            .filter_map(|key| blob(key))
            .map(str::to_string)
            .collect();
        (!keys.is_empty()).then(|| Known {
            alias: alias(machine),
            keys,
        })
    }

    /// 主机公钥是 `keys`（类型和内容）的。
    pub fn by(alias: &str, keys: &[String]) -> Known {
        Known {
            alias: alias.to_string(),
            keys: (keys.iter().filter_map(|key| blob(key)))
                .map(str::to_string)
                .collect(),
        }
    }
}

/// 能试的一个地址。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spot {
    /// 交给 ssh 的目标：填的照原样（`~/.ssh/config` 里的别名也认）
    pub destination: String,
    pub address: Address,
}

impl Spot {
    /// 写全了的目标，不用解析。
    pub fn of(target: &Target) -> Spot {
        Spot {
            destination: target.compose(),
            address: Address {
                host: target.host.clone(),
                port: target.port.parse().unwrap_or(22),
            },
        }
    }
}

/// `server` 的各个地址：填的在前，再是它自己报的；重复的只留前面的。`resolve` 把 ssh 目标换成地址。
pub fn spots(
    store: &Store,
    server: &Server,
    resolve: &dyn Fn(&str) -> Option<Address>,
) -> Vec<Spot> {
    let filled = [&server.destination].into_iter().chain(&server.also);
    let filled = (filled.filter(|one| !one.is_empty())).filter_map(|destination| {
        Some(Spot {
            destination: destination.clone(),
            address: resolve(destination)?,
        })
    });
    let member = (server.machine.as_ref()).and_then(|one| store.replica.members.get(one));
    let said = member.into_iter().flat_map(|member| {
        member.addrs.iter().map(|host| {
            Spot::of(&Target {
                host: host.clone(),
                user: member.user.clone(),
                port: member.ssh.port.to_string(),
            })
        })
    });
    let mut all: Vec<Spot> = Vec::new();
    for spot in filled.chain(said) {
        if Target::well_formed(&spot.destination)
            && !all.iter().any(|one| one.address == spot.address)
        {
            all.push(spot);
        }
    }
    all
}

/// 都没成的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Miss {
    /// 都连不上
    Silent,
    /// 连上了，是别的机器
    Other,
}

/// 选中的地址和它的主机公钥（base64），或者都没成的原因。
type Picked = std::result::Result<(Spot, String), Miss>;

/// 各个地址错开着一起试，先对上 `known` 的用。`ask` 问一个地址的主机密钥（base64），连不上是 None。
fn first(
    spots: &[Spot],
    known: &Known,
    wait: Duration,
    ask: impl Fn(&Address, Duration) -> Option<String> + Send + Sync + 'static,
) -> Picked {
    let deadline = Instant::now() + wait;
    let left = |until: Instant| until.saturating_duration_since(Instant::now());
    let (ask, over) = (Arc::new(ask), Arc::new(AtomicBool::new(false)));
    let (tell, told) = mpsc::channel();
    for (at, spot) in spots.iter().cloned().enumerate() {
        let (ask, over, tell) = (ask.clone(), over.clone(), tell.clone());
        std::thread::spawn(move || {
            std::thread::sleep(STAGGER * at as u32);
            if !over.load(Ordering::Acquire) {
                let key = ask(&spot.address, left(deadline).max(Duration::from_millis(1)));
                let _ = tell.send((spot, key));
            }
        });
    }
    drop(tell);
    let mut miss = Miss::Silent;
    while let Ok((spot, key)) = told.recv_timeout(left(deadline)) {
        match key {
            Some(key) if known.keys.contains(&key) => {
                over.store(true, Ordering::Release);
                return Ok((spot, key));
            }
            Some(_) => miss = Miss::Other,
            None => {}
        }
    }
    over.store(true, Ordering::Release);
    Err(miss)
}

/// 直连哪个地址。会阻塞。
pub fn direct(spots: &[Spot], known: &Known) -> Picked {
    first(spots, known, DIRECT, |address, wait| {
        let mut stream = connect(address, wait)?;
        // 不 `try_clone`：Windows 上刚连上就克隆的，有时还记着「没连上」（见 `pipes::tcp`）
        let mut writer = stream.clone();
        ssh_hello::greeting(&mut stream).ok()?;
        ssh_hello::host_key(&mut stream, &mut writer).ok()?
    })
}

fn connect(address: &Address, wait: Duration) -> Option<Socket> {
    use std::net::{TcpStream, ToSocketAddrs as _};
    let mut addrs = (address.host.as_str(), address.port)
        .to_socket_addrs()
        .ok()?;
    let stream = addrs.find_map(|addr| TcpStream::connect_timeout(&addr, wait).ok())?;
    stream.set_read_timeout(Some(wait)).ok()?;
    Some(Socket::from(stream))
}

/// 经 `link` 那台连哪个地址。会阻塞。
pub fn through(link: &Arc<Link>, spots: &[Spot], known: &Known) -> Picked {
    let link = link.clone();
    first(spots, known, THROUGH, move |address, wait| {
        let to = (address.host.as_str(), address.port);
        let mut pipes = link.net(to, wait.as_millis() as u64, false).ok()?;
        let ctl = pipes.ctl.clone();
        let (tell, told) = mpsc::channel();
        std::thread::spawn(move || {
            let key = ssh_hello::greeting(&mut pipes.stdout)
                .and_then(|()| ssh_hello::host_key(&mut pipes.stdout, &mut pipes.stdin));
            let _ = tell.send(key.ok().flatten());
        });
        let key = told.recv_timeout(wait).ok().flatten();
        ctl.kill();
        key
    })
}

/// 替别的主机转接时：直接连的那台 `node` 连哪个地址；连不上的照名单里填的。会阻塞。
pub fn settle(store: &Store, node: &mut crate::sshx::login::Node) {
    let Some(server) = store.server(&node.id) else {
        return;
    };
    let Some(known) = Known::of(store, server) else {
        return;
    };
    let spots = spots(store, server, &fr_core::pair::resolve);
    node.known = Some(known.alias.clone());
    if let Ok((spot, _)) = direct(&spots, &known) {
        node.destination = spot.destination;
    }
}

// ---- known_hosts ----

static FILE: OnceLock<PathBuf> = OnceLock::new();

/// 常驻进程启动时定下 Kuai 自己的 `known_hosts` 在哪（`store` 是状态文件）。
pub fn init(store: &std::path::Path) {
    let _ = FILE.set(store.with_file_name("known_hosts"));
}

/// 名单里各台报的主机公钥，写成 `known_hosts` 的样子。
fn listing(store: &Store) -> String {
    let mut text = String::new();
    for (machine, member) in &store.replica.members {
        for key in member.ssh.keys.iter().filter(|key| blob(key).is_some()) {
            text.push_str(&format!("{} {key}\n", alias(machine)));
        }
    }
    text
}

/// 把名单 `store` 里的主机公钥写进去；没变的不写。
pub fn write(store: &Store) -> Result<()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    use crate::sync::LockExt as _;
    let Some(path) = FILE.get() else {
        return Ok(());
    };
    let _lock = LOCK.locked();
    let text = listing(store);
    if std::fs::read_to_string(path).is_ok_and(|now| now == text) {
        return Ok(());
    }
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, text)?;
    std::fs::rename(&temp, path)?;
    Ok(())
}

/// 连 `alias` 那台时严格核对主机密钥的 ssh 选项。
pub fn args(alias: &str) -> Vec<String> {
    let path = FILE
        .get()
        .map(|path| path.to_string_lossy().replace('\\', "/"));
    [
        format!("HostKeyAlias={alias}"),
        // 路径里可以有空格
        format!("UserKnownHostsFile=\"{}\"", path.unwrap_or_default()),
        "StrictHostKeyChecking=yes".to_string(),
        "UpdateHostKeys=no".to_string(),
        "CheckHostIP=no".to_string(),
    ]
    .into_iter()
    .flat_map(|option| ["-o".to_string(), option])
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::replica::{Member, SshState};

    const KEY: &str = "ssh-ed25519 AAAAhome";

    fn store(addrs: &[&str], keys: &[&str]) -> (Store, Server) {
        let member = Member {
            user: "dev".into(),
            ssh: SshState {
                on: true,
                port: 2222,
                keys: keys.iter().map(|key| key.to_string()).collect(),
            },
            addrs: addrs.iter().map(|one| one.to_string()).collect(),
            ..Member::default()
        };
        let mut store = Store::default();
        store.replica.members.insert("m1".into(), member);
        let server = Server {
            id: "s1".into(),
            destination: "me@nas".into(),
            also: vec!["me@10.0.0.9".into(), "me@10.0.0.9:22".into()],
            machine: Some("m1".into()),
            ..Default::default()
        };
        (store, server)
    }

    fn address(host: &str, port: u16) -> Address {
        Address {
            host: host.into(),
            port,
        }
    }

    #[test]
    fn 填的地址在前_它自己报的在后_重复的只留一个() {
        let (store, server) = store(&["10.0.0.9", "192.168.1.5"], &[KEY]);
        let resolve = |destination: &str| {
            let target = Target::parse(destination);
            // 别名、解析不了的
            match target.host.as_str() {
                "nas" => Some(address("10.0.0.7", 22)),
                host => Some(address(host, target.port.parse().unwrap_or(22))),
            }
        };
        let list = spots(&store, &server, &resolve);
        let shown: Vec<&str> = list.iter().map(|spot| spot.destination.as_str()).collect();
        let expected = [
            "me@nas",
            "me@10.0.0.9",
            "ssh://dev@10.0.0.9:2222",
            "ssh://dev@192.168.1.5:2222",
        ];
        assert_eq!(shown, expected);
        assert_eq!(list[0].address, address("10.0.0.7", 22));
        // 没报过公钥、不知道是哪台的认不出
        assert!(Known::of(&store, &server).is_some());
        let unknown = Server {
            machine: None,
            ..server.clone()
        };
        assert!(Known::of(&store, &unknown).is_none());
        let (silent, server) = self::store(&["10.0.0.9"], &["坏的"]);
        assert!(Known::of(&silent, &server).is_none());
    }

    #[test]
    fn 主机密钥对得上的才用_先通的不等后面的() {
        let (store, server) = store(&[], &["ssh-ed25519 AAAAhome", "ecdsa-x AAAAother"]);
        let known = Known::of(&store, &server).unwrap();
        let spots: Vec<Spot> = ["work", "dead", "home", "slow"]
            .iter()
            .map(|host| Spot {
                destination: host.to_string(),
                address: address(host, 22),
            })
            .collect();
        let ask = |address: &Address, wait: Duration| match address.host.as_str() {
            "work" => Some("AAAAwork".to_string()),
            "home" => Some("AAAAhome".to_string()),
            "slow" => {
                std::thread::sleep(wait);
                None
            }
            _ => None,
        };
        let started = Instant::now();
        let long = Duration::from_secs(20);
        let (picked, key) = first(&spots, &known, long, ask).unwrap();
        assert_eq!(
            (picked.destination.as_str(), key.as_str()),
            ("home", "AAAAhome")
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        let short = Duration::from_secs(2);
        assert_eq!(first(&spots[..2], &known, short, ask), Err(Miss::Other));
        assert_eq!(first(&spots[1..2], &known, short, ask), Err(Miss::Silent));
        assert_eq!(first(&[], &known, short, ask), Err(Miss::Silent));
    }

    #[test]
    fn 主机公钥写成_known_hosts() {
        let (store, _) = store(&[], &[KEY, "坏的", "ecdsa-sha2-nistp256 AAAAb"]);
        let expected = "kuai-m1 ssh-ed25519 AAAAhome\nkuai-m1 ecdsa-sha2-nistp256 AAAAb\n";
        assert_eq!(listing(&store), expected);
        assert!(args("kuai-m1").contains(&"HostKeyAlias=kuai-m1".to_string()));
    }
}
