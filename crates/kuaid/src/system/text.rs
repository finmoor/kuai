//! Linux 上读到的原文算成 [`SystemInfo`]。一轮分几节：`/proc` 里的几份文件、`df`、`nvidia-smi` 说的。
//! kuaid 量自己这台时直接读文件，经 ssh 量别的主机时由脚本打出来（见 [`Lines`]）。

use std::collections::{HashMap, HashSet};

use fr_core::system::{Cpu, Disk, Gpu, SystemInfo, Usage};

use super::{Meter, Proc, gpu};

/// 一轮读到的原文，按节的名字。`os`、`name`、`cpuinfo`、`nics`、`page` 只在头一轮有。
#[derive(Default)]
pub struct Round(HashMap<String, String>);

impl Round {
    pub fn put(&mut self, section: &str, text: String) {
        self.0.insert(section.to_string(), text);
    }

    fn get(&self, section: &str) -> &str {
        self.0.get(section).map_or("", String::as_str)
    }
}

/// 把脚本的输出分成一轮一轮：`@名字` 开始一节，`@end` 是一轮读完。
#[derive(Default)]
pub struct Lines {
    round: Round,
    section: String,
}

impl Lines {
    /// 读一行；一轮读完时返回这一轮。
    pub fn line(&mut self, line: &str) -> Option<Round> {
        match line.strip_prefix('@') {
            Some("end") => {
                self.section.clear();
                return Some(std::mem::take(&mut self.round));
            }
            Some(section) => {
                self.section = section.trim_end().to_string();
                self.round.0.entry(self.section.clone()).or_default();
            }
            None if self.section.is_empty() => {}
            None => {
                let text = self.round.0.entry(self.section.clone()).or_default();
                text.push_str(line);
                text.push('\n');
            }
        }
        None
    }
}

/// 一轮轮算成 [`SystemInfo`]：不变的头一轮记下，占用率、网速和上一轮相减。
#[derive(Default)]
pub struct Reader {
    fixed: SystemInfo,
    /// 算网速的那几块网卡；空的是除了 `lo` 都算
    nics: HashSet<String>,
    page: u64,
    meter: Meter,
}

impl Reader {
    /// 一轮读完了。磁盘、显卡、进程原文里没有的由 `extra` 给。
    pub fn round(&mut self, round: &Round, extra: Extra) -> SystemInfo {
        if !round.get("os").is_empty() || !round.get("name").is_empty() {
            self.fixed.os = os_name(round.get("os"));
            let mut names = round.get("name").split_whitespace().map(str::to_string);
            self.fixed.host = names.next().unwrap_or_default();
            self.fixed.kernel = names.next().unwrap_or_default();
            self.fixed.arch = names.next().unwrap_or_default();
            self.fixed.cpu.model = model(round.get("cpuinfo"));
            self.nics = words(round.get("nics"));
        }
        if let Ok(page) = round.get("page").trim().parse() {
            self.page = page;
        }
        let (busy, cores) = stat(round.get("stat"));
        let percent = self.meter.cpu(busy);
        let (mem, swap) = memory(round.get("mem"));
        let uptime = first_number(round.get("uptime"));
        let net = uptime
            .zip(traffic(round.get("net"), &self.nics))
            .and_then(|(at, (down, up))| self.meter.net(at, down, up));
        let page = if self.page > 0 { self.page } else { 4096 };
        let procs = match extra.procs.is_empty() {
            true => (round.get("top").lines())
                .filter_map(|line| proc_short(line, page))
                .collect(),
            false => extra.procs,
        };
        let top = match procs.is_empty() {
            true => Vec::new(),
            false => self.meter.top(procs),
        };
        SystemInfo {
            uptime: uptime.unwrap_or(0.) as u64,
            cpu: Cpu {
                model: self.fixed.cpu.model.clone(),
                cores,
                percent,
            },
            load: load(round.get("load")),
            mem,
            swap,
            disks: match extra.disks.is_empty() {
                true => disks(round.get("df")),
                false => extra.disks,
            },
            net,
            gpus: match extra.gpus.is_empty() {
                true => (round.get("gpu").lines())
                    .filter_map(|line| gpu::parse(line).map(|(_, gpu)| gpu))
                    .collect(),
                false => extra.gpus,
            },
            top,
            ..self.fixed.clone()
        }
    }
}

/// 不是从原文读的那几样（kuaid 量自己这台时）；空的照原文。
#[derive(Default)]
pub struct Extra {
    pub disks: Vec<Disk>,
    pub gpus: Vec<Gpu>,
    pub procs: Vec<Proc>,
}

pub fn words(text: &str) -> HashSet<String> {
    text.split_whitespace().map(str::to_string).collect()
}

fn first_number(text: &str) -> Option<f64> {
    text.split_whitespace().next()?.parse().ok()
}

/// `/etc/os-release` 里的 `PRETTY_NAME`；老系统只有 `/etc/redhat-release`，整个文件就是名字。
pub(crate) fn os_name(text: &str) -> String {
    let field = |key: &str| {
        (text.lines())
            .find_map(|line| line.trim().strip_prefix(key)?.strip_prefix('='))
            .map(|value| value.trim().trim_matches(['"', '\'']).to_string())
            .filter(|value| !value.is_empty())
    };
    let plain = || {
        (text.lines().map(str::trim))
            .find(|line| !line.is_empty() && !line.contains('=') && !line.starts_with('#'))
            .map(str::to_string)
    };
    (field("PRETTY_NAME")
        .or_else(plain)
        .or_else(|| field("NAME")))
    .unwrap_or_default()
}

/// CPU 的型号。ARM 上多半没有 `model name`，写的是整块板子的（`Model`、`Hardware`）。
fn model(text: &str) -> String {
    let field = |key: &str| {
        text.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            (name.trim() == key && !value.trim().is_empty()).then(|| value.trim())
        })
    };
    let found = ["model name", "Model", "Hardware"]
        .iter()
        .find_map(|key| field(key));
    // 型号里常有连着的空格
    let words: Vec<&str> = found.unwrap_or_default().split_whitespace().collect();
    words.join(" ")
}

/// `/proc/stat` 里各核相加的（忙，闲），和有几个核。
pub fn stat(text: &str) -> (Option<(u64, u64)>, u32) {
    let mut total = None;
    let mut cores = 0;
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("cpu") else {
            continue;
        };
        if rest.starts_with(|c: char| c.is_ascii_digit()) {
            cores += 1;
            continue;
        }
        let numbers: Vec<u64> = (rest.split_whitespace())
            .filter_map(|word| word.parse().ok())
            .collect();
        // user nice system idle iowait irq softirq steal
        let at = |index: usize| numbers.get(index).copied().unwrap_or(0);
        if numbers.len() >= 4 {
            let busy = at(0) + at(1) + at(2) + at(5) + at(6) + at(7);
            total = Some((busy, at(3) + at(4)));
        }
    }
    (total, cores)
}

/// `/proc/meminfo`：内存、交换（没有交换的是 None）。能用的看 `MemAvailable`，老内核没有它就用空闲加
/// 缓存。
pub fn memory(text: &str) -> (Usage, Option<Usage>) {
    let field = |key: &str| {
        text.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            let kib = (name.trim() == key).then(|| value.split_whitespace().next())??;
            Some(kib.parse::<u64>().ok()? << 10)
        })
    };
    let total = field("MemTotal").unwrap_or(0);
    let free = field("MemAvailable").unwrap_or_else(|| {
        ["MemFree", "Buffers", "Cached"]
            .iter()
            .filter_map(|key| field(key))
            .sum()
    });
    let mem = Usage {
        used: total.saturating_sub(free),
        total,
    };
    let swap = field("SwapTotal")
        .filter(|total| *total > 0)
        .map(|total| Usage {
            used: total.saturating_sub(field("SwapFree").unwrap_or(total)),
            total,
        });
    (mem, swap)
}

fn load(text: &str) -> Option<[f64; 3]> {
    let mut numbers = text.split_whitespace().map_while(|word| word.parse().ok());
    Some([numbers.next()?, numbers.next()?, numbers.next()?])
}

/// `/proc/net/dev` 里 `nics` 这几块合起来收了、发了多少；`nics` 空着（容器里没有真的网卡）时除了
/// `lo` 都算。
pub fn traffic(text: &str, nics: &HashSet<String>) -> Option<(u64, u64)> {
    let mut sum = None;
    for line in text.lines() {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        let counted = match nics.is_empty() {
            true => name != "lo",
            false => nics.contains(name),
        };
        let numbers: Vec<u64> = (rest.split_whitespace())
            .filter_map(|word| word.parse().ok())
            .collect();
        if let (true, Some(down), Some(up)) = (counted, numbers.first(), numbers.get(8)) {
            let (all_down, all_up) = sum.unwrap_or((0, 0));
            sum = Some((all_down + down, all_up + up));
        }
    }
    sum
}

/// 一行 `编号 (名字) 用户态 内核态 启动时刻 页数`：脚本从 `/proc/<编号>/stat` 里挑出来的。
fn proc_short(line: &str, page: u64) -> Option<Proc> {
    let (pid, name, rest) = named(line)?;
    let numbers: Vec<u64> = (rest.split_whitespace())
        .filter_map(|word| word.parse().ok())
        .collect();
    let [user, system, start, rss] = numbers[..] else {
        return None;
    };
    Some(Proc {
        pid,
        name,
        start,
        used: user + system,
        mem: rss * page,
    })
}

/// `/proc/<编号>/stat` 的一整行。
pub fn proc_stat(line: &str, page: u64) -> Option<Proc> {
    let (pid, name, rest) = named(line)?;
    // 从第 3 项（状态）数起：14、15 是用掉的时间，22 是启动时刻，24 是占的页数
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let at = |index: usize| fields.get(index - 3)?.parse::<u64>().ok();
    Some(Proc {
        pid,
        name,
        start: at(22)?,
        used: at(14)? + at(15)?,
        mem: at(24)? * page,
    })
}

/// 编号、括号里的名字、后面的。名字里可以有空格和括号，到最后一个右括号为止。
fn named(line: &str) -> Option<(u32, String, &str)> {
    let (pid, rest) = line.split_once(" (")?;
    let (name, rest) = rest.rsplit_once(')')?;
    Some((pid.trim().parse().ok()?, name.to_string(), rest))
}

/// 一个挂载点。
pub struct Mount {
    pub source: String,
    pub dir: String,
    pub kind: String,
}

/// `/proc/mounts` 里是真的盘的那些。别的（网络盘、tmpfs、容器一层层的）不看：断了的网络盘问一下大小就
/// 会卡住。`/` 不管是什么都留着（容器里是 overlay）。
pub fn mounts(text: &str) -> Vec<Mount> {
    (text.lines())
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let (source, dir, kind) = (parts.next()?, parts.next()?, parts.next()?);
            Some(Mount {
                source: unescape(source),
                dir: unescape(dir),
                kind: kind.to_string(),
            })
        })
        .filter(|mount| {
            let packed = ["squashfs", "iso9660", "udf", "erofs", "cramfs"];
            let block = mount.source.starts_with("/dev/") && mount.source != "/dev/fuse";
            mount.dir == "/"
                || mount.kind == "zfs"
                || (block && !packed.contains(&mount.kind.as_str()))
        })
        .collect()
}

/// `/proc/mounts` 里空格、制表符这些写成反斜杠加三位八进制。
fn unescape(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&first, tail)) = rest.split_first() {
        let digits = tail
            .get(..3)
            .filter(|digits| first == b'\\' && digits.iter().all(|d| (b'0'..b'8').contains(d)));
        if let Some(digits) = digits {
            let code = digits
                .iter()
                .fold(0u32, |sum, d| sum * 8 + u32::from(d - b'0'));
            bytes.push(code as u8);
            rest = &tail[3..];
        } else {
            bytes.push(first);
            rest = tail;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// `df -Pk` 的几行：来源、总共、已用、可用（KiB）、百分比、挂在哪。
fn disks(text: &str) -> Vec<Disk> {
    let found = text.lines().filter_map(|line| {
        // 来源、挂载点里可能有空格：照中间那四列（三个数、一个百分比）认
        let words: Vec<&str> = line.split_whitespace().collect();
        let at = words.iter().position(|word| {
            (word.strip_suffix('%')).is_some_and(|n| n == "-" || n.parse::<u32>().is_ok())
        })?;
        let number = |index: usize| words.get(index)?.parse::<u64>().ok();
        let size = number(at.checked_sub(3)?)?;
        let (used, free) = (number(at - 2)?, number(at - 1)?);
        // 挂载点原样取：里面可能有连着的空格
        let dir = &line[line.find(&format!(" {} ", words[at]))? + words[at].len() + 2..];
        let disk = Disk {
            name: dir.trim().to_string(),
            used: used << 10,
            free: free << 10,
            total: size << 10,
        };
        Some((words[..at - 3].join(" "), disk))
    });
    distinct(found.collect())
}

/// （来源，分区）里去掉重复的：同一个来源挂了几处的留一处；zfs 一个池子里的各个文件系统合成一个；容器
/// 里的 `/` 底下和它数字一样的是同一块盘。`/` 放最前。
pub fn distinct(mut found: Vec<(String, Disk)>) -> Vec<Disk> {
    found.sort_by_key(|(_, disk)| disk.name != "/");
    let mut kept: Vec<(String, Disk)> = Vec::new();
    for (source, disk) in found {
        // 快照；启动用的那个小分区从来不变
        let boot = ["/boot/efi", "/efi", "/boot/firmware"].contains(&disk.name.as_str());
        if disk.total == 0 || boot || (!source.starts_with('/') && source.contains('@')) {
            continue;
        }
        // zfs 的来源是「池子/文件系统」
        let pooled = !source.starts_with('/') && source.contains('/');
        let key = match pooled {
            true => source.split('/').next().unwrap_or_default().to_string(),
            false => source,
        };
        match kept.iter_mut().find(|(kept, _)| *kept == key) {
            Some((_, whole)) if !key.starts_with('/') => {
                whole.used += disk.used;
                whole.free = whole.free.max(disk.free);
                whole.total = whole.used + whole.free;
            }
            Some(_) => {}
            None => {
                let same = |other: &Disk| {
                    (other.used, other.free, other.total) == (disk.used, disk.free, disk.total)
                };
                if !kept
                    .iter()
                    .any(|(_, other)| other.name == "/" && same(other))
                {
                    kept.push((key, disk));
                }
            }
        }
    }
    kept.into_iter().map(|(_, disk)| disk).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: &str = "\
@os
PRETTY_NAME=\"Ubuntu 24.04.1 LTS\"
NAME=\"Ubuntu\"
@name
dev 6.8.0-45-generic x86_64
@page
4096
@cpuinfo
model name\t: AMD Ryzen 9  7950X 16-Core Processor
@nics
eth0
@stat
cpu  100 0 0 900 0 0 0 0 0 0
cpu0 50 0 0 450 0 0 0 0 0 0
cpu1 50 0 0 450 0 0 0 0 0 0
@mem
MemTotal:        8000000 kB
MemFree:         1000000 kB
MemAvailable:    5000000 kB
SwapTotal:       2000000 kB
SwapFree:        1500000 kB
@load
0.80 1.20 1.00 1/300 4242
@uptime
86400.50 100.00
@net
Inter-|   Receive  |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes
    lo: 900 1 0 0 0 0 0 0 900 1 0 0 0 0 0 0
  eth0: 1000 1 0 0 0 0 0 0 200 1 0 0 0 0 0 0
docker0: 5000 1 0 0 0 0 0 0 5000 1 0 0 0 0 0 0
@df
Filesystem     1024-blocks      Used Available Capacity Mounted on
/dev/sda2             1000       610       340      65% /
/dev/sdb1             2000       100      1900       5% /mnt/my  data
/dev/sda2             1000       610       340      65% /var/lib/x
@gpu
0, NVIDIA GeForce RTX 4070, 37, 2048, 12282, 51
@top
1 (init) 5 5 1 1000
77 (tmux: server (x)) 10 0 500 2000
@end";

    fn feed(reader: &mut Reader, text: &str) -> Vec<SystemInfo> {
        let mut lines = Lines::default();
        (text.lines())
            .filter_map(|line| lines.line(line))
            .map(|round| reader.round(&round, Extra::default()))
            .collect()
    }

    #[test]
    fn 一轮一轮读_占用率_网速是两轮之间的() {
        let mut reader = Reader::default();
        let first = feed(&mut reader, FIRST).remove(0);
        assert_eq!(first.os, "Ubuntu 24.04.1 LTS");
        assert_eq!(
            (
                first.host.as_str(),
                first.kernel.as_str(),
                first.arch.as_str()
            ),
            ("dev", "6.8.0-45-generic", "x86_64")
        );
        assert_eq!(first.cpu.model, "AMD Ryzen 9 7950X 16-Core Processor");
        assert_eq!((first.cpu.cores, first.cpu.percent), (2, None));
        assert_eq!(first.load, Some([0.8, 1.2, 1.0]));
        assert_eq!((first.uptime, first.net), (86400, None));
        assert_eq!(first.mem.used, 3_000_000 << 10);
        assert_eq!(first.swap.unwrap().used, 500_000 << 10);
        let names: Vec<&str> = first.disks.iter().map(|disk| disk.name.as_str()).collect();
        assert_eq!(names, ["/", "/mnt/my  data"]);
        assert_eq!(first.disks[0].percent(), Some(65));
        assert_eq!(first.gpus[0].percent, Some(37));
        assert_eq!(first.top[0].name, "tmux: server (x)");
        assert_eq!((first.top[0].mem, first.top[0].cpu), (2000 * 4096, None));

        let second = "\
warning: x
@stat
cpu  130 0 0 1170 0 0 0 0 0 0
@mem
MemTotal: 8000000 kB
MemAvailable: 4000000 kB
SwapTotal: 0 kB
@uptime
86402.50 100.00
@net
  eth0: 3000 1 0 0 0 0 0 0 1200 1 0 0 0 0 0 0
@top
1 (init) 5 5 1 1000
77 (tmux: server (x)) 40 0 500 2000
@end";
        let second = feed(&mut reader, second).remove(0);
        assert_eq!(second.os, first.os, "不变的只在头一轮报");
        assert_eq!(second.cpu.percent, Some(10));
        assert_eq!(second.swap, None);
        let net = second.net.unwrap();
        assert_eq!((net.down, net.up), (1000, 500));
        assert_eq!(second.top[0].cpu, Some(10.));
        assert_eq!(second.top[1].cpu, Some(0.));
        assert!(second.disks.is_empty() && second.gpus.is_empty());
    }

    #[test]
    fn 各种系统的名字_型号() {
        assert_eq!(
            os_name("CentOS release 6.10 (Final)\n"),
            "CentOS release 6.10 (Final)"
        );
        assert_eq!(
            os_name("NAME=Alpine\nPRETTY_NAME='Alpine Linux v3.20'\n"),
            "Alpine Linux v3.20"
        );
        assert_eq!(os_name("# 注释\nNAME=Void\n"), "Void");
        assert_eq!(os_name(""), "");
        assert_eq!(
            model("Hardware\t: BCM2835\nModel\t\t: Raspberry Pi 4\n"),
            "Raspberry Pi 4"
        );
        assert_eq!(model("processor : 0\n"), "");
    }

    #[test]
    fn 老内核没有_memavailable() {
        let (mem, _) = memory("MemTotal: 100 kB\nMemFree: 10 kB\nBuffers: 5 kB\nCached: 20 kB\n");
        assert_eq!((mem.used, mem.total), (65 << 10, 100 << 10));
    }

    #[test]
    fn 容器里没有真的网卡就都算() {
        let text = "lo: 9 0 0 0 0 0 0 0 9\neth0: 5 0 0 0 0 0 0 0 7\n";
        assert_eq!(traffic(text, &HashSet::new()), Some((5, 7)));
        assert_eq!(traffic(text, &words("wlan0")), None);
    }

    #[test]
    fn 只看真的盘() {
        let text = "\
proc /proc proc rw 0 0
overlay / overlay rw 0 0
tmpfs /run tmpfs rw 0 0
/dev/sda2 /mnt/my\\040disk ext4 rw 0 0
/dev/loop3 /snap/core squashfs ro 0 0
/dev/fuse /run/user/1000/doc fuse rw 0 0
nas:/data /nas nfs4 rw 0 0
tank/home /home zfs rw 0 0
";
        let dirs: Vec<String> = mounts(text).into_iter().map(|mount| mount.dir).collect();
        assert_eq!(dirs, ["/", "/mnt/my disk", "/home"]);
        assert_eq!(unescape(r"a\134b\"), r"a\b\");
    }

    #[test]
    fn 重复的合成一个() {
        let disk = |name: &str, used, free| Disk {
            name: name.into(),
            used,
            free,
            total: used + free,
        };
        let found = vec![
            ("/dev/sda1".into(), disk("/data", 30, 70)),
            ("overlay".into(), disk("/", 30, 70)),
            ("/dev/sdb1".into(), disk("/more", 30, 71)),
            ("/dev/sda9".into(), disk("/boot/efi", 1, 1)),
            ("tank/a".into(), disk("/a", 10, 50)),
            ("tank/b".into(), disk("/b", 5, 50)),
            ("tank/a@snap".into(), disk("/a/.zfs/snapshot/x", 9, 50)),
            ("/dev/sdc1".into(), disk("/empty", 0, 0)),
        ];
        let kept = distinct(found);
        let names: Vec<&str> = kept.iter().map(|disk| disk.name.as_str()).collect();
        assert_eq!(names, ["/", "/more", "/a"]);
        assert_eq!((kept[2].used, kept[2].total), (15, 65));
    }

    #[test]
    fn 读进程的一整行() {
        let line = "42 (a) b) S 1 42 42 0 -1 4194560 100 0 0 0 30 12 0 0 20 0 1 0 777 1000 25 18446744073709551615";
        let one = proc_stat(line, 4096).unwrap();
        assert_eq!((one.pid, one.name.as_str(), one.start), (42, "a) b", 777));
        assert_eq!((one.used, one.mem), (42, 25 * 4096));
    }
}
