//! 量这台 Linux：读 `/proc` 里的几份文件，磁盘问 `statvfs`。

use std::fs::read_to_string;
use std::time::Duration;

use fr_core::system::{Disk, SystemInfo};

use super::gpu::Gpus;
use super::past::Pulse;
use super::text::{self, Extra, Reader, Round};
use super::{Proc, Scan};

pub struct Machine {
    brief: bool,
    reader: Reader,
    gpus: Option<Gpus>,
    /// 不变的那几样读过了
    known: bool,
    page: u64,
}

impl Machine {
    pub fn new(brief: bool) -> Option<Machine> {
        // SAFETY: 只问一个数
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        Some(Machine {
            brief,
            reader: Reader::default(),
            gpus: (!brief).then(Gpus::start).flatten(),
            known: false,
            page: u64::try_from(page).unwrap_or(4096),
        })
    }

    pub fn sample(&mut self) -> SystemInfo {
        let mut round = Round::default();
        let mut file = |section: &str, path: &str| {
            round.put(section, read_to_string(path).unwrap_or_default());
        };
        file("stat", "/proc/stat");
        file("mem", "/proc/meminfo");
        let mut extra = Extra {
            disks: disks(),
            ..Default::default()
        };
        if !self.brief {
            file("load", "/proc/loadavg");
            file("uptime", "/proc/uptime");
            file("net", "/proc/net/dev");
            extra.gpus = self.gpus.as_ref().map(Gpus::latest).unwrap_or_default();
            extra.procs = procs(self.page);
            if !std::mem::replace(&mut self.known, true) {
                file("cpuinfo", "/proc/cpuinfo");
                let read = |path: &str| read_to_string(path).unwrap_or_default();
                let os = match read("/etc/os-release") {
                    text if text.is_empty() => read("/etc/redhat-release"),
                    text => text,
                };
                round.put("os", os);
                let (host, kernel) = (
                    read("/proc/sys/kernel/hostname"),
                    read("/proc/sys/kernel/osrelease"),
                );
                let arch = std::env::consts::ARCH;
                round.put("name", format!("{} {} {arch}", host.trim(), kernel.trim()));
                round.put("nics", nics());
            }
        }
        let mut info = self.reader.round(&round, extra);
        if self.brief {
            info.swap = None;
        }
        info
    }
}

pub fn uptime() -> Duration {
    let text = read_to_string("/proc/uptime").unwrap_or_default();
    (text.split_whitespace().next())
        .and_then(|secs| secs.parse().ok())
        .and_then(|secs| Duration::try_from_secs_f64(secs).ok())
        .unwrap_or(Duration::MAX)
}

pub fn pulse() -> Option<Pulse> {
    let read = |path: &str| read_to_string(path).unwrap_or_default();
    Some(Pulse {
        cpu: text::stat(&read("/proc/stat")).0,
        mem: text::memory(&read("/proc/meminfo")).0,
        net: text::traffic(&read("/proc/net/dev"), &text::words(&nics())),
    })
}

pub fn scan() -> Option<Scan> {
    // SAFETY: 只问一个数
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    let read = |path: &str| read_to_string(path).unwrap_or_default();
    Some(Scan {
        cpu: text::stat(&read("/proc/stat")).0,
        mem: text::memory(&read("/proc/meminfo")).0,
        procs: procs(u64::try_from(page).unwrap_or(4096)),
    })
}

/// 真的网卡：有设备的（虚拟机里的 virtio 也算），网桥、veth 不算。
fn nics() -> String {
    let Ok(all) = std::fs::read_dir("/sys/class/net") else {
        return String::new();
    };
    let names: Vec<String> = (all.flatten())
        .filter(|nic| nic.path().join("device").exists())
        .filter_map(|nic| nic.file_name().into_string().ok())
        .collect();
    names.join(" ")
}

fn disks() -> Vec<Disk> {
    let mounts = text::mounts(&read_to_string("/proc/mounts").unwrap_or_default());
    let found = mounts.into_iter().filter_map(|mount| {
        // 容器里常有单个文件的挂载（`/etc/hosts`）
        if !std::path::Path::new(&mount.dir).is_dir() {
            return None;
        }
        let dir = std::ffi::CString::new(mount.dir.as_bytes()).ok()?;
        // SAFETY: dir 以 NUL 结尾，info 是这里的一块内存，statvfs 往里填
        let info = unsafe {
            let mut info: libc::statvfs = std::mem::zeroed();
            if libc::statvfs(dir.as_ptr(), &mut info) != 0 {
                return None;
            }
            info
        };
        let bytes = |blocks: libc::fsblkcnt_t| blocks as u64 * info.f_frsize as u64;
        let disk = Disk {
            name: mount.dir,
            used: bytes(info.f_blocks.saturating_sub(info.f_bfree)),
            free: bytes(info.f_bavail),
            total: bytes(info.f_blocks),
        };
        Some((mount.source, disk))
    });
    text::distinct(found.collect())
}

fn procs(page: u64) -> Vec<Proc> {
    let Ok(all) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    (all.flatten())
        .filter(|entry| {
            let name = entry.file_name();
            name.as_encoded_bytes().iter().all(u8::is_ascii_digit)
        })
        // 名字不一定是 UTF-8；刚退出的读不到
        .filter_map(|entry| std::fs::read(entry.path().join("stat")).ok())
        .filter_map(|stat| text::proc_stat(&String::from_utf8_lossy(&stat), page))
        .collect()
}
