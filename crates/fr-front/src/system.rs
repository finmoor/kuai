//! 主机信息的界面数据：左栏底部的一行和它的弹窗、「管理此主机 › 概览」、SSH 主机的「负载」。写成什么字、
//! 哪里换颜色、谁排在前面都在这里定，各端只管画。

use fr_core::files::{human_size, size_pair};
use fr_core::i18n::tr;
use fr_core::system::{self, HostInfo, HostState, HostsInfo, SystemInfo};
use fr_core::task_text;
use fr_core::tf;
use fr_core::zone::Zone;

/// 占用最多的进程列几个
const TOP: usize = 5;

/// 一条用量。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Meter {
    pub name: String,
    /// 用了百分之几；读不到的没有
    pub percent: Option<u32>,
    /// 「19.2 GB / 32 GB」；读不到的是空的
    pub size: String,
    /// 地方窄时用：「19.2 / 32 GB」
    pub pair: String,
    /// 「可用 12.8 GB」；读不到的是空的
    pub free: String,
    /// 快满了，换颜色
    pub high: bool,
}

/// 「此主机」里的一项。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct HostFact {
    pub name: String,
    /// 一行一个
    pub values: Vec<String>,
    /// 下面淡一点的一行；没有的是空的
    pub note: String,
    /// 点了复制
    pub copy: bool,
    /// 鼠标停上去的提示
    pub tip: String,
}

/// 占用多的一个进程。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ProcessView {
    pub pid: u32,
    pub name: String,
    /// 占整机的百分之几（「12.3%」）；第一份还没有，是「—」
    pub cpu: String,
    pub mem: String,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct GpuView {
    pub name: String,
    /// 「62 ℃」；读不到的是空的
    pub temp: String,
    /// 占用
    pub percent: Option<u32>,
    /// 显存
    pub mem: Meter,
}

/// 一台主机的一份。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct InfoView {
    /// 系统、内核、架构、主机名（和界面上的名字一样的不写）、已运行多久
    pub system: Vec<String>,
    /// 只写系统和已运行多久的一句（「负载」标题的右边）
    pub brief: String,
    /// 占用；第一份还没有
    pub cpu: Option<u32>,
    /// 「AMD Ryzen 7 · 16 核」
    pub cpu_model: String,
    /// 「16 核」
    pub cores: String,
    /// 1、5、15 分钟的平均负载；Windows 上没有
    pub load: Vec<String>,
    /// 内存、交换空间（没有交换的是 None）
    pub mem: Meter,
    pub swap: Option<Meter>,
    /// 各个分区，系统所在的在最前
    pub disks: Vec<Meter>,
    /// 用得最满的那个分区；一个也读不到的没有
    pub disk: Option<Meter>,
    /// 网速（「1.2 MB/s」）；第一份还没有，是空的
    pub down: String,
    pub up: String,
    pub gpus: Vec<GpuView>,
    /// 占 CPU、内存最多的各几个
    pub by_cpu: Vec<ProcessView>,
    pub by_mem: Vec<ProcessView>,
    /// 处理器、系统、平均负载、交换空间、地址、时区，读不到的没有
    pub facts: Vec<HostFact>,
    /// 快满了的内存、分区：「内存 已用 92%」「磁盘 /data 已用 95%」
    pub heavy: Vec<String>,
}

/// 弹窗里的一台主机。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct HostView {
    /// 从名单所在的那台算起的编号，它自己是空的
    pub host: String,
    pub name: String,
    /// 连着
    pub on: bool,
    /// 停用着（点了到它的「连接」）
    pub disabled: bool,
    /// 「已连接」「正在连接…」「未连接」「需要更新 Kuai」「已停用」
    pub state: String,
    /// 圆点的颜色：`ok`、`busy`、`off`
    pub dot: String,
    /// 没连上的原因；没有的是空的
    pub why: String,
    /// 还没读到、没连上的没有
    pub info: Option<InfoView>,
}

/// 左栏底部的一行和弹窗要的。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct HostsView {
    /// 窗口所在的在最前，再是有快满了的，其余照主机菜单的先后
    pub hosts: Vec<HostView>,
    /// 其他主机上快满了的，一句一条（「web-01：磁盘 / 已用 95%」）；不是空的时图标上带圆点
    pub far: Vec<String>,
}

fn meter(name: impl Into<String>, percent: Option<u32>, used: u64, total: u64) -> Meter {
    with_free(name, percent, used, total, total.saturating_sub(used))
}

/// `free`：还能用的，不一定是剩下的全部（留给 root 的不算）。
fn with_free(
    name: impl Into<String>,
    percent: Option<u32>,
    used: u64,
    total: u64,
    free: u64,
) -> Meter {
    let known = total > 0;
    Meter {
        name: name.into(),
        percent,
        size: match known {
            true => format!("{} / {}", human_size(used), human_size(total)),
            false => String::new(),
        },
        pair: match known {
            true => size_pair(used, total),
            false => String::new(),
        },
        free: match known {
            true => tf!("可用 {size}", size = human_size(free)),
            false => String::new(),
        },
        high: percent.is_some_and(system::high),
    }
}

fn partition(disk: &system::Disk) -> Meter {
    with_free(&disk.name, disk.percent(), disk.used, disk.total, disk.free)
}

/// 「此主机」。
fn facts(info: &SystemInfo, cores: &str, kernel: &str, swap: Option<&Meter>) -> Vec<HostFact> {
    let one = |name: &str, value: &str, note: &str| HostFact {
        name: name.into(),
        values: vec![value.to_string()],
        note: note.into(),
        ..Default::default()
    };
    let load = info.load.map(|load| HostFact {
        tip: tr("最近 1、5、15 分钟").into(),
        ..one(
            tr("平均负载"),
            &load.map(|one| format!("{one:.2}")).join("　"),
            "",
        )
    });
    let now = (fr_core::store::now_ms() / 1000) as i64;
    let zone = info.clock.as_ref().map(|clock| {
        let there = crate::clock::host(&Zone::of_clock(clock), now);
        let time = match there.off.is_empty() {
            true => there.time,
            false => format!("{} {}", there.off, there.time),
        };
        one(tr("时区"), &there.place, &time)
    });
    let addrs = HostFact {
        name: tr("地址").into(),
        values: info.addrs.clone(),
        copy: true,
        ..Default::default()
    };
    let mut all = vec![
        one(tr("处理器"), &info.cpu.model, cores),
        one(tr("系统"), &info.os, kernel),
    ];
    all.extend(load);
    all.extend(swap.map(|swap| one(&swap.name, &swap.pair, "")));
    all.push(addrs);
    all.extend(zone);
    all.retain(|fact| fact.values.iter().any(|value| !value.is_empty()));
    all
}

/// 「负载」「概览」要的一份。`name` 是界面上这台主机的名字。
pub fn view(info: &SystemInfo, name: &str) -> InfoView {
    let windows = info.os.starts_with("Windows");
    let uptime = match info.uptime {
        0 => String::new(),
        secs => tf!("已运行 {time}", time = task_text::uptime(secs)),
    };
    let kernel = match (info.kernel.as_str(), windows) {
        ("", _) => String::new(),
        (kernel, true) => tf!("版本 {version}", version = kernel),
        (kernel, false) => tf!("内核 {version}", version = kernel),
    };
    let host = match info.host.is_empty() || info.host.eq_ignore_ascii_case(name) {
        true => String::new(),
        false => tf!("主机名 {name}", name = info.host),
    };
    let filled = |parts: Vec<String>| -> Vec<String> {
        parts.into_iter().filter(|part| !part.is_empty()).collect()
    };
    let cores = match info.cpu.cores {
        0 => String::new(),
        n => tf!("{n} 核", n),
    };
    let swap = info.swap.map(|swap| {
        let name = match windows {
            true => tr("分页文件"),
            false => tr("交换空间"),
        };
        meter(name, swap.percent(), swap.used, swap.total)
    });
    let disks: Vec<Meter> = (info.disks.iter()).map(partition).collect();
    let mem = meter(
        tr("内存"),
        info.mem.percent(),
        info.mem.used,
        info.mem.total,
    );
    let used = |name: String, percent: Option<u32>| {
        tf!("{name} 已用 {n}%", name, n = percent.unwrap_or_default())
    };
    let heavy = (mem
        .high
        .then(|| used(mem.name.clone(), mem.percent))
        .into_iter())
    .chain(
        (disks.iter())
            .filter(|disk| disk.high)
            .map(|disk| used(format!("{} {}", tr("磁盘"), disk.name), disk.percent)),
    )
    .collect();
    let rate = |bytes: u64| format!("{}/s", human_size(bytes));
    let process = |one: &system::Process| ProcessView {
        pid: one.pid,
        name: one.name.clone(),
        cpu: (one.cpu).map_or_else(|| "—".into(), |cpu| format!("{cpu:.1}%")),
        mem: human_size(one.mem),
    };
    InfoView {
        brief: filled(vec![info.os.clone(), uptime.clone()]).join(" · "),
        facts: facts(info, &cores, &kernel, swap.as_ref()),
        system: filled(vec![
            info.os.clone(),
            kernel,
            info.arch.clone(),
            host,
            uptime,
        ]),
        cpu: info.cpu.percent,
        cpu_model: filled(vec![info.cpu.model.clone(), cores.clone()]).join(" · "),
        cores,
        load: (info.load.iter().flatten())
            .map(|one| format!("{one:.2}"))
            .collect(),
        swap,
        disk: info.fullest().map(partition),
        down: info.net.map(|net| rate(net.down)).unwrap_or_default(),
        up: info.net.map(|net| rate(net.up)).unwrap_or_default(),
        gpus: (info.gpus.iter())
            .map(|gpu| GpuView {
                name: gpu.name.clone(),
                temp: (gpu.temp).map_or_else(String::new, |temp| format!("{temp} ℃")),
                percent: gpu.percent,
                mem: meter(tr("显存"), gpu.memory(), gpu.used, gpu.total),
            })
            .collect(),
        by_cpu: info.by_cpu(TOP).into_iter().map(process).collect(),
        by_mem: info.by_mem(TOP).into_iter().map(process).collect(),
        mem,
        disks,
        heavy,
    }
}

/// 左栏底部的一行和弹窗。`current` 是窗口所在的那台（编号同 [`HostInfo::host`]）。
pub fn hosts(all: &HostsInfo, current: &str) -> HostsView {
    let mut hosts: Vec<HostView> = all.hosts.iter().map(host).collect();
    let far = (hosts.iter())
        .filter(|one| one.host != current)
        .flat_map(|one| {
            let heavy = one.info.iter().flat_map(|info| &info.heavy);
            heavy.map(|what| tf!("{name}：{what}", name = one.name, what))
        })
        .collect();
    let heavy = |one: &HostView| one.info.as_ref().is_some_and(|info| !info.heavy.is_empty());
    hosts.sort_by_key(|one| match one.host == current {
        true => 0,
        false if heavy(one) => 1,
        false => 2,
    });
    HostsView { hosts, far }
}

/// 「已连接」「正在连接…」「未连接」「需要更新 Kuai」「已停用」。
pub fn state(state: HostState) -> &'static str {
    match state {
        HostState::On => tr("已连接"),
        HostState::Connecting => tr("正在连接…"),
        HostState::Off => tr("未连接"),
        HostState::Old => tr("需要更新 Kuai"),
        HostState::Disabled => tr("已停用"),
    }
}

/// 走势里比这还慢的不撑满：几百字节的起伏不画成山
const QUIET: u64 = 16 * 1024;

/// 网速走势的点（横、纵都是 0～1，纵向 0 在上面）：一共留 `kept` 份，右边是最近一份，最快的顶到头。
pub fn trend(rates: &[u64], kept: usize) -> Vec<(f32, f32)> {
    let most = rates.iter().copied().max().unwrap_or(0).max(QUIET) as f32;
    let step = 1. / kept.saturating_sub(1).max(1) as f32;
    let from = 1. - step * rates.len().saturating_sub(1) as f32;
    (rates.iter().enumerate())
        .map(|(at, rate)| (from + step * at as f32, 1. - *rate as f32 / most))
        .collect()
}

fn host(one: &HostInfo) -> HostView {
    let state = state(one.state);
    let dot = match one.state {
        HostState::On => "ok",
        HostState::Connecting => "busy",
        HostState::Off | HostState::Old | HostState::Disabled => "off",
    };
    HostView {
        host: one.host.clone(),
        name: one.name.clone(),
        on: one.state == HostState::On,
        disabled: one.state == HostState::Disabled,
        state: state.into(),
        dot: dot.into(),
        // 和状态一样的不再说一遍
        why: match one.why == state {
            true => String::new(),
            false => one.why.clone(),
        },
        info: one.info.as_ref().map(|info| view(info, &one.name)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::system::{Cpu, Disk, Gpu, Net, Process, Usage};

    const GB: u64 = 1 << 30;

    fn disk(name: &str, used: u64, total: u64) -> Disk {
        Disk {
            name: name.into(),
            used: used * GB,
            free: (total - used) * GB,
            total: total * GB,
        }
    }

    fn linux() -> SystemInfo {
        SystemInfo {
            clock: None,
            addrs: vec!["192.0.2.7".into()],
            os: "Ubuntu 24.04.1 LTS".into(),
            kernel: "6.8.0".into(),
            arch: "x86_64".into(),
            host: "dev".into(),
            uptime: 3 * 86400 + 2 * 3600,
            cpu: Cpu {
                model: "AMD Ryzen 7".into(),
                cores: 16,
                percent: Some(23),
            },
            load: Some([0.8, 1.234, 1.0]),
            mem: Usage {
                used: 19 * GB + GB / 5,
                total: 32 * GB,
            },
            swap: Some(Usage {
                used: GB / 2,
                total: 8 * GB,
            }),
            disks: vec![disk("/", 60, 100), disk("/data", 1900, 2000)],
            net: Some(Net {
                down: 1_300_000,
                up: 2048,
            }),
            gpus: vec![Gpu {
                name: "RTX 4090".into(),
                percent: Some(97),
                used: 23 * GB,
                total: 24 * GB,
                temp: Some(62),
            }],
            top: vec![
                Process {
                    pid: 10,
                    name: "node".into(),
                    cpu: Some(12.34),
                    mem: GB,
                },
                Process {
                    pid: 11,
                    name: "postgres".into(),
                    cpu: Some(0.4),
                    mem: 3 * GB,
                },
            ],
        }
    }

    #[test]
    fn 一份写成什么() {
        let seen = view(&linux(), "dev-server");
        assert_eq!(
            seen.system.join(" · "),
            "Ubuntu 24.04.1 LTS · 内核 6.8.0 · x86_64 · 主机名 dev · 已运行 3 天 2 小时"
        );
        assert_eq!(seen.brief, "Ubuntu 24.04.1 LTS · 已运行 3 天 2 小时");
        assert_eq!(seen.cpu_model, "AMD Ryzen 7 · 16 核");
        assert_eq!(seen.load, ["0.80", "1.23", "1.00"]);
        assert_eq!(seen.mem.size, "19.2 GB / 32 GB");
        assert_eq!(seen.mem.pair, "19.2 / 32 GB");
        assert_eq!(seen.swap.unwrap().pair, "0.5 / 8 GB");
        assert_eq!(
            (seen.down.as_str(), seen.up.as_str()),
            ("1.2 MB/s", "2 KB/s")
        );
        assert_eq!(seen.disk.as_ref().unwrap().name, "/data");
        assert!(seen.disk.unwrap().high && !seen.disks[0].high);
        assert_eq!(seen.gpus[0].temp, "62 ℃");
        assert_eq!(seen.disks[0].free, "可用 40 GB");
        let facts: Vec<(&str, String, &str)> = (seen.facts.iter())
            .map(|fact| (&fact.name[..], fact.values.join("|"), &fact.note[..]))
            .collect();
        assert_eq!(
            facts,
            [
                ("处理器", "AMD Ryzen 7".into(), "16 核"),
                ("系统", "Ubuntu 24.04.1 LTS".into(), "内核 6.8.0"),
                ("平均负载", "0.80　1.23　1.00".into(), ""),
                ("交换空间", "0.5 / 8 GB".into(), ""),
                ("地址", "192.0.2.7".into(), ""),
            ]
        );
        assert!(seen.gpus[0].mem.high);
        let names = |list: &[ProcessView]| -> Vec<String> {
            list.iter().map(|one| one.name.clone()).collect()
        };
        assert_eq!(names(&seen.by_cpu), ["node", "postgres"]);
        assert_eq!(names(&seen.by_mem), ["postgres", "node"]);
        assert_eq!(
            (seen.by_cpu[0].cpu.as_str(), seen.by_mem[0].mem.as_str()),
            ("12.3%", "3 GB")
        );
        // 显存满不算快满了的：弹窗、左栏里没有显卡
        assert_eq!(seen.heavy, ["磁盘 /data 已用 95%"]);
    }

    #[test]
    fn 名字和主机名一样的不写_windows_写版本和分页文件() {
        let info = SystemInfo {
            os: "Windows 11 Pro".into(),
            kernel: "10.0.26100".into(),
            host: "BUILD-BOX".into(),
            swap: Some(Usage {
                used: GB,
                total: 4 * GB,
            }),
            ..Default::default()
        };
        let seen = view(&info, "build-box");
        assert_eq!(seen.system.join(" · "), "Windows 11 Pro · 版本 10.0.26100");
        assert_eq!(seen.swap.unwrap().name, "分页文件");
    }

    /// 第一份、读不到的：不写 0，由各端画「—」。
    #[test]
    fn 读不到的是空的() {
        let seen = view(&SystemInfo::default(), "dev");
        assert!(seen.system.is_empty() && seen.brief.is_empty() && seen.cores.is_empty());
        assert_eq!(
            (seen.cpu, seen.mem.percent, &*seen.mem.size),
            (None, None, "")
        );
        assert_eq!((seen.disk, seen.swap, &*seen.down), (None, None, ""));
    }

    #[test]
    fn 窗口所在的在最前_有快满了的在它后面() {
        let host = |id: &str, name: &str, state, info| HostInfo {
            host: id.into(),
            name: name.into(),
            state,
            why: match state {
                HostState::Off => "连接超时".into(),
                HostState::Disabled => "已停用".into(),
                _ => String::new(),
            },
            info,
        };
        let calm = SystemInfo {
            disks: vec![disk("/", 1, 10)],
            ..Default::default()
        };
        let all = HostsInfo {
            hosts: vec![
                host("", "本机", HostState::On, Some(calm.clone())),
                host("a", "web-01", HostState::Off, None),
                host("b", "web-02", HostState::On, Some(linux())),
                host("c", "web-03", HostState::On, Some(calm)),
                host("d", "web-04", HostState::Disabled, None),
            ],
        };
        let seen = hosts(&all, "c");
        let order: Vec<&str> = seen.hosts.iter().map(|one| one.name.as_str()).collect();
        assert_eq!(order, ["web-03", "web-02", "本机", "web-01", "web-04"]);
        assert_eq!(seen.far, ["web-02：磁盘 /data 已用 95%"]);
        let off = &seen.hosts[3];
        assert_eq!(
            (&*off.state, &*off.dot, &*off.why),
            ("未连接", "off", "连接超时")
        );
        let disabled = &seen.hosts[4];
        assert!(disabled.disabled && disabled.why.is_empty());
        // 看的就是快满了的那台：不算别的主机
        assert!(hosts(&all, "b").far.is_empty());
    }
}
