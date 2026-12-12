//! 这台电脑上存着的 SSH 主机的密码、私钥口令，按主机 id 存。本机的 Kuai、命令行都经常驻进程存、取、删，
//! 只有这一份。
//!
//! Windows 上（测试实例除外）存在凭据管理器里（普通凭据 `kuai:server:<主机 id>`，由系统按登录用户加密），
//! 和名单里的主机（[`crate::secrets`]）是同一套；2.7 以前本机 Kuai 自己存的就是这几条，照用。经 ssh 用
//! 密钥登录进来的会话用不了凭据管理器：存不进去时存进文件，取的时候两处都看。别的系统、测试实例只用
//! 状态文件旁边的文件，只有当前用户能读（Linux 上权限 0600）。
//!
//! 每条记着它对哪种登录作数（[`binding_of`]：套上分组默认值以后的地址，或私钥文件），取的时候对一遍：
//! 主机改了地址、换了分组、分组改了默认用户名或私钥，存着的都不再交出去（[`prune`] 顺手删掉）。

use crate::sync::LockExt as _;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::Result;
use fr_core::secrets::{Entry, Login};
use fr_core::store::{Host, Store};
use serde::{Deserialize, Serialize};

use crate::private;

const FILE: &str = "ssh-secrets.json";

/// 读写排着队做
static LOCK: Mutex<()> = Mutex::new(());

/// 文件里的一条。
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Kept {
    Bound {
        secret: String,
        binding: String,
    },
    /// 2.6 以前存的：没记对哪种登录作数，不用（连接时再问），整理时删掉
    Legacy(String),
}

impl Kept {
    /// 对得上 `binding` 的密码、口令。
    fn for_login(&self, binding: &str) -> Option<&str> {
        match self {
            Kept::Bound {
                secret,
                binding: saved,
            } if saved == binding => Some(secret),
            _ => None,
        }
    }
}

/// 存的、输入的密码或口令对哪种登录作数：密码对地址，私钥口令对私钥文件
/// （[`fr_core::secrets::binding`]）。`host` 是套上分组默认值以后的（[`Store::resolved`]）。
pub fn binding_of(host: &Host) -> String {
    fr_core::secrets::binding(login(host))
}

fn login(host: &Host) -> Login<'_> {
    Login {
        password_auth: host.password_auth,
        destination: &host.destination,
        key_file: (host.identity_file.as_deref()).filter(|_| !host.password_auth),
    }
}

/// 主机 `id` 现在这种登录（不在了是 None）。
pub fn current(store: &Store, id: &str) -> Option<String> {
    store.resolved(id).as_ref().map(binding_of)
}

/// 密码文件在哪：`store` 是状态文件的路径。
pub fn path(store: &Path) -> PathBuf {
    store.with_file_name(FILE)
}

/// 用不用凭据管理器（见上）。
#[cfg(all(windows, not(test)))]
fn credman() -> bool {
    !crate::dirs::isolated()
}

#[cfg(not(all(windows, not(test))))]
fn credman() -> bool {
    false
}

/// 凭据管理器里主机 `id` 那一条；只在 [`credman`] 为真时用。
#[cfg(windows)]
mod cred {
    use fr_core::secrets::{Entry, credman};

    fn target(id: &str) -> String {
        format!("kuai:server:{id}")
    }

    pub fn read(id: &str) -> Result<Vec<Entry>, String> {
        credman::read(&target(id))
    }

    pub fn write(id: &str, account: &str, binding: &str, secret: &str) -> Result<(), String> {
        credman::write(&target(id), account, binding, secret)
    }

    pub fn delete(id: &str) -> Result<(), String> {
        credman::delete(&target(id))
    }
}

#[cfg(not(windows))]
mod cred {
    use fr_core::secrets::Entry;

    pub fn read(_: &str) -> Result<Vec<Entry>, String> {
        Ok(Vec::new())
    }

    pub fn write(_: &str, _: &str, _: &str, _: &str) -> Result<(), String> {
        Err(String::new())
    }

    pub fn delete(_: &str) -> Result<(), String> {
        Ok(())
    }
}

/// 凭据管理器里主机 `host`（套上分组默认值以后的）那一条对得上它现在这种登录的；没有、读不了是 None。
fn cred_usable(host: &Host) -> Option<String> {
    (cred::read(&host.id).ok()?.into_iter())
        .find(|entry: &Entry| fr_core::secrets::usable(entry, login(host)))
        .map(|entry| entry.secret)
}

/// 存着的、对得上各台主机现在这种登录的，按主机 id。没有、读不了是空的。
pub fn load(path: &Path, store: &Store) -> BTreeMap<String, String> {
    let _lock = LOCK.locked();
    let all: BTreeMap<String, Kept> = private::load(path);
    let mut found: BTreeMap<String, String> = (all.into_iter())
        .filter_map(|(id, kept)| {
            let secret = kept.for_login(&current(store, &id)?)?.to_string();
            Some((id, secret))
        })
        .collect();
    if credman() {
        // 凭据管理器里的在前：文件里的是存不进它时留下的
        for host in &store.hosts {
            if let Some(secret) = store.resolved(&host.id).as_ref().and_then(cred_usable) {
                found.insert(host.id.clone(), secret);
            }
        }
    }
    found
}

/// 存着、还作数的是哪几台主机。
pub fn saved(path: &Path, store: &Store) -> Vec<String> {
    load(path, store).into_keys().collect()
}

/// 存下主机 `host` 的密码或口令（对它现在这种登录作数）；`secret` 为 None 是删掉，两处都删。返回现在
/// 存着、还作数的主机。文件读不出来就不改（报错）：照空表写回会冲掉别的主机存着的。
pub fn set(path: &Path, store: &Store, host: &str, secret: Option<&str>) -> Result<Vec<String>> {
    {
        let _lock = LOCK.locked();
        match secret {
            Some(secret) => {
                let resolved = store
                    .resolved(host)
                    .ok_or_else(|| anyhow::anyhow!(fr_core::tf!("未找到主机 {id}", id = host)))?;
                let binding = binding_of(&resolved);
                let stored = credman()
                    && match cred::write(host, &resolved.destination, &binding, secret) {
                        Ok(()) => true,
                        Err(err) => {
                            crate::daemon::log(&format!(
                                "SSH 主机 {host} 的密码存不进凭据管理器，存进文件：{err}"
                            ));
                            false
                        }
                    };
                let mut all: BTreeMap<String, Kept> = private::read(path)?;
                let changed = match stored {
                    // 存进了凭据管理器：文件里原来的不留
                    true => all.remove(host).is_some(),
                    false => {
                        // 凭据管理器里原来的那条排在前面：删得掉就删
                        if credman() {
                            let _ = cred::delete(host);
                        }
                        let secret = secret.to_string();
                        all.insert(host.to_string(), Kept::Bound { secret, binding });
                        true
                    }
                };
                if changed {
                    write(path, &all)?;
                }
            }
            None => {
                let mut all: BTreeMap<String, Kept> = private::read(path)?;
                if all.remove(host).is_some() {
                    write(path, &all)?;
                }
                if credman() {
                    cred::delete(host).map_err(|err| anyhow::anyhow!("{err}"))?;
                }
            }
        }
    }
    Ok(saved(path, store))
}

/// 只留还作数的：主机删了的、登录改了（地址、分组、私钥）的、没记对哪种登录作数的，不留。凭据管理器
/// 里和名单里的主机共用一个名字空间，只看登录变了的这几台（`changed`）。返回文件里删掉的是哪几台主机。
pub fn prune(path: &Path, store: &Store, changed: &[String]) -> Vec<String> {
    let _lock = LOCK.locked();
    if credman() {
        for id in changed {
            let usable = store.resolved(id).as_ref().and_then(cred_usable).is_some();
            // 读不了的不动：取的时候反正要对一遍
            let stored = cred::read(id).is_ok_and(|entries| !entries.is_empty());
            if stored
                && !usable
                && let Err(err) = cred::delete(id)
            {
                crate::daemon::log(&format!("删不掉 SSH 主机 {id} 不再作数的密码、口令：{err}"));
            }
        }
    }
    // 读不出来就不动：照空表写回会冲掉存着的
    let Ok(mut all) = private::read::<BTreeMap<String, Kept>>(path) else {
        return Vec::new();
    };
    let mut dropped = Vec::new();
    all.retain(|id, kept| {
        let keep = current(store, id).is_some_and(|now| kept.for_login(&now).is_some());
        if !keep {
            dropped.push(id.clone());
        }
        keep
    });
    if !dropped.is_empty()
        && let Err(err) = write(path, &all)
    {
        crate::daemon::log(&format!("删不掉 SSH 主机不再作数的密码、口令：{err:#}"));
    }
    dropped
}

/// 整份换掉；一条都没有了，文件也不留。
fn write(path: &Path, all: &BTreeMap<String, Kept>) -> Result<()> {
    private::save(path, (!all.is_empty()).then_some(all))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::store::Group;

    fn host(id: &str, destination: &str, group: Option<&str>) -> Host {
        Host {
            id: id.into(),
            name: id.into(),
            destination: destination.into(),
            password_auth: true,
            group: group.map(str::to_string),
            ..Host::default()
        }
    }

    #[test]
    fn 存_删_只留还在的主机() {
        let dir = std::env::temp_dir().join(format!("fr-ssh-secrets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = path(&dir.join("workspaces.json"));
        let store = Store {
            hosts: vec![host("web", "u@web", None), host("db", "u@db", None)],
            ..Store::default()
        };
        assert!(load(&path, &store).is_empty());
        assert_eq!(set(&path, &store, "web", Some("pw")).unwrap(), ["web"]);
        assert_eq!(set(&path, &store, "db", Some("pp")).unwrap(), ["db", "web"]);
        assert_eq!(
            load(&path, &store).get("web").map(String::as_str),
            Some("pw")
        );
        // 不在主机表里的存不了
        assert!(set(&path, &store, "gone", Some("x")).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // 主机删了：密码不留
        let fewer = Store {
            hosts: vec![host("db", "u@db", None)],
            ..Store::default()
        };
        assert_eq!(prune(&path, &fewer, &[]), ["web"]);
        assert_eq!(load(&path, &fewer).keys().collect::<Vec<_>>(), ["db"]);
        // 全删了：文件也不留
        assert!(set(&path, &fewer, "db", None).unwrap().is_empty());
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 改了地址_换了分组_分组改了用户名_存着的都不再交出去() {
        let dir = std::env::temp_dir().join(format!("fr-ssh-secrets-bind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = path(&dir.join("workspaces.json"));
        let group = |user: &str| Group {
            id: "g".into(),
            name: "g".into(),
            user: Some(user.into()),
            ..Group::default()
        };
        let store = Store {
            hosts: vec![host("web", "203.0.113.7", Some("g"))],
            groups: vec![group("deploy")],
            ..Store::default()
        };
        set(&path, &store, "web", Some("pw")).unwrap();
        assert_eq!(saved(&path, &store), ["web"]);
        // 分组的默认用户名改了：实际登录的是另一个账号
        let renamed = Store {
            groups: vec![group("root")],
            ..store.clone()
        };
        assert!(load(&path, &renamed).is_empty());
        assert!(saved(&path, &renamed).is_empty());
        // 改回去又作数（没整理之前）
        assert_eq!(load(&path, &store).len(), 1);
        // 地址改了：整理时删掉
        let moved = Store {
            hosts: vec![host("web", "198.51.100.9", Some("g"))],
            ..store.clone()
        };
        assert!(load(&path, &moved).is_empty());
        assert_eq!(prune(&path, &moved, &[]), ["web"]);
        assert!(load(&path, &store).is_empty());
        // 旧版存的（没记对哪种登录作数）：不用，整理时删掉
        std::fs::write(&path, r#"{"web":"old"}"#).unwrap();
        assert!(load(&path, &store).is_empty());
        assert_eq!(prune(&path, &store, &[]), ["web"]);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 文件坏了_存和清理都不整份写回() {
        let dir = std::env::temp_dir().join(format!("fr-ssh-secrets-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = path(&dir.join("workspaces.json"));
        std::fs::write(&path, "{ 写到一半").unwrap();
        let store = Store {
            hosts: vec![host("web", "u@web", None)],
            ..Store::default()
        };
        assert!(set(&path, &store, "web", Some("pw")).is_err());
        assert!(prune(&path, &Store::default(), &[]).is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ 写到一半");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
