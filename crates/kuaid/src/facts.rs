//! 这台自己报的：登录账户、网卡地址、SSH 服务。写在名单里（[`fr_core::replica::Member`]），别的主机照它找这台、认主机密钥。
//!
//! 网卡地址每分钟看一次；SSH 开没开、主机公钥要连本机的 sshd 去问，十分钟一次（每问一次它都记一条日志），换了地址也问。变了等
//! [`SETTLE`] 再看一遍，一样才算：切换网络的当口，地址一会儿一个样。

use std::sync::{Mutex, Weak};
use std::time::{Duration, Instant};

use fr_core::pair;
use fr_core::replica::SshState;

use crate::conn::Shared;
use crate::sync::LockExt as _;

const LOOK: Duration = Duration::from_secs(60);
const ASK: Duration = Duration::from_secs(10 * 60);
const SETTLE: Duration = Duration::from_secs(10);
/// 最多报几个地址
const ADDRS: usize = 8;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    pub user: String,
    pub addrs: Vec<String>,
    pub ssh: SshState,
}

#[derive(Default)]
pub struct Told(Mutex<Facts>);

impl Told {
    pub fn get(&self) -> Facts {
        self.0.locked().clone()
    }

    #[cfg(test)]
    pub fn set(&self, facts: Facts) {
        *self.0.locked() = facts;
    }
}

fn addrs() -> Vec<String> {
    let all = pair::local_addresses().into_iter();
    all.map(|(address, _)| address.host).take(ADDRS).collect()
}

/// 本机的 SSH 服务。关着的不带公钥。
fn ssh() -> SshState {
    let port = pair::local_sshd_port();
    let on = pair::reachable(&format!("127.0.0.1:{port}"));
    SshState {
        on,
        port,
        keys: if on {
            crate::pair::host_keys()
        } else {
            Vec::new()
        },
    }
}

/// 还没看过的（刚启动）现在就看。
pub fn ensure(shared: &Shared) {
    if shared.facts.get().ssh.is_unknown() {
        let now = Facts {
            user: crate::pair::user_name(),
            addrs: addrs(),
            ssh: ssh(),
        };
        *shared.facts.0.locked() = now;
    }
}

/// 常驻进程启动时起一个线程看着。
pub fn start(shared: Weak<Shared>) {
    std::thread::spawn(move || {
        let mut asked: Option<Instant> = None;
        loop {
            let Some(held) = shared.upgrade().map(|shared| shared.facts.get()) else {
                return;
            };
            let first = asked.is_none();
            let mut now = Facts {
                user: crate::pair::user_name(),
                addrs: addrs(),
                ssh: held.ssh.clone(),
            };
            let moved = now.addrs != held.addrs;
            if moved || asked.is_none_or(|at| at.elapsed() >= ASK) {
                now.ssh = ssh();
                asked = Some(Instant::now());
            }
            if now != held {
                if !first && moved {
                    std::thread::sleep(SETTLE);
                    if addrs() != now.addrs {
                        continue;
                    }
                }
                let Some(shared) = shared.upgrade() else {
                    return;
                };
                *shared.facts.0.locked() = now;
                shared.replica.push();
            }
            std::thread::sleep(LOOK);
        }
    });
}
