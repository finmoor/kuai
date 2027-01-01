//! 主机信息：系统、CPU、内存、磁盘、网络、显卡、占用最多的进程。`system.watch`（kuaid 量自己这台）和
//! `ssh.load`（经 ssh 量远程页的主机）给的是同一份。
//!
//! 大小是字节，网速是每秒字节，百分比都是占整机的。读不到的不写。

use serde::{Deserialize, Serialize};

/// 用到百分之几算快满了：磁盘、内存、显存到这里换颜色（CPU 不换）。
pub const HIGH: u32 = 90;

/// 快满了没有，见 [`HIGH`]。
pub fn high(percent: u32) -> bool {
    percent >= HIGH
}

/// 用了 `used`、还能用 `free`：用了百分之几，不满百分之一的进上去（同 `df`）。读不到一共多少的是 None。
pub fn percent(used: u64, free: u64) -> Option<u32> {
    let (used, all) = (u128::from(used), u128::from(used) + u128::from(free));
    (all > 0).then(|| (used * 100).div_ceil(all) as u32)
}

/// 一台主机现在的样子，隔几秒一份。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SystemInfo {
    /// 系统的名字：`Ubuntu 24.04.1 LTS`、`Windows 11 Pro`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub os: String,
    /// 内核；Windows 上是版本号
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kernel: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub arch: String,
    /// 主机名
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host: String,
    /// 那台主机的钟：在哪个时区
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<crate::tasks::Clock>,
    /// 开机多少秒了
    #[serde(default, skip_serializing_if = "is_zero")]
    pub uptime: u64,
    #[serde(default)]
    pub cpu: Cpu,
    /// 1、5、15 分钟的平均负载。Windows 上没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load: Option<[f64; 3]>,
    #[serde(default)]
    pub mem: Usage,
    /// 交换空间；Windows 上是分页文件。没有交换的不写
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swap: Option<Usage>,
    /// 各个分区，系统所在的在最前
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disks: Vec<Disk>,
    /// 第一份没有（要两次相减）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub net: Option<Net>,
    /// 有 `nvidia-smi` 才有
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gpus: Vec<Gpu>,
    /// 占 CPU、内存最多的各几个，合成一份，占 CPU 多的在前
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub top: Vec<Process>,
}

impl SystemInfo {
    /// 用得最满的那个分区（左栏、弹窗里的「磁盘」写它）。
    pub fn fullest(&self) -> Option<&Disk> {
        self.disks.iter().max_by_key(|disk| disk.percent())
    }

    /// 占 CPU 最多的 `count` 个进程；第一份还没有占用，是空的。
    pub fn by_cpu(&self, count: usize) -> Vec<&Process> {
        let mut top: Vec<&Process> = self.top.iter().filter(|one| one.cpu.is_some()).collect();
        top.sort_by(|a, b| b.cpu.unwrap_or(0.).total_cmp(&a.cpu.unwrap_or(0.)));
        top.truncate(count);
        top
    }

    /// 占内存最多的 `count` 个进程。
    pub fn by_mem(&self, count: usize) -> Vec<&Process> {
        let mut top: Vec<&Process> = self.top.iter().collect();
        top.sort_by_key(|one| std::cmp::Reverse(one.mem));
        top.truncate(count);
        top
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cpu {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    /// 逻辑核
    #[serde(default)]
    pub cores: u32,
    /// 第一份没有（要两次相减）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<u32>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    #[serde(default)]
    pub used: u64,
    #[serde(default)]
    pub total: u64,
}

impl Usage {
    /// 用了百分之几，见 [`percent`]。
    pub fn percent(&self) -> Option<u32> {
        let used = self.used.min(self.total);
        percent(used, self.total - used)
    }
}

/// 一个分区。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disk {
    /// 挂在哪：`/`、`/home`、`C:`
    pub name: String,
    pub used: u64,
    /// 普通用户还能用的：比 `total - used` 少留给 root 的那部分
    pub free: u64,
    pub total: u64,
}

impl Disk {
    /// 用了百分之几，见 [`percent`]：留给 root 的不算。
    pub fn percent(&self) -> Option<u32> {
        percent(self.used, self.free)
    }
}

/// 各块网卡合起来的网速。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Net {
    pub down: u64,
    pub up: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gpu {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<u32>,
    /// 显存
    #[serde(default)]
    pub used: u64,
    #[serde(default)]
    pub total: u64,
    /// 摄氏度
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temp: Option<u32>,
}

impl Gpu {
    /// 显存用了百分之几，见 [`percent`]。
    pub fn memory(&self) -> Option<u32> {
        let used = self.used.min(self.total);
        percent(used, self.total - used)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Process {
    pub pid: u32,
    pub name: String,
    /// 占整机的百分之几，一位小数。第一份没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<f64>,
    pub mem: u64,
}

/// `system.watch` 的参数。结果是一直不结束的流：平时一块一份 [`SystemInfo`]，带 `hosts` 的一块一份
/// [`HostsInfo`]。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemAsk {
    /// 只要 CPU、内存、磁盘，隔得久一些（左栏一直开着的那一行用）：不跑 `nvidia-smi`、不看进程
    #[serde(default)]
    pub brief: bool,
    /// 连同这台名单里的各台主机；各台都只有 `brief` 的那几样
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hosts: Option<AskHosts>,
}

/// 其他主机问到哪一步。都不安装、不升级、不启动对面的 kuaid。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskHosts {
    /// 只问已经连着的（左栏的那一行一直开着它）
    Linked,
    /// 没连着的安静地连上再问（开着弹窗时、`kuai system --all`）
    All,
}

/// 各台主机现在的样子：答的这台在最前，后面照名单的先后，末尾是连着的、别的主机名下的。哪台变了推一份
/// 新的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostsInfo {
    pub hosts: Vec<HostInfo>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostInfo {
    /// 名单里的编号；别的主机名下的是 `那台>编号`；答的这台是空的
    pub host: String,
    pub name: String,
    pub state: HostState,
    /// `off`、`disabled`、`old` 的原因，给人看的一句
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    /// `on` 的才有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub info: Option<SystemInfo>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostState {
    On,
    #[default]
    Connecting,
    /// 未连接
    Off,
    /// 已停用
    Disabled,
    /// 对面的 kuaid 太旧，没有 `system.watch`
    Old,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 用了百分之几() {
        let mem = Usage { used: 5, total: 8 };
        assert_eq!(mem.percent(), Some(63));
        assert_eq!(Usage { used: 9, total: 4 }.percent(), Some(100));
        assert_eq!(Usage::default().percent(), None);
        assert_eq!(percent(u64::MAX, 1), Some(100));
        // 留给 root 的 5 不算能用的
        let disk = |name: &str, used, free| Disk {
            name: name.into(),
            used,
            free,
            total: 100,
        };
        assert_eq!(disk("/", 80, 15).percent(), Some(85));
        assert!(!high(89) && high(90));
        let info = SystemInfo {
            disks: vec![disk("/", 10, 90), disk("/data", 80, 15), disk("/a", 0, 0)],
            ..Default::default()
        };
        assert_eq!(info.fullest().unwrap().name, "/data");
    }

    #[test]
    fn 占得最多的几个() {
        let one = |pid, cpu, mem| Process {
            pid,
            name: String::new(),
            cpu,
            mem,
        };
        let info = SystemInfo {
            top: vec![one(1, Some(0.5), 10), one(2, Some(9.), 1), one(3, None, 30)],
            ..Default::default()
        };
        let pids = |list: Vec<&Process>| list.iter().map(|one| one.pid).collect::<Vec<_>>();
        assert_eq!(pids(info.by_cpu(5)), [2, 1]);
        assert_eq!(pids(info.by_mem(2)), [3, 1]);
    }

    #[test]
    fn 读不到的不写() {
        let info = SystemInfo {
            mem: Usage { used: 1, total: 2 },
            ..Default::default()
        };
        let json = serde_json::to_string(&info).unwrap();
        assert_eq!(json, r#"{"cpu":{"cores":0},"mem":{"used":1,"total":2}}"#);
        assert_eq!(serde_json::from_str::<SystemInfo>(&json).unwrap(), info);
        let host = HostInfo::default();
        assert_eq!(
            serde_json::to_string(&host).unwrap(),
            r#"{"host":"","name":"","state":"connecting"}"#
        );
        let ask = SystemAsk {
            brief: false,
            hosts: Some(AskHosts::Linked),
        };
        assert_eq!(
            serde_json::to_string(&ask).unwrap(),
            r#"{"brief":false,"hosts":"linked"}"#
        );
    }
}
