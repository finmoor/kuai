//! `kuai system`、`kuai ssh system`：主机信息。

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::protocol::{CAP_SYSTEM, SshLoadAsk, method as m};
use fr_core::system::{AskHosts, HostState, HostsInfo, SystemAsk, SystemInfo, Usage};
use fr_core::tf;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::args::SystemArgs;
use super::client::Client;
use super::out::{self, Ctx, Table};

/// 占用最多的进程列这么多个
const TOP: usize = 5;

pub fn system(ctx: &Ctx, args: SystemArgs) -> Result<()> {
    let mut client = Client::connect(true)?;
    client.require(CAP_SYSTEM)?;
    let ask = SystemAsk {
        brief: args.all,
        hosts: args.all.then_some(AskHosts::All),
    };
    match args.all {
        true => watch(
            (ctx, args.watch),
            &mut client,
            (m::SYSTEM_WATCH, json!(ask)),
            |all: &HostsInfo| all.hosts.iter().all(|host| settled(host.state, &host.info)),
            print_all,
        ),
        false => one(ctx, args.watch, &mut client, (m::SYSTEM_WATCH, json!(ask))),
    }
}

/// SSH 页的主机 `host`（编号）的。
pub fn ssh(ctx: &Ctx, watch: bool, client: &mut Client, host: String) -> Result<()> {
    client.require(CAP_SYSTEM)?;
    let ask = SshLoadAsk {
        host,
        top: true,
        ..Default::default()
    };
    one(ctx, watch, client, (m::SSH_LOAD, json!(ask)))
}

fn one(ctx: &Ctx, on: bool, client: &mut Client, call: (&str, Value)) -> Result<()> {
    let ready = |info: &SystemInfo| info.cpu.percent.is_some();
    watch((ctx, on), client, call, ready, print_one)
}

/// 连不上的，和有了占用率的：不会马上变了。
fn settled(state: HostState, info: &Option<SystemInfo>) -> bool {
    match state {
        HostState::Connecting => false,
        HostState::Off | HostState::Disabled | HostState::Old => true,
        HostState::On => info.as_ref().is_some_and(|info| info.cpu.percent.is_some()),
    }
}

/// 隔几秒来一份的：`on` 时一直写（终端里在原处重写，`--json` 一份一行），不然等到 `ready` 写一次。
fn watch<T: DeserializeOwned + Serialize>(
    (ctx, on): (&Ctx, bool),
    client: &mut Client,
    (method, params): (&str, Value),
    ready: impl Fn(&T) -> bool,
    print: impl Fn(&T) -> Result<()>,
) -> Result<()> {
    let mut first = true;
    client.stream(method, params, |chunk| {
        let result = chunk.result.unwrap_or_default();
        if chunk.last {
            if result["supported"] == false {
                return Err(out::failed(tr("不支持此系统")));
            }
            return Ok(false);
        }
        let Ok(info) = serde_json::from_value::<T>(result) else {
            return Ok(true);
        };
        match (on, ctx.json) {
            (false, _) if !ready(&info) => return Ok(true),
            (false, true) => out::json(&info)?,
            (false, false) => print(&info)?,
            (true, true) => out::json_line(&info)?,
            (true, false) => {
                if out::stdout_tty() {
                    // 回到左上角，清掉下面的
                    out!("\x1b[H\x1b[J");
                } else if !first {
                    outln!("");
                }
                first = false;
                print(&info)?;
            }
        }
        Ok(on)
    })
}

fn percent(part: Option<u32>) -> String {
    part.map_or_else(|| "—".into(), |part| format!("{part}%"))
}

/// `12.3 GB / 32.0 GB · 38%`
fn used(usage: &Usage) -> String {
    join(&[
        format!("{} / {}", out::bytes(usage.used), out::bytes(usage.total)),
        usage
            .percent()
            .map(|part| format!("{part}%"))
            .unwrap_or_default(),
    ])
}

/// 空的不要，用「 · 」隔开。
fn join(parts: &[String]) -> String {
    let parts: Vec<&str> = (parts.iter())
        .map(String::as_str)
        .filter(|part| !part.is_empty())
        .collect();
    parts.join(" · ")
}

fn print_one(info: &SystemInfo) -> Result<()> {
    let cpu = join(&[
        percent(info.cpu.percent),
        tf!("{n} 核", n = info.cpu.cores),
        info.cpu.model.clone(),
    ]);
    let load = (info.load).map(|load| load.map(|one| format!("{one:.2}")).join("  "));
    let uptime = match info.uptime {
        0 => String::new(),
        secs => out::span(secs),
    };
    let system = join(&[info.os.clone(), info.kernel.clone(), info.arch.clone()]);
    let mut pairs = vec![
        (tr("主机"), info.host.clone()),
        (tr("系统"), system),
        (tr("运行时长"), uptime),
        ("CPU", cpu),
        (tr("负载"), load.unwrap_or_default()),
        (tr("内存"), used(&info.mem)),
        (
            tr("交换空间"),
            info.swap.as_ref().map(used).unwrap_or_default(),
        ),
    ];
    let disks: Vec<(String, String)> = (info.disks.iter())
        .map(|disk| {
            let size = Usage {
                used: disk.used,
                total: disk.total,
            };
            let size = format!("{} / {}", out::bytes(size.used), out::bytes(size.total));
            let name = format!("{} {}", tr("磁盘"), disk.name);
            (name, join(&[size, percent(disk.percent())]))
        })
        .collect();
    pairs.extend(
        disks
            .iter()
            .map(|(name, value)| (name.as_str(), value.clone())),
    );
    if let Some(net) = &info.net {
        let rate = |bytes: u64| format!("{}/s", out::bytes(bytes));
        pairs.push((
            tr("网络"),
            format!("↓ {}  ↑ {}", rate(net.down), rate(net.up)),
        ));
    }
    for gpu in &info.gpus {
        let memory = Usage {
            used: gpu.used,
            total: gpu.total,
        };
        let shown = join(&[
            gpu.name.clone(),
            percent(gpu.percent),
            format!("{} / {}", out::bytes(memory.used), out::bytes(memory.total)),
            gpu.temp.map(|temp| format!("{temp}°C")).unwrap_or_default(),
        ]);
        pairs.push((tr("显卡"), shown));
    }
    out::fields(&pairs)?;
    if info.top.is_empty() {
        return Ok(());
    }
    // 占 CPU 多的几个在前，再是占内存多的
    let mut top = info.by_cpu(TOP);
    top.retain(|one| one.cpu.is_some_and(|cpu| cpu > 0.));
    for one in info.by_mem(TOP) {
        if !top.iter().any(|have| have.pid == one.pid) {
            top.push(one);
        }
    }
    outln!("");
    let mut table = Table::new(&[tr("进程"), "PID", "CPU", tr("内存")]).cap(0, 40);
    for one in top {
        table.row(vec![
            one.name.clone(),
            one.pid.to_string(),
            one.cpu
                .map_or_else(|| "—".into(), |cpu| format!("{cpu:.1}%")),
            out::bytes(one.mem),
        ]);
    }
    table.print()
}

fn print_all(all: &HostsInfo) -> Result<()> {
    let headers = [tr("主机"), "CPU", tr("内存"), tr("磁盘"), tr("状态")];
    let mut table = Table::new(&headers);
    for host in &all.hosts {
        let cells = match &host.info {
            Some(info) => {
                // 用得最满的那个分区
                let disk = info
                    .fullest()
                    .map(|disk| format!("{} {}", percent(disk.percent()), disk.name));
                [
                    percent(info.cpu.percent),
                    used(&info.mem),
                    disk.unwrap_or_default(),
                ]
            }
            None => ["—", "—", "—"].map(String::from),
        };
        let state = match host.state {
            HostState::On => tr("已连接").into(),
            HostState::Connecting => tr("正在连接…").into(),
            HostState::Off => host.why.clone(),
            HostState::Disabled => tr("已停用").into(),
            HostState::Old => tr("需要更新 Kuai").into(),
        };
        let [cpu, mem, disk] = cells;
        table.row(vec![host.name.clone(), cpu, mem, disk, state]);
    }
    table.print()
}
