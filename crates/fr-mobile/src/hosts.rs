//! 手机添加的主机和跳板机，存在 App 的目录里（[`HOSTS_FILE`]）。
//!
//! 调试版可以从文件导入（[`import_debug`]，添加主机做好以前的替身）：把同样格式的 `hosts.json` 和
//! OpenSSH 格式的私钥 `key` 放进 App 的外部目录（`adb push`），启动时搬进 App 自己的目录。

use std::path::Path;

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

use crate::ssh::{Hop, Route, load_key, parse_public_key};

/// 主机和跳板机
pub const HOSTS_FILE: &str = "hosts.json";
/// 调试版用的私钥（OpenSSH 格式）。正式版的密钥在密钥库里，不落文件
pub const KEY_FILE: &str = "key";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub hosts: Vec<HostConfig>,
    /// 跳板机：内网主机连不上时经它连；没设是空的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump: Option<HopConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostConfig {
    /// 手机里的编号
    pub id: String,
    pub name: String,
    #[serde(flatten)]
    pub hop: HopConfig,
    /// 停用的不连
    #[serde(default = "yes")]
    pub enabled: bool,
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

fn yes() -> bool {
    true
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
}

impl Config {
    pub fn route(&self, host: &HostConfig) -> Result<Route> {
        Ok(Route {
            jump: self.jump.as_ref().map(HopConfig::hop).transpose()?,
            target: host.hop.hop()?,
        })
    }

    /// 读 `dir` 里的主机列表；没有文件是空的。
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
    for host in &config.hosts {
        config.route(host)?;
    }
    load_key(&key)?;
    std::fs::create_dir_all(to)?;
    std::fs::copy(&key, to.join(KEY_FILE)).context("搬不了私钥")?;
    config.save(to)?;
    std::fs::remove_file(&hosts)?;
    std::fs::remove_file(&key)?;
    Ok(true)
}
