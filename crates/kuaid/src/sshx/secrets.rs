//! 这台电脑上存着的 SSH 主机的密码、私钥口令。
//!
//! 一个文件，放在状态文件旁边，按主机 id 存；只有当前用户能读（Linux 上权限 0600，Windows 上在用户
//! 自己的配置目录里）。本机的 Kuai 不用它：它的密码存在系统的凭据管理器里，连接时随请求带过来。

use fr_core::i18n::tr;
use fr_core::tf;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context as _, Result};

const FILE: &str = "ssh-secrets.json";

/// 读写文件排着队做
static LOCK: Mutex<()> = Mutex::new(());

/// 密码文件在哪：`store` 是状态文件的路径。
pub fn path(store: &Path) -> PathBuf {
    store.with_file_name(FILE)
}

/// 存着的全部，按主机 id。没有文件、读不了是空的。
pub fn load(path: &Path) -> BTreeMap<String, String> {
    let _lock = LOCK.lock().unwrap();
    read(path)
}

fn read(path: &Path) -> BTreeMap<String, String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// 存下主机 `host` 的密码或口令；`secret` 为 None 是删掉。返回现在存着密码的主机。
pub fn set(path: &Path, host: &str, secret: Option<&str>) -> Result<Vec<String>> {
    let _lock = LOCK.lock().unwrap();
    let mut all = read(path);
    match secret {
        Some(secret) => all.insert(host.to_string(), secret.to_string()),
        None => all.remove(host),
    };
    write(path, &all)?;
    Ok(all.into_keys().collect())
}

/// 只留 `keep` 说还在的主机的（主机删了，它的密码不留）。
pub fn prune(path: &Path, keep: impl Fn(&str) -> bool) {
    let _lock = LOCK.lock().unwrap();
    let mut all = read(path);
    let before = all.len();
    all.retain(|host, _| keep(host));
    if all.len() != before {
        let _ = write(path, &all);
    }
}

fn write(path: &Path, all: &BTreeMap<String, String>) -> Result<()> {
    if all.is_empty() {
        return match std::fs::remove_file(path) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                Err(err).with_context(|| tf!("无法删除 {path}", path = path.display()))
            }
            _ => Ok(()),
        };
    }
    let dir = path.parent().context(tr("密码文件的路径无效"))?;
    std::fs::create_dir_all(dir).with_context(|| tf!("无法创建 {path}", path = dir.display()))?;
    let temp = path.with_extension("json.tmp");
    let failed = || tf!("无法写入 {path}", path = path.display());
    {
        use std::io::Write as _;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            // 建的时候就只有自己能读，不留先建好再改权限的空档
            options.mode(0o600);
        }
        let _ = std::fs::remove_file(&temp);
        let mut file = options.open(&temp).with_context(failed)?;
        file.write_all(serde_json::to_string(all)?.as_bytes())
            .with_context(failed)?;
    }
    std::fs::rename(&temp, path).with_context(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 存_删_只留还在的主机() {
        let dir = std::env::temp_dir().join(format!("fr-ssh-secrets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = path(&dir.join("workspaces.json"));
        assert!(load(&path).is_empty());
        assert_eq!(set(&path, "web", Some("pw")).unwrap(), ["web"]);
        assert_eq!(set(&path, "db", Some("pp")).unwrap(), ["db", "web"]);
        assert_eq!(load(&path).get("web").map(String::as_str), Some("pw"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // 主机删了：密码不留
        prune(&path, |host| host == "db");
        assert_eq!(load(&path).keys().collect::<Vec<_>>(), ["db"]);
        // 全删了：文件也不留
        assert!(set(&path, "db", None).unwrap().is_empty());
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
