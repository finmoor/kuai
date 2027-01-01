//! 主机信息：系统、CPU、内存、磁盘、网络、显卡、占用最多的进程。`system.watch`（kuaid 量自己这台）和
//! `ssh.load`（经 ssh 量远程页的主机）给的是同一份。
//!
//! 「概览」另要三样（能力 [`crate::protocol::CAP_USES`]）：最近一段时间的走势（[`Trend`]）、各个进程和在听着的端口
//! （[`Uses`]，写着是哪个会话里的）、结束一个进程（[`EndAsk`]）。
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
    /// 内网地址，出网的那个在最前
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub addrs: Vec<String>,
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

/// 走势看多久的。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Span {
    #[default]
    #[serde(rename = "5m")]
    Minutes,
    #[serde(rename = "1h")]
    Hour,
    #[serde(rename = "24h")]
    Day,
}

impl Span {
    pub const ALL: [Span; 3] = [Span::Minutes, Span::Hour, Span::Day];

    /// 一共多少秒
    pub fn secs(self) -> u64 {
        match self {
            Span::Minutes => 5 * 60,
            Span::Hour => 60 * 60,
            Span::Day => 24 * 60 * 60,
        }
    }

    /// 隔多少秒一个点
    pub fn every(self) -> u64 {
        match self {
            Span::Minutes => 5,
            Span::Hour => 30,
            Span::Day => 5 * 60,
        }
    }
}

/// `system.trend` 的参数。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrendAsk {
    #[serde(default)]
    pub span: Span,
}

/// 最近一段时间的走势。kuaid 一直记着，只在内存里（升级时交接）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Trend {
    /// 最后一个点是什么时候（Unix 秒）
    pub end: u64,
    /// 隔多少秒一个点
    pub every: u64,
    /// 老的在前；那会儿没有量（kuaid 没在跑、电脑睡着）的是 None
    pub points: Vec<Option<Point>>,
}

/// 走势里的一个点：CPU 百分之几、用了多少内存（字节）、下行、上行（每秒字节）。点多，写成数组。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point(pub u32, pub u64, pub u64, pub u64);

/// `system.uses` 的参数。结果是一直不结束的流，约 2 秒一块 [`Uses`]。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsesAsk {
    /// 连同不是会话里的进程
    #[serde(default)]
    pub all: bool,
}

/// 谁在占着这台主机。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Uses {
    /// 一共多少个进程
    pub count: u32,
    /// 整台的内存
    #[serde(default)]
    pub mem: Usage,
    /// 会话里的，[`UsesAsk::all`] 时是全部
    #[serde(default)]
    pub procs: Vec<Running>,
    /// 在听着的 TCP 端口
    #[serde(default)]
    pub ports: Vec<Listening>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Running {
    /// 0 是看不到是哪个进程（别的用户的端口）
    pub pid: u32,
    /// 启动的时刻，单位随系统；结束它时照样带回去，认得出编号被别的进程用了
    #[serde(default)]
    pub started: u64,
    #[serde(default)]
    pub name: String,
    /// node、python 这类运行的是哪个脚本：只有文件名，不写命令行（里面可能有密钥）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub script: String,
    /// 占整机的百分之几，一位小数
    #[serde(default)]
    pub cpu: f64,
    #[serde(default)]
    pub mem: u64,
    /// 哪个会话起的（编号）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub term: String,
    /// 不能结束：别的用户的、系统的、Kuai 自己的
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fixed: bool,
}

/// 在听着的一个端口。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Listening {
    pub port: u16,
    /// 只有这台主机自己连得上（听的是回环地址）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local: bool,
    pub by: Running,
}

/// `system.end` 的参数：结束一个进程。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndAsk {
    pub pid: u32,
    /// 同 [`Running::started`]
    pub started: u64,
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
