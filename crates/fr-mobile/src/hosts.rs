//! 手机添加的电脑和跳板机，存在 App 的目录里（[`HOSTS_FILE`]）。手机只登录这一台电脑，别的主机经它
//! 连接，名单跟着电脑（见 [`crate::app`]）。
//!
//! 调试版可以从文件导入（[`import_debug`]，扫码的替身）：把同样格式的 `hosts.json` 和 OpenSSH 格式的
//! 私钥 `key` 放进 App 的外部目录（`adb push`），启动时搬进 App 自己的目录。

use std::path::Path;

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

use crate::ssh::{Hop, Route, load_key, parse_public_key};

/// 电脑和跳板机
pub const HOSTS_FILE: &str = "hosts.json";
/// 调试版用的私钥（OpenSSH 格式）。正式版的密钥在密钥库里，不落文件
pub const KEY_FILE: &str = "key";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    /// 手机登录的电脑；没添加是空的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub: Option<HubConfig>,
    /// 跳板机：手机不在电脑那个网络里时经它连；没设是空的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump: Option<HopConfig>,
    /// 旧版逐台添加的主机：只读出来认旧格式（要在电脑上移除此手机、重新添加），不再写
    #[serde(default, skip_serializing)]
    hosts: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HubConfig {
    pub name: String,
    #[serde(flatten)]
    pub hop: HopConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HopConfig {
    pub address: String,
    #[serde(default = "ssh_port")]
    pub port: u16,
    pub user: String,
    /// 主机公钥（OpenSSH 格式的一行）
    pub host_key: String,
}

fn ssh_port() -> u16 {
    22
}

impl HopConfig {
    pub fn hop(&self) -> Result<Hop> {
        Ok(Hop {
            host: self.address.clone(),
            port: self.port,
            user: self.user.clone(),
            host_key: parse_public_key(&self.host_key)
                .with_context(|| format!("{} 的主机公钥", self.address))?,
        })
    }

    /// 给人看的地址：端口是 22 不写。
    pub fn shown(&self) -> String {
        match self.port {
            22 => self.address.clone(),
            port => format!("{}:{port}", self.address),
        }
    }
}

impl Config {
    /// 怎么连电脑；没添加是 None。
    pub fn route(&self) -> Option<Result<Route>> {
        let hub = self.hub.as_ref()?;
        Some((|| {
            Ok(Route {
                jump: self.jump.as_ref().map(HopConfig::hop).transpose()?,
                target: hub.hop.hop()?,
            })
        })())
    }

    /// 是旧版逐台添加的（没有电脑、有主机）：要重新添加。
    pub fn legacy(&self) -> bool {
        self.hub.is_none() && !self.hosts.is_empty()
    }

    /// 读 `dir` 里的；没有文件是空的。
    pub fn load(dir: &Path) -> Result<Config> {
        let path = dir.join(HOSTS_FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                serde_json::from_str(&text).with_context(|| format!("读不了 {}", path.display()))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(err) => Err(err).with_context(|| format!("读不了 {}", path.display())),
        }
    }

    /// 存到 `dir`：先写临时文件再改名，写到一半断电也不会坏。
    pub fn save(&self, dir: &Path) -> Result<()> {
        write_file(&dir.join(HOSTS_FILE), &serde_json::to_vec_pretty(self)?)
    }
}

/// 先写临时文件再改名。
pub(crate) fn write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).with_context(|| format!("写不了 {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("写不了 {}", path.display()))
}

/// 调试版：`from` 里有 `hosts.json` 和 `key` 就核对后搬进 `to`，返回搬了没有。
pub fn import_debug(from: &Path, to: &Path) -> Result<bool> {
    let (hosts, key) = (from.join(HOSTS_FILE), from.join(KEY_FILE));
    if !hosts.exists() || !key.exists() {
        return Ok(false);
    }
    let config = Config::load(from)?;
    config.route().transpose()?;
    load_key(&key)?;
    std::fs::create_dir_all(to)?;
    std::fs::copy(&key, to.join(KEY_FILE)).context("搬不了私钥")?;
    config.save(to)?;
    std::fs::remove_file(&hosts)?;
    std::fs::remove_file(&key)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::Config;

    #[test]
    fn 旧版逐台添加的认得出_不再写回() {
        let old = r#"{"hosts":[{"id":"a1","name":"dev","address":"10.0.8.21","user":"dev","host_key":"ssh-ed25519 AAAA"}]}"#;
        let config: Config = serde_json::from_str(old).unwrap();
        assert!(config.legacy());
        assert!(config.route().is_none());
        let saved = serde_json::to_string(&config).unwrap();
        assert!(!saved.contains("hosts"), "{saved}");
        let new = r#"{"hub":{"name":"台式机","address":"10.0.8.10","user":"dev","host_key":"ssh-ed25519 AAAA"}}"#;
        let config: Config = serde_json::from_str(new).unwrap();
        assert!(!config.legacy());
        assert_eq!(config.hub.unwrap().hop.port, 22);
    }
}
