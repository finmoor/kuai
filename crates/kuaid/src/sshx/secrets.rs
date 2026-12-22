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
//!
//! 同步（见 `crate::replica`）：各条存、删的时间戳记在旁边的 `ssh-secrets-meta.json`（[`Mark`]，删的留
//! 墓碑），交换时连同密码一起给出去（[`export`]），收到的按时间戳合并写回（[`import`]）。整理掉的
//! （主机没了、登录改了）不留墓碑：各台收到同样的改动，各自整理。

use crate::sync::LockExt as _;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::Result;
use fr_core::replica::{self, Merged, Secret, Stamp};
use fr_core::secrets::{Entry, Login};
use fr_core::store::{Host, Store};
use serde::{Deserialize, Serialize};

use crate::private;

const FILE: &str = "ssh-secrets.json";
/// 各条存、删的时间戳
const META: &str = "ssh-secrets-meta.json";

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
    with_login(host, fr_core::secrets::binding)
}

/// 主机这种登录（[`Login`]）：密钥按它在 Kuai 里的 id 认（`key:<id>`），各台主机上一样。
fn with_login<T>(host: &Host, f: impl FnOnce(Login) -> T) -> T {
    let key = (host.key.as_deref())
        .filter(|_| !host.password_auth)
        .map(|id| format!("key:{id}"));
    f(Login {
        password_auth: host.password_auth,
        destination: &host.destination,
        key_file: key.as_deref(),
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
        .find(|entry: &Entry| with_login(host, |login| fr_core::secrets::usable(entry, login)))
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
        let listed = store.found.iter().flat_map(|one| &one.hosts);
        for host in store.hosts.iter().chain(listed) {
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
        let binding = store.resolved(host).as_ref().map(binding_of);
        // 插件列出来的不同步
        if !found(host) {
            mark(path, host, binding.unwrap_or_default(), secret.is_none())?;
        }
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

/// 插件卸载了：它列出来的主机（编号以 `prefix` 开头，凭据管理器里的照 `ids`）存着的都删掉。
pub fn forget_found(path: &Path, prefix: &str, ids: &[String]) -> Result<()> {
    let _lock = LOCK.locked();
    if credman() {
        for id in ids {
            cred::delete(id).map_err(|err| anyhow::anyhow!("{err}"))?;
        }
    }
    let mut all: BTreeMap<String, Kept> = private::read(path)?;
    let before = all.len();
    all.retain(|id, _| !id.starts_with(prefix));
    match all.len() == before {
        true => Ok(()),
        false => write(path, &all),
    }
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
        // 插件列出来的现在不在名单上（还没列、停用了）：留着，卸载时再删
        let keep = match current(store, id) {
            Some(now) => kept.for_login(&now).is_some(),
            None => found(id),
        };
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
    // 时间戳只留还作数的（墓碑留着）：整理掉的各台自己整理，不传墓碑
    let mut marks: BTreeMap<String, Mark> = private::load(&meta_path(path));
    let before = marks.len();
    marks.retain(|key, mark| match key.split_once(':') {
        Some((replica::KEY, id)) => store.key(id).is_some(),
        Some((_, id)) => mark.gone || current(store, id).is_some_and(|now| now == mark.binding),
        None => false,
    });
    if marks.len() != before {
        let _ = private::save(&meta_path(path), (!marks.is_empty()).then_some(&marks));
    }
    dropped
}

/// 是插件列出来的主机的编号（`插件.来源.它自己的`，见 [`fr_core::store::Found`]）。
fn found(id: &str) -> bool {
    id.split('.').count() >= 3
}

/// 一条存、删的时间戳。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Mark {
    at: Stamp,
    /// 对哪种登录作数（存的时候的）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    binding: String,
    /// 删了
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    gone: bool,
}

fn meta_path(path: &Path) -> PathBuf {
    path.with_file_name(META)
}

/// 私钥那一条的绑定：私钥只认它的 id
const KEY_BINDING: &str = "key";

/// 本机发的下一个时间戳：不小于记着的最大的加一。
fn next_stamp(marks: &BTreeMap<String, Mark>, path: &Path) -> Stamp {
    let last = marks.values().map(|mark| mark.at.at).max().unwrap_or(0);
    Stamp {
        at: fr_core::store::now_ms().max(last + 1),
        by: fr_core::store::machine_id(path).unwrap_or_default(),
    }
}

/// 记下主机 `host` 的密码存了（对 `binding` 作数）还是删了（持着 [`LOCK`] 调）。
fn mark(path: &Path, host: &str, binding: String, gone: bool) -> Result<()> {
    let meta = meta_path(path);
    let mut marks: BTreeMap<String, Mark> = private::read(&meta)?;
    let at = next_stamp(&marks, path);
    marks.insert(
        replica::key(replica::HOST, host),
        Mark { at, binding, gone },
    );
    private::save(&meta, Some(&marks))
}

/// 存着的原样读出来（不看现在作不作数）：主机 `id`、对 `binding` 作数的那一条。
fn stored(all: &BTreeMap<String, Kept>, id: &str, binding: &str) -> Option<String> {
    if credman()
        && let Ok(entries) = cred::read(id)
        && let Some(entry) = entries
            .into_iter()
            .find(|entry| entry.binding.as_deref() == Some(binding))
    {
        return Some(entry.secret);
    }
    match all.get(id) {
        Some(Kept::Bound {
            secret,
            binding: saved,
        }) if saved == binding => Some(secret.clone()),
        _ => None,
    }
}

/// 交换用：存着的密码、口令和墓碑，带着时间戳（键是 `h:<主机 id>`）。没记过时间戳的（升级上来的）现在
/// 补上、存下，之后每次给出去的都一样。
pub fn export(path: &Path, store: &Store) -> BTreeMap<String, Secret> {
    let _lock = LOCK.locked();
    export_locked(path, store)
}

fn export_locked(path: &Path, store: &Store) -> BTreeMap<String, Secret> {
    let meta = meta_path(path);
    let Ok(mut marks) = private::read::<BTreeMap<String, Mark>>(&meta) else {
        return BTreeMap::new();
    };
    let all: BTreeMap<String, Kept> = private::load(path);
    let mut added = false;
    // 升级上来的：存着、还作数，但没有时间戳
    for host in &store.hosts {
        let key = replica::key(replica::HOST, &host.id);
        if marks.contains_key(&key) {
            continue;
        }
        let Some(binding) = current(store, &host.id) else {
            continue;
        };
        if stored(&all, &host.id, &binding).is_some() {
            let at = next_stamp(&marks, path);
            marks.insert(
                key,
                Mark {
                    at,
                    binding,
                    gone: false,
                },
            );
            added = true;
        }
    }
    // Kuai 保存的密钥：私钥文件在本机的
    let keys = path.with_file_name(super::vault::FOLDER);
    for item in &store.keys {
        let key = replica::key(replica::KEY, &item.id);
        if !marks.contains_key(&key) && super::vault::read(&keys, &item.id).is_some() {
            let at = next_stamp(&marks, path);
            let binding = KEY_BINDING.to_string();
            marks.insert(
                key,
                Mark {
                    at,
                    binding,
                    gone: false,
                },
            );
            added = true;
        }
    }
    if added {
        let _ = private::save(&meta, Some(&marks));
    }
    (marks.into_iter())
        .filter_map(|(key, mark)| {
            let value = match (mark.gone, key.split_once(':')?) {
                (true, _) => None,
                (false, (replica::KEY, id)) => Some(super::vault::read(&keys, id)?),
                // 读不出来的（凭据管理器一时读不了）这次不给，免得被当成删了
                (false, (_, id)) => Some(stored(&all, id, &mark.binding)?),
            };
            let secret = Secret {
                value,
                binding: mark.binding,
                at: mark.at,
            };
            Some((key, secret))
        })
        .collect()
}

/// 把别的主机给的（`theirs`）按时间戳合并进来：新的存进凭据管理器或文件，删的删掉。`renamed` 是本机
/// 撞了号、改了 id 的主机（旧键、新键），`merged` 是并掉的重复项（见 [`fr_core::replica`]）。`store`
/// 是合并以后的。返回变没变。
pub fn import(
    path: &Path,
    store: &Store,
    theirs: &BTreeMap<String, Secret>,
    renamed: &[(String, String)],
    merged: &BTreeMap<String, Merged>,
) -> Result<bool> {
    let _lock = LOCK.locked();
    let mut mine = export_locked(path, store);
    let mut all: BTreeMap<String, Kept> = private::read(path)?;
    let mut moved = false;
    for (from, to) in renamed {
        if let Some(secret) = mine.remove(from) {
            mine.insert(to.clone(), secret);
            moved = true;
        }
    }
    let before = mine.clone();
    let changed = replica::merge_secrets(&mut mine, theirs, merged) || moved;
    if !changed {
        return Ok(false);
    }
    let mut file_changed = false;
    // 撞了号改 id 的：旧 id 下存的不要了（新键下存一份）
    for (from, _) in renamed {
        if let Some(id) = from.strip_prefix("h:") {
            file_changed |= all.remove(id).is_some();
            if credman() {
                let _ = cred::delete(id);
            }
        }
    }
    let keys = path.with_file_name(super::vault::FOLDER);
    for (key, secret) in &mine {
        if !moved && before.get(key) == Some(secret) {
            continue;
        }
        if let Some(id) = key.strip_prefix("k:") {
            match (&secret.value, store.key(id)) {
                (Some(value), Some(item)) => {
                    if let Err(err) = super::vault::write(&keys, item, value) {
                        crate::daemon::log(&format!("同步：存不下密钥 {id}：{err:#}"));
                    }
                }
                _ => super::vault::remove(&keys, id),
            }
            continue;
        }
        let Some(id) = key.strip_prefix("h:") else {
            continue;
        };
        match &secret.value {
            Some(value) => {
                let account =
                    (store.host(id).map(|host| host.destination.clone())).unwrap_or_default();
                let stored = credman() && cred::write(id, &account, &secret.binding, value).is_ok();
                if stored {
                    file_changed |= all.remove(id).is_some();
                } else {
                    let kept = Kept::Bound {
                        secret: value.clone(),
                        binding: secret.binding.clone(),
                    };
                    all.insert(id.to_string(), kept);
                    file_changed = true;
                }
            }
            None => {
                file_changed |= all.remove(id).is_some();
                if credman() {
                    let _ = cred::delete(id);
                }
            }
        }
    }
    // 并掉的主机的键已经挪走了
    for key in before.keys().filter(|key| !mine.contains_key(*key)) {
        if let Some(id) = key.strip_prefix("h:") {
            file_changed |= all.remove(id).is_some();
            if credman() {
                let _ = cred::delete(id);
            }
        }
    }
    if file_changed {
        write(path, &all)?;
    }
    let marks: BTreeMap<String, Mark> = (mine.into_iter())
        .map(|(key, secret)| {
            let mark = Mark {
                gone: secret.value.is_none(),
                binding: secret.binding,
                at: secret.at,
            };
            (key, mark)
        })
        .collect();
    private::save(&meta_path(path), (!marks.is_empty()).then_some(&marks))?;
    Ok(true)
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
