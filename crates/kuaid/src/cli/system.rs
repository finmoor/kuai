//! `kuai system`、`kuai ssh system`：主机信息；此主机上的进程、端口。

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::protocol::{CAP_SYSTEM, CAP_USES, SshLoadAsk, method as m};
use fr_core::system::{
    AskHosts, EndAsk, HostState, HostsInfo, Listening, Running, SystemAsk, SystemInfo, Usage, Uses,
    UsesAsk,
};
use fr_core::tf;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::args::{SystemArgs, SystemCmd};
use super::client::Client;
use super::out::{self, Ctx, Table};

/// 占用最多的进程列这么多个
const TOP: usize = 5;

pub fn system(ctx: &Ctx, args: SystemArgs) -> Result<()> {
    let mut client = Client::connect(true)?;
    if let Some(cmd) = args.cmd {
        return uses(ctx, &mut client, cmd);
    }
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
            |all: &HostsInfo| (all.hosts.iter()).all(|host| host.state != HostState::Connecting),
            print_all,
        ),
        false => one(ctx, args.watch, &mut client, (m::SYSTEM_WATCH, json!(ask))),
    }
}

/// 一行进程，`--json` 也这样写。
#[derive(Serialize)]
struct Line {
    pid: u32,
    name: String,
    /// 运行的脚本，没有的是空的
    script: String,
    /// 启动它的会话，没有的是空的
    session: String,
    cpu: f64,
    mem: u64,
    ports: Vec<u16>,
}

/// 一行端口，`--json` 也这样写。
#[derive(Serialize)]
struct PortLine {
    port: u16,
    /// 只有这台自己连得上
    local: bool,
    /// 0 是看不到是哪个进程
    pid: u32,
    name: String,
    session: String,
}

impl Line {
    fn of(one: Running, ports: &[Listening]) -> Self {
        let mine = ports.iter().filter(|port| port.by.pid == one.pid);
        Line {
            ports: mine.map(|port| port.port).collect(),
            pid: one.pid,
            name: one.name,
            script: one.script,
            session: one.term,
            cpu: one.cpu,
            mem: one.mem,
        }
    }

    fn shown(&self) -> String {
        join_with(" ", &[&self.name, &self.script])
    }
}

/// `query` 的每个词都找得到（不分大小写）。
fn hits(query: &str, parts: &[String]) -> bool {
    let text = parts.join(" ").to_lowercase();
    (query.to_lowercase().split_whitespace()).all(|word| text.contains(word))
}

fn uses(ctx: &Ctx, client: &mut Client, cmd: SystemCmd) -> Result<()> {
    client.require(CAP_USES)?;
    let all = !matches!(cmd, SystemCmd::Ports { .. });
    let mut got: Option<Uses> = None;
    client.stream(m::SYSTEM_USES, json!(UsesAsk { all }), |chunk| {
        let result = chunk.result.unwrap_or_default();
        if chunk.last {
            return Err(out::failed(tr("不支持此系统")));
        }
        got = serde_json::from_value(result).ok();
        Ok(got.is_none())
    })?;
    let uses = got.unwrap_or_default();
    match cmd {
        SystemCmd::Processes { query, by_memory } => {
            let mut lines: Vec<Line> = (uses.procs.into_iter())
                .map(|one| Line::of(one, &uses.ports))
                .collect();
            if let Some(query) = query {
                lines.retain(|one| {
                    let ports = one.ports.iter().map(|port| format!(":{port}"));
                    let mut parts = vec![one.shown(), one.pid.to_string(), one.session.clone()];
                    parts.extend(ports);
                    hits(&query, &parts)
                });
            }
            lines.sort_by(|a, b| match by_memory {
                true => b.mem.cmp(&a.mem),
                false => b.cpu.total_cmp(&a.cpu).then(b.mem.cmp(&a.mem)),
            });
            list(ctx, &lines, |lines| {
                let headers = [tr("进程"), "PID", tr("会话"), "CPU", tr("内存"), tr("端口")];
                let mut table = Table::new(&headers).cap(0, 40);
                for one in lines {
                    let ports: Vec<String> = one.ports.iter().map(u16::to_string).collect();
                    table.row(vec![
                        one.shown(),
                        one.pid.to_string(),
                        one.session.clone(),
                        format!("{:.1}%", one.cpu),
                        out::bytes(one.mem),
                        ports.join(" "),
                    ]);
                }
                table
            })
        }
        SystemCmd::Ports { query } => {
            let mut lines: Vec<PortLine> = (uses.ports.into_iter())
                .map(|one| PortLine {
                    port: one.port,
                    local: one.local,
                    pid: one.by.pid,
                    name: join_with(" ", &[&one.by.name, &one.by.script]),
                    session: one.by.term,
                })
                .collect();
            if let Some(query) = query {
                lines.retain(|one| {
                    let (port, pid) = (format!(":{}", one.port), one.pid.to_string());
                    hits(&query, &[port, pid, one.name.clone(), one.session.clone()])
                });
            }
            lines.sort_by_key(|one| (one.port, one.pid));
            list(ctx, &lines, |lines| {
                let headers = [tr("端口"), tr("访问范围"), tr("进程"), "PID", tr("会话")];
                let mut table = Table::new(&headers).cap(2, 40);
                for one in lines {
                    table.row(vec![
                        one.port.to_string(),
                        match one.local {
                            true => tr("仅此主机").into(),
                            false => tr("不限").into(),
                        },
                        one.name.clone(),
                        match one.pid {
                            0 => "—".into(),
                            pid => pid.to_string(),
                        },
                        one.session.clone(),
                    ]);
                }
                table
            })
        }
        SystemCmd::End { pids } => {
            let find = |pid: &u32| {
                let found = uses.procs.iter().find(|one| one.pid == *pid);
                found.ok_or_else(|| out::failed(&tf!("未找到进程 {pid}", pid = pid)))
            };
            let picked = pids.iter().map(find).collect::<Result<Vec<_>>>()?;
            let shown = |one: &Running| join_with(" ", &[&one.name, &one.script]);
            let impact: Vec<String> = (picked.iter())
                .map(|one| {
                    let pid = one.pid.to_string();
                    format!("  {}", join_with("  ", &[&pid, &shown(one), &one.term]))
                })
                .collect();
            let question = tf!("结束 {n} 个进程？", n = picked.len());
            out::confirm(ctx, &impact, &question)?;
            for one in picked {
                let ask = EndAsk {
                    pid: one.pid,
                    started: one.started,
                };
                client.call(m::SYSTEM_END, json!(ask))?;
                if !ctx.quiet && !ctx.json {
                    outln!("{}", tf!("已结束 {term}", term = one.pid));
                }
            }
            Ok(())
        }
    }
}

fn list<T: Serialize>(ctx: &Ctx, lines: &[T], table: impl Fn(&[T]) -> Table) -> Result<()> {
    match ctx.json {
        true => out::json(&lines),
        false => table(lines).print(),
    }
}

/// 远程页的主机 `host`（编号）的。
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
    watch((ctx, on), client, call, |_: &SystemInfo| true, print_one)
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
    join_with(" · ", parts)
}

fn join_with(between: &str, parts: &[impl AsRef<str>]) -> String {
    let parts: Vec<&str> = (parts.iter())
        .map(AsRef::as_ref)
        .filter(|part| !part.is_empty())
        .collect();
    parts.join(between)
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
