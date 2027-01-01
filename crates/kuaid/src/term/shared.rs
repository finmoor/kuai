//! 关终端、停插件时结束里面的程序，放过别的会话正用着的后台服务（Windows）。
//!
//! 终端里的程序起的都在一个作业里，终端一关全部结束（[`super::conpty`]）；跑到作业外面的另外找
//! （[`super::programs::escaped`]）。共用的后台服务不该跟着走：MCP 头一次用到时拉起的、OpenCode 的
//! `serve --service`，谁先用到就在谁的终端里，关了它，别的会话全断开。Linux 上这类程序自成一个会话
//! （`setsid`），收不到挂断，本来就留着。
//!
//! 两条都满足的才放过，连同它起的：
//!
//! - 它自己，或者起它的（看守进程），脱离了终端：没有控制台（`DETACHED_PROCESS`，Node.js 的
//!   `detached`）。终端里开的开发服务器都有控制台，照旧结束；AI 跑命令的 shell 也常常没有控制台，
//!   里面的命令算终端里的，不看它。AI 程序自己的后台服务（程序表里写着，`agy server run`）有个看不见的
//!   控制台也算脱离了；
//! - 这个终端以外的程序正连着它（TCP）。没有人连着的照旧结束，下次用到时会再起。Kuai 自己连着的
//!   （插件读 OpenCode 的对话）不算：会话关了它就断开。

use std::collections::HashSet;
use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP_STATE_ESTAB, MIB_TCP_STATE_LISTEN, MIB_TCP6ROW_OWNER_PID,
    MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_ALL,
};
use windows_sys::Win32::System::JobObjects::{
    IsProcessInJob, JOB_OBJECT_LIMIT, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation, QueryInformationJobObject,
    SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, TerminateProcess,
};

use super::programs::{self, Procs, escaped::Escaped};

/// 终端的作业：一关就全部结束，自己要脱离的（`CREATE_BREAKAWAY_FROM_JOB`）可以脱离。Git Bash 看到这个
/// 许可，让它起的程序都脱离，见 [`escaped`](super::programs::escaped)。
pub const TOGETHER: JOB_OBJECT_LIMIT =
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;

/// 设作业的限制。
pub fn limit(job: HANDLE, flags: JOB_OBJECT_LIMIT) {
    // SAFETY: 结构清零后只填标记，大小如实给了
    unsafe {
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = flags;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
    }
}

/// 结束作业里的程序，别的会话正用着的后台服务除外：它们不再归这个作业管。
pub fn end(job: HANDLE) {
    let inside = members(job);
    end_members(job, &in_use(&inside));
}

/// 结束一个终端里的程序：作业里的同 [`end`]，连同跑到作业外面的。
pub fn end_terminal(job: HANDLE, escaped: &mut Escaped) {
    let inside = members(job);
    let mut all = escaped.look(&inside);
    all.extend(inside);
    let keep = in_use(&all);
    end_members(job, &keep);
    escaped.end(&keep);
}

fn end_members(job: HANDLE, keep: &[u32]) {
    if keep.is_empty() {
        // SAFETY: 句柄由调用方留着
        unsafe { TerminateJobObject(job, 1) };
        return;
    }
    limit(job, JOB_OBJECT_LIMIT_BREAKAWAY_OK);
    // 一个个结束。结束的当口可能又起了新的：看到没有剩下的为止
    for _ in 0..50 {
        let procs = Procs::take();
        let mut stay: HashSet<u32> = keep.iter().copied().collect();
        (keep.iter()).for_each(|pid| stay.extend(programs::descendants(&procs, *pid)));
        let left: Vec<u32> = (members(job).into_iter())
            .filter(|pid| !stay.contains(pid))
            .collect();
        if left.is_empty() {
            return;
        }
        left.into_iter().for_each(|pid| end_one(job, pid));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// 等作业里的退干净，最多两秒：结束了、还没退完的占着自己的目录。放过的那些不会退，由它们去。
pub fn settle(job: HANDLE) {
    let mut left = members(job).len();
    for _ in 0..100 {
        if left == 0 {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
        left = members(job).len();
    }
}

/// 结束作业里的一个程序。号可能刚被别的程序用了：在这个作业里的才结束。
fn end_one(job: HANDLE, pid: u32) {
    // SAFETY: 句柄用完关掉
    unsafe {
        let access = PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION;
        let process = OpenProcess(access, 0, pid);
        if process.is_null() {
            return;
        }
        let mut ours = 0;
        if IsProcessInJob(process, job, &mut ours) != 0 && ours != 0 {
            TerminateProcess(process, 1);
        }
        CloseHandle(process);
    }
}

/// 作业里现在有哪些进程。
fn members(job: HANDLE) -> Vec<u32> {
    // 开头两个 u32：一共几个、列出了几个；后面每个进程号占一个 usize
    let mut room = 256;
    loop {
        let mut list = vec![0usize; 1 + room];
        // SAFETY: 缓冲区和它的长度如实给了，按 usize 对齐
        let ok = unsafe {
            QueryInformationJobObject(
                job,
                JobObjectBasicProcessIdList,
                list.as_mut_ptr().cast(),
                size_of_val(&list[..]) as u32,
                std::ptr::null_mut(),
            )
        };
        let (all, listed) = (list[0] as u32 as usize, list[0] >> 32);
        if all > listed && room < 1 << 16 {
            room = all * 2;
            continue;
        }
        if ok == 0 {
            return Vec::new();
        }
        return (list[1..].iter().take(listed))
            .map(|pid| *pid as u32)
            .collect();
    }
}

/// 一个终端、插件的程序（`inside`）里，别的会话正用着的后台服务，各给最外层的那个进程。
fn in_use(inside: &[u32]) -> Vec<u32> {
    let inside: HashSet<u32> = inside.iter().copied().collect();
    if inside.is_empty() {
        return Vec::new();
    }
    let sockets = connections();
    if !(sockets.iter()).any(|s| s.listening && inside.contains(&s.pid)) {
        return Vec::new();
    }
    let procs = Procs::take();
    let outside = |pid: u32| !inside.contains(&pid) && !own(&procs, pid);
    let serving = serving(&sockets, |pid| inside.contains(&pid), outside);
    let up = |pid: u32| programs::parent(&procs, pid).filter(|up| inside.contains(up));
    let shell = |pid: u32| programs::is_shell(&procs, pid);
    let named = |pid: u32| programs::is_service(&procs, pid) && programs::own_console(&procs, pid);
    let mut found: Vec<u32> = (serving.into_iter())
        .filter_map(|pid| match named(pid) {
            true => Some(pid),
            false => service(pid, up, shell, programs::detached),
        })
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// Kuai 自己的程序：常驻进程和它起的插件。别的终端里的程序往上先数到终端托管进程，不算。
fn own(procs: &Procs, pid: u32) -> bool {
    let mut at = Some(pid);
    for _ in 0..12 {
        let Some(pid) = at else { return false };
        if programs::is_kuaid(procs, pid) {
            return !programs::process_args(pid)
                .iter()
                .any(|arg| arg == "--pty-host");
        }
        at = programs::parent(procs, pid);
    }
    false
}

/// 监听着的 `pid` 是哪个后台服务的：往上找最近的、脱离了终端的那个，它上面紧挨着的也脱离了就再往上。
/// 先碰到 shell 的是终端里的命令，不是服务。
fn service(
    pid: u32,
    up: impl Fn(u32) -> Option<u32>,
    shell: impl Fn(u32) -> bool,
    detached: impl Fn(u32) -> bool,
) -> Option<u32> {
    let mut at = Some(pid).filter(|pid| !shell(*pid))?;
    while !detached(at) {
        at = up(at).filter(|pid| !shell(*pid))?;
    }
    while let Some(above) = up(at).filter(|pid| !shell(*pid) && detached(*pid)) {
        at = above;
    }
    Some(at)
}

/// 监听的口，或者一条连接在这一头的样子。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Socket {
    pid: u32,
    listening: bool,
    local: ([u8; 16], u16),
    remote: ([u8; 16], u16),
}

/// `inside` 里听着口、有 `outside` 的程序连着的。另一头查不到是谁的（别的电脑）也算。
fn serving(
    sockets: &[Socket],
    inside: impl Fn(u32) -> bool,
    outside: impl Fn(u32) -> bool,
) -> Vec<u32> {
    let mut found = Vec::new();
    for socket in sockets.iter().filter(|s| !s.listening && inside(s.pid)) {
        let accepted = (sockets.iter())
            .any(|s| s.listening && s.pid == socket.pid && s.local.1 == socket.local.1);
        let peer = (sockets.iter())
            .find(|s| !s.listening && (s.local, s.remote) == (socket.remote, socket.local));
        if accepted && peer.is_none_or(|s| outside(s.pid)) && !found.contains(&socket.pid) {
            found.push(socket.pid);
        }
    }
    found
}

/// 现在有哪些进程在听着口。
pub fn listening() -> HashSet<u32> {
    let sockets = connections().into_iter();
    sockets.filter(|s| s.listening).map(|s| s.pid).collect()
}

/// 在听着的口：端口、是不是只听回环地址、哪个进程。同一个进程在几个地址上听的是几项。
pub fn listeners() -> Vec<(u16, bool, u32)> {
    let loopback = |address: [u8; 16]| {
        let address = std::net::Ipv6Addr::from(address);
        (address.to_ipv4_mapped()).map_or(address.is_loopback(), |v4| v4.is_loopback())
    };
    (connections().into_iter())
        .filter(|s| s.listening)
        .map(|s| (s.local.1, loopback(s.local.0), s.pid))
        .collect()
}

/// 现在监听着的口和连着的 TCP 连接。
fn connections() -> Vec<Socket> {
    const IPV4: u32 = 2;
    const IPV6: u32 = 23;
    // 端口在低 16 位，网络字节序
    let port = |raw: u32| u16::from_be(raw as u16);
    let state = |raw: u32| match raw as i32 {
        MIB_TCP_STATE_LISTEN => Some(true),
        MIB_TCP_STATE_ESTAB => Some(false),
        _ => None,
    };
    // 和 IPv6 的写成一样长：`::ffff:a.b.c.d`
    let mapped = |raw: u32| {
        std::net::Ipv4Addr::from(raw.to_ne_bytes())
            .to_ipv6_mapped()
            .octets()
    };
    let mut all: Vec<Socket> = (table::<MIB_TCPROW_OWNER_PID>(IPV4).iter())
        .filter_map(|row| {
            Some(Socket {
                pid: row.dwOwningPid,
                listening: state(row.dwState)?,
                local: (mapped(row.dwLocalAddr), port(row.dwLocalPort)),
                remote: (mapped(row.dwRemoteAddr), port(row.dwRemotePort)),
            })
        })
        .collect();
    all.extend(
        (table::<MIB_TCP6ROW_OWNER_PID>(IPV6).iter()).filter_map(|row| {
            Some(Socket {
                pid: row.dwOwningPid,
                listening: state(row.dwState)?,
                local: (row.ucLocalAddr, port(row.dwLocalPort)),
                remote: (row.ucRemoteAddr, port(row.dwRemotePort)),
            })
        }),
    );
    all
}

/// 系统的一张 TCP 表：开头是一个 u32 的行数，后面是一行行的 `Row`。读不出来是空的。
fn table<Row: Copy>(family: u32) -> Vec<Row> {
    let mut size = 0u32;
    // 要多大先问一遍；问完到读之间可能又多了几条：不够再来
    for _ in 0..8 {
        let mut buf = vec![0u32; (size as usize).div_ceil(4)];
        // SAFETY: 缓冲区和它的长度如实给了
        let status = unsafe {
            GetExtendedTcpTable(
                buf.as_mut_ptr().cast(),
                &mut size,
                0,
                family,
                TCP_TABLE_OWNER_PID_ALL,
                0,
            )
        };
        const TOO_SMALL: u32 = 122;
        match status {
            0 if buf.len() > 1 => {
                let room = (buf.len() - 1) * 4 / size_of::<Row>();
                let count = (buf[0] as usize).min(room);
                // SAFETY: 两种行都只有 u32 和字节数组，按 4 个字节对齐；行数不超过缓冲区
                return unsafe { std::slice::from_raw_parts(buf[1..].as_ptr().cast(), count) }
                    .to_vec();
            }
            TOO_SMALL => size += 1024,
            _ => break,
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(last: u8, port: u16) -> ([u8; 16], u16) {
        let ip = std::net::Ipv4Addr::new(127, 0, 0, last).to_ipv6_mapped();
        (ip.octets(), port)
    }

    /// `server` 在 `port` 听着，`clients` 各连了一条；两头都在表里。
    fn talk(server: u32, port: u16, clients: &[u32]) -> Vec<Socket> {
        let socket = |pid, listening, local, remote| Socket {
            pid,
            listening,
            local,
            remote,
        };
        let mut all = vec![socket(server, true, at(1, port), at(0, 0))];
        for (i, client) in clients.iter().enumerate() {
            let far = at(1, 50_000 + port % 1000 + i as u16);
            all.push(socket(server, false, at(1, port), far));
            all.push(socket(*client, false, far, at(1, port)));
        }
        all
    }

    #[test]
    fn 有外面的程序连着的才算() {
        // 100 以内是终端里的，300 以上是 Kuai 自己的
        let used =
            |sockets: &[Socket]| serving(sockets, |pid| pid < 100, |pid| (100..300).contains(&pid));
        assert_eq!(used(&talk(1, 80, &[])), Vec::<u32>::new());
        assert_eq!(used(&talk(1, 80, &[2, 3])), Vec::<u32>::new());
        assert_eq!(used(&talk(1, 80, &[2, 300])), Vec::<u32>::new());
        assert_eq!(used(&talk(1, 80, &[2, 300, 200, 201])), [1]);
        // 外面的服务，里面的去连它
        assert_eq!(used(&talk(200, 80, &[1])), Vec::<u32>::new());
        // 另一头不在表里：别的电脑连着
        let mut far = talk(1, 80, &[200]);
        far.retain(|socket| socket.pid != 200);
        assert_eq!(used(&far), [1]);
    }

    #[test]
    fn 哪个是服务_看守和它起的一起_shell_里的命令不算() {
        // 进程号和父进程：1 是终端的 shell，2 是 AI 程序，3 是它起的 MCP
        let up = |pid: u32| {
            let parents = [
                (2, 1),
                (3, 2),
                (4, 3),
                (5, 4),
                (6, 5),
                (7, 2),
                (8, 7),
                (9, 8),
                (10, 9),
            ];
            (parents.iter().find(|(at, _)| *at == pid)).map(|(_, up)| *up)
        };
        let shell = |pid: u32| [1, 7, 8].contains(&pid);
        // MCP 起的：4 看守、5 服务都脱离了终端，6 是服务起的，有自己的控制台
        let detached = |pid: u32| [4, 5, 7].contains(&pid);
        assert_eq!(service(5, up, shell, detached), Some(4));
        assert_eq!(service(6, up, shell, detached), Some(4));
        // AI 的后台命令：7 是没有控制台的 bash，8 是它里面真的 bash，9、10 是开发服务器
        assert_eq!(service(10, up, shell, detached), None);
        assert_eq!(service(9, up, shell, detached), None);
        // 命令里起的程序自己脱离了终端：是服务
        assert_eq!(service(10, up, shell, |pid| pid == 9), Some(9));
        // 没有一个脱离了终端的
        assert_eq!(service(3, up, shell, detached), None);
        assert_eq!(service(1, up, shell, detached), None);
    }

    #[test]
    fn 读得出自己的连接() {
        for host in ["127.0.0.1", "::1"] {
            let Ok(listener) = std::net::TcpListener::bind((host, 0)) else {
                continue;
            };
            let port = listener.local_addr().unwrap().port();
            // 代理软件的虚拟网卡可能不让连 ::1
            let Ok(_client) = std::net::TcpStream::connect((host, port)) else {
                assert_eq!(host, "::1");
                continue;
            };
            let _server = listener.accept().unwrap();
            let mine: Vec<Socket> = (connections().into_iter())
                .filter(|s| s.pid == std::process::id())
                .filter(|s| s.local.1 == port || s.remote.1 == port)
                .collect();
            assert_eq!(mine.iter().filter(|s| s.listening).count(), 1, "{host}");
            assert_eq!(mine.iter().filter(|s| !s.listening).count(), 2, "{host}");
            // 两头都是自己的，不算外面的连着
            let me = |pid: u32| pid == std::process::id();
            assert_eq!(serving(&mine, me, |pid| !me(pid)), Vec::<u32>::new());
        }
    }
}
