//! 量这台 Windows。

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::time::{Duration, Instant};

use fr_core::system::{Cpu, Disk, SystemInfo, Usage};
use windows_sys::Wdk::System::SystemInformation::{
    NtQuerySystemInformation, SystemProcessInformation,
};
use windows_sys::Win32::Foundation::{FILETIME, UNICODE_STRING};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, MIB_IF_ROW2, MIB_IF_TABLE2,
};
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, QueryDosDeviceW,
};
use windows_sys::Win32::System::ProcessStatus::{ENUM_PAGE_FILE_INFORMATION, K32EnumPageFilesW};
use windows_sys::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
};
use windows_sys::Win32::System::SystemInformation::{
    GetSystemInfo, GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX, SYSTEM_INFO,
};
use windows_sys::Win32::System::Threading::{
    ALL_PROCESSOR_GROUPS, GetActiveProcessorCount, GetSystemTimes,
};
use windows_sys::Win32::System::WindowsProgramming::DRIVE_FIXED;

use super::gpu::Gpus;
use super::past::Pulse;
use super::{Meter, Proc, Scan};

pub struct Machine {
    brief: bool,
    fixed: SystemInfo,
    meter: Meter,
    gpus: Option<Gpus>,
    since: Instant,
    /// 分页文件按页数报，一页多大
    page: u64,
}

impl Machine {
    pub fn new(brief: bool) -> Option<Machine> {
        // SAFETY: 往这里的一块内存里填
        let page = unsafe {
            let mut info: SYSTEM_INFO = std::mem::zeroed();
            GetSystemInfo(&mut info);
            info.dwPageSize
        };
        // SAFETY: 只问一个数
        let cores = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
        let mut fixed = SystemInfo {
            cpu: Cpu {
                cores,
                ..Default::default()
            },
            ..Default::default()
        };
        if !brief {
            (fixed.os, fixed.kernel) = version();
            fixed.arch = std::env::consts::ARCH.to_string();
            fixed.host = fr_core::pair::computer_name();
            let model = reg_text(
                r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
                "ProcessorNameString",
            );
            let words: Vec<&str> = model.split_whitespace().collect();
            fixed.cpu.model = words.join(" ");
        }
        Some(Machine {
            brief,
            fixed,
            meter: Meter::default(),
            gpus: (!brief).then(Gpus::start).flatten(),
            since: Instant::now(),
            page: u64::from(page),
        })
    }

    pub fn sample(&mut self) -> SystemInfo {
        let mut info = self.fixed.clone();
        info.cpu.percent = self.meter.cpu(cpu_times());
        info.mem = memory();
        info.disks = disks();
        if self.brief {
            return info;
        }
        info.uptime = uptime().as_secs();
        info.swap = page_files(self.page);
        info.net = traffic().and_then(|(down, up)| {
            let at = self.since.elapsed().as_secs_f64();
            self.meter.net(at, down, up)
        });
        info.gpus = self.gpus.as_ref().map(Gpus::latest).unwrap_or_default();
        info.top = self.meter.top(procs());
        info
    }
}

pub fn uptime() -> Duration {
    // SAFETY: 只问一个数
    Duration::from_millis(unsafe { GetTickCount64() })
}

pub fn pulse() -> Option<Pulse> {
    Some(Pulse {
        cpu: cpu_times(),
        mem: memory(),
        net: traffic(),
    })
}

pub fn scan() -> Option<Scan> {
    Some(Scan {
        cpu: cpu_times(),
        mem: memory(),
        procs: procs(),
    })
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn until_nul(text: &[u16]) -> String {
    let len = text.iter().position(|c| *c == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..len])
}

/// 注册表 HKLM 下的一段文字，没有是空的。
fn reg_text(key: &str, name: &str) -> String {
    let (key, name) = (wide(key), wide(name));
    let mut buf = [0u16; 512];
    let mut size = std::mem::size_of_val(&buf) as u32;
    // SAFETY: 缓冲区和它的大小如实给了，两个名字都以 0 结尾
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    match status {
        0 => until_nul(&buf).trim().to_string(),
        _ => String::new(),
    }
}

fn reg_number(key: &str, name: &str) -> Option<u32> {
    let (key, name) = (wide(key), wide(name));
    let (mut value, mut size) = (0u32, 4u32);
    // SAFETY: 同 [`reg_text`]
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut value).cast(),
            &mut size,
        )
    };
    (status == 0).then_some(value)
}

/// 远程桌面在哪个端口上听（改没改过默认的）。
pub fn desktop_port() -> Option<u16> {
    const KEY: &str = r"SYSTEM\CurrentControlSet\Control\Terminal Server\WinStations\RDP-Tcp";
    reg_number(KEY, "PortNumber").and_then(|port| u16::try_from(port).ok())
}

/// 系统的名字和版本号。
fn version() -> (String, String) {
    const KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let build = reg_text(KEY, "CurrentBuildNumber");
    let name = product(&reg_text(KEY, "ProductName"), build.parse().unwrap_or(0));
    let major = reg_number(KEY, "CurrentMajorVersionNumber").unwrap_or(10);
    let minor = reg_number(KEY, "CurrentMinorVersionNumber").unwrap_or(0);
    let mut kernel = format!("{major}.{minor}.{build}");
    if let Some(patch) = reg_number(KEY, "UBR") {
        kernel.push_str(&format!(".{patch}"));
    }
    (name, kernel)
}

/// Windows 11 的注册表里写的还是 Windows 10，看编译号分。
fn product(name: &str, build: u32) -> String {
    match name.strip_prefix("Windows 10") {
        Some(rest) if build >= 22000 => format!("Windows 11{rest}"),
        _ => name.to_string(),
    }
}

/// 各核相加的（忙，闲），单位 100 纳秒。
fn cpu_times() -> Option<(u64, u64)> {
    // SAFETY: 三个都是这里的变量，函数往里填
    let (idle, kernel, user) = unsafe {
        let mut times: [FILETIME; 3] = std::mem::zeroed();
        let [idle, kernel, user] = &mut times;
        if GetSystemTimes(idle, kernel, user) == 0 {
            return None;
        }
        (ticks(idle), ticks(kernel), ticks(user))
    };
    // 内核态的里面算着闲的
    Some(((kernel + user).saturating_sub(idle), idle))
}

fn ticks(time: &FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

fn memory() -> Usage {
    // SAFETY: 往这里的一块内存里填，大小如实写了
    let status = unsafe {
        let mut status: MEMORYSTATUSEX = std::mem::zeroed();
        status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        match GlobalMemoryStatusEx(&mut status) {
            0 => return Usage::default(),
            _ => status,
        }
    };
    Usage {
        used: status.ullTotalPhys.saturating_sub(status.ullAvailPhys),
        total: status.ullTotalPhys,
    }
}

/// 各个分页文件合起来的；没有分页文件的是 None。
fn page_files(page: u64) -> Option<Usage> {
    unsafe extern "system" fn add(
        sum: *mut c_void,
        file: *mut ENUM_PAGE_FILE_INFORMATION,
        _name: *const u16,
    ) -> i32 {
        // SAFETY: sum 是下面传进来的那个，file 由系统给
        unsafe {
            let sum = &mut *sum.cast::<Usage>();
            sum.total += (*file).TotalSize as u64;
            sum.used += (*file).TotalInUse as u64;
        }
        1
    }
    let mut sum = Usage::default();
    // SAFETY: 只在这次调用里用 sum
    unsafe { K32EnumPageFilesW(Some(add), (&raw mut sum).cast()) };
    (sum.total > 0).then(|| Usage {
        used: sum.used * page,
        total: sum.total * page,
    })
}

/// 本机的固定盘。映射的（WinFsp、网络盘）、`subst` 出来的不算：问映射盘的大小可能要绕到别的主机。
fn disks() -> Vec<Disk> {
    // SAFETY: 只问一个数
    let letters = unsafe { GetLogicalDrives() };
    let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    let mut found: Vec<Disk> = (0..26u8)
        .filter(|at| letters & (1 << at) != 0)
        .filter_map(|at| disk(&format!("{}:", char::from(b'A' + at))))
        .collect();
    found.sort_by_key(|disk| !disk.name.eq_ignore_ascii_case(&system));
    found
}

fn disk(name: &str) -> Option<Disk> {
    let root = wide(&format!("{name}\\"));
    let device = wide(name);
    let mut target = [0u16; 512];
    // SAFETY: 名字都以 0 结尾，缓冲区的大小如实给了
    let length = unsafe {
        if GetDriveTypeW(root.as_ptr()) != DRIVE_FIXED {
            return None;
        }
        QueryDosDeviceW(device.as_ptr(), target.as_mut_ptr(), target.len() as u32)
    };
    if length == 0 || !real_volume(&until_nul(&target)) {
        return None;
    }
    let (mut free, mut total, mut left) = (0u64, 0u64, 0u64);
    // SAFETY: root 以 0 结尾，三个数是这里的变量
    let ok = unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut free, &mut total, &mut left) };
    (ok != 0 && total > 0).then(|| Disk {
        name: name.to_string(),
        used: total.saturating_sub(left),
        free,
        total,
    })
}

/// 盘符指着的是不是一块真的盘：`\Device\Volume{…}` 是 WinFsp、Dokan 的，`\??\` 是 `subst` 的。
fn real_volume(device: &str) -> bool {
    let device = device.to_ascii_lowercase();
    device.starts_with(r"\device\") && !device.starts_with(r"\device\volume{")
}

/// 各块真的网卡合起来收了、发了多少；虚拟交换机、过滤驱动那几层不重复算。
fn traffic() -> Option<(u64, u64)> {
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    // SAFETY: 表由系统分配，读完还回去；行数照它写的
    unsafe {
        if GetIfTable2(&mut table) != 0 || table.is_null() {
            return None;
        }
        let rows = (*table).NumEntries as usize;
        let rows: &[MIB_IF_ROW2] =
            std::slice::from_raw_parts((&raw const (*table).Table).cast(), rows);
        // 头两位：是硬件、是过滤驱动
        let real = |row: &&MIB_IF_ROW2| row.InterfaceAndOperStatusFlags._bitfield & 0b11 == 0b01;
        let sum = (rows.iter().filter(real)).fold((0u64, 0u64), |(down, up), row| {
            (
                down.wrapping_add(row.InOctets),
                up.wrapping_add(row.OutOctets),
            )
        });
        FreeMibTable(table.cast());
        Some(sum)
    }
}

/// `SYSTEM_PROCESS_INFORMATION` 开头那一段。`windows-sys` 里的把要用的几项都算作保留。
#[repr(C)]
struct ProcessEntry {
    next: u32,
    threads: u32,
    /// 只有它自己占着的物理内存，同任务管理器里的「内存」
    private: i64,
    hard_faults: u32,
    high_threads: u32,
    cycles: u64,
    created: i64,
    user: i64,
    kernel: i64,
    name: UNICODE_STRING,
    priority: i32,
    pid: usize,
}

fn procs() -> Vec<Proc> {
    let mut buf: Vec<u64> = vec![0; 1 << 16];
    loop {
        let mut needed = 0u32;
        let size = (buf.len() * 8) as u32;
        // SAFETY: 缓冲区和它的大小如实给了
        let status = unsafe {
            NtQuerySystemInformation(
                SystemProcessInformation,
                buf.as_mut_ptr().cast(),
                size,
                &mut needed,
            )
        };
        // STATUS_INFO_LENGTH_MISMATCH：不够大，照它说的再宽一些（这会儿可能又起了进程）
        if status == 0xC000_0004_u32 as i32 && buf.len() < 1 << 24 {
            let want = needed.max(size) as usize / 8;
            buf.resize(want + want / 4, 0);
            continue;
        }
        if status < 0 {
            return Vec::new();
        }
        break;
    }
    let mut found = BTreeMap::new();
    let start: *const u8 = buf.as_ptr().cast();
    let size = buf.len() * 8;
    let mut at = 0usize;
    while at + std::mem::size_of::<ProcessEntry>() <= size {
        // SAFETY: 系统按 8 字节对齐排的，没有出缓冲区；名字指着同一块缓冲区
        let (entry, name) = unsafe {
            let entry = &*start.add(at).cast::<ProcessEntry>();
            let name = match entry.name.Buffer.is_null() {
                true => String::new(),
                false => String::from_utf16_lossy(std::slice::from_raw_parts(
                    entry.name.Buffer,
                    usize::from(entry.name.Length) / 2,
                )),
            };
            (entry, name)
        };
        // 编号 0 的是「空闲」
        if entry.pid != 0 && !name.is_empty() {
            let pid = entry.pid as u32;
            let one = Proc {
                pid,
                name,
                start: entry.created as u64,
                used: (entry.user + entry.kernel) as u64,
                mem: entry.private as u64,
            };
            found.insert(pid, one);
        }
        if entry.next == 0 {
            break;
        }
        at += entry.next as usize;
    }
    found.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_11_认得出来() {
        assert_eq!(product("Windows 10 Pro", 26100), "Windows 11 Pro");
        assert_eq!(product("Windows 10 Pro", 19045), "Windows 10 Pro");
        let server = "Windows Server 2025 Standard";
        assert_eq!(product(server, 26100), server);
    }

    #[test]
    fn 映射出来的盘不算() {
        assert!(real_volume(r"\Device\HarddiskVolume3"));
        assert!(!real_volume(
            r"\Device\Volume{0c9f0bd1-0000-0000-0000-000000000000}"
        ));
        assert!(!real_volume(r"\??\C:\work"));
    }

    #[test]
    fn 列得出自己这个进程() {
        let me = std::process::id();
        let one = procs().into_iter().find(|one| one.pid == me).unwrap();
        assert!(one.mem > 0 && one.name.ends_with(".exe"), "{}", one.name);
    }
}
