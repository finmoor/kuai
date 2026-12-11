//! 这台电脑上存着的 SSH 主机的密码、私钥口令。
//!
//! 一个文件，放在状态文件旁边，按主机 id 存；只有当前用户能读（Linux 上权限 0600，Windows 上在用户
//! 自己的配置目录里）。本机的 Kuai 不用它：它的密码存在系统的凭据管理器里，连接时随请求带过来。
//!
//! 每条记着它对哪种登录作数（[`binding_of`]：套上分组默认值以后的地址，或私钥文件），取的时候对一遍：
//! 主机改了地址、换了分组、分组改了默认用户名或私钥，存着的都不再交出去（[`prune`] 顺手删掉）。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::Result;
use fr_core::secrets::Login;
use fr_core::store::{Host, Store};
use serde::{Deserialize, Serialize};

use crate::private;

const FILE: &str = "ssh-secrets.json";

/// 读写文件排着队做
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
    fr_core::secrets::binding(Login {
        password_auth: host.password_auth,
        destination: &host.destination,
        key_file: (host.identity_file.as_deref()).filter(|_| !host.password_auth),
    })
}

/// 主机 `id` 现在这种登录（不在了是 None）。
pub fn current(store: &Store, id: &str) -> Option<String> {
    store.resolved(id).as_ref().map(binding_of)
}

/// 密码文件在哪：`store` 是状态文件的路径。
pub fn path(store: &Path) -> PathBuf {
    store.with_file_name(FILE)
}

/// 存着的、对得上各台主机现在这种登录的，按主机 id。没有文件、读不了是空的。
pub fn load(path: &Path, store: &Store) -> BTreeMap<String, String> {
    let _lock = LOCK.lock().unwrap();
    let all: BTreeMap<String, Kept> = private::load(path);
    (all.into_iter())
        .filter_map(|(id, kept)| {
            let secret = kept.for_login(&current(store, &id)?)?.to_string();
            Some((id, secret))
        })
        .collect()
}

/// 存着、还作数的是哪几台主机。
pub fn saved(path: &Path, store: &Store) -> Vec<String> {
    load(path, store).into_keys().collect()
}

/// 存下主机 `host` 的密码或口令（对它现在这种登录作数）；`secret` 为 None 是删掉。返回现在存着、
/// 还作数的主机。文件读不出来就不改（报错）：照空表写回会冲掉别的主机存着的。
pub fn set(path: &Path, store: &Store, host: &str, secret: Option<&str>) -> Result<Vec<String>> {
    let _lock = LOCK.lock().unwrap();
    let mut all: BTreeMap<String, Kept> = private::read(path)?;
    match secret {
        Some(secret) => {
            let binding = current(store, host)
                .ok_or_else(|| anyhow::anyhow!(fr_core::tf!("未找到主机 {id}", id = host)))?;
            let secret = secret.to_string();
            all.insert(host.to_string(), Kept::Bound { secret, binding });
        }
        None => {
            all.remove(host);
        }
    }
    write(path, &all)?;
    Ok((all.iter())
        .filter(|(id, kept)| current(store, id).is_some_and(|now| kept.for_login(&now).is_some()))
        .map(|(id, _)| id.clone())
        .collect())
}

/// 只留还作数的：主机删了的、登录改了（地址、分组、私钥）的、没记对哪种登录作数的，不留。返回删掉
/// 的是哪几台主机。
pub fn prune(path: &Path, store: &Store) -> Vec<String> {
    let _lock = LOCK.lock().unwrap();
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
        assert_eq!(prune(&path, &fewer), ["web"]);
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
        assert_eq!(prune(&path, &moved), ["web"]);
        assert!(load(&path, &store).is_empty());
        // 旧版存的（没记对哪种登录作数）：不用，整理时删掉
        std::fs::write(&path, r#"{"web":"old"}"#).unwrap();
        assert!(load(&path, &store).is_empty());
        assert_eq!(prune(&path, &store), ["web"]);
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
        assert!(prune(&path, &Store::default()).is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ 写到一半");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
