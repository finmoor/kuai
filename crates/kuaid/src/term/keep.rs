//! 终端持有进程（`kuaid --pty-keep`，Linux）：一个终端一个，手里拿着伪终端主端的一份副本，什么也不读。
//!
//! 为什么要它：Linux 上所有终端都开在常驻进程里。常驻进程意外退出（被强杀、崩溃、被系统因为内存
//! 杀掉）时，主端的描述符跟着关掉，shell 收到挂断，会话全没了。有了它，主端还有人拿着：shell 照常跑，
//! 这段时间的输出留在伪终端里；新的常驻进程起来后从它这里把主端要回去（[`collect`]），接着管。
//!
//! 和 Windows 上的托管进程（`term::host`）不同，它不转发输出：常驻进程照旧直接读写主端，平时的路径
//! 一点不变，升级换程序（`exec`）也照旧把主端的描述符带过去。它只在常驻进程没了的时候起作用。
//!
//! - 启动：常驻进程开好伪终端和 shell 以后起它（[`start`]），命令行上给主端的描述符号；会话的说明
//!   （[`Card`]）写在 `~/.kuai/run/pty/<shell 的进程号>.json`。它先在 `<进程号>.sock` 上听好，再分身
//!   脱离常驻进程（自己一个会话，由 init 收养），所以 [`start`] 返回时套接字已经在了。
//! - 交出主端：连上来的（只认本人）收到一个字节的版本号，附带主端的描述符（`SCM_RIGHTS`）。
//! - 退出：shell 没了（进程号不在了、成了僵尸、号被别的进程用了），删掉两个文件退出。常驻进程叫停、
//!   结束会话都是让 shell 退出，它跟着走；它自己不结束任何程序。
//!
//! 和常驻进程之间的约定（两个文件、交出主端的那一条消息）只加不改：它可能是旧版本留下来的。

use std::fs::OpenOptions;
use std::io::Write as _;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

/// 命令行上的标记：`kuaid --pty-keep <文件名前缀> <主端的描述符号>`
pub const FLAG: &str = "--pty-keep";
/// 交出主端时那一个字节
const VERSION: u8 = 1;
/// 隔这么久看一次 shell 还在不在
const CHECK_MS: i32 = 1000;

/// 一个终端的说明：新的常驻进程照它把会话登记回去。
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Card {
    /// 会话的编号（`t3`）
    pub id: String,
    /// 客户端起的名字（仓库路径）
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub cwd: String,
    /// 会话什么时候开的（1970 年以来的秒数）
    #[serde(default)]
    pub created: u64,
    /// shell 的进程号
    pub pid: i32,
    /// shell 的启动时刻（`/proc/<pid>/stat` 的第 22 项）：进程号被别的进程重用时认得出来；0 是不知道
    #[serde(default)]
    pub started: u64,
}

/// 运行目录里放这些文件的地方。
pub fn dir(run: &Path) -> PathBuf {
    run.join("pty")
}

/// `<目录>/<进程号>`：后面加 `.json` 是说明，加 `.sock` 是套接字。
fn base(dir: &Path, pid: i32) -> PathBuf {
    dir.join(pid.to_string())
}

fn with_ext(base: &Path, ext: &str) -> PathBuf {
    let mut name = base.as_os_str().to_owned();
    name.push(".");
    name.push(ext);
    PathBuf::from(name)
}

/// 这个 shell 已经有持有进程了（升级接过来的会话看这个，没有的补一个）。
pub fn has(dir: &Path, pid: i32) -> bool {
    with_ext(&base(dir, pid), "json").is_file()
}

/// `/proc/<pid>/stat` 里的状态（`R`、`S`、`Z`……）和启动时刻。进程不在了是 None。
pub fn stat(pid: i32) -> Option<(char, u64)> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // 第 2 项是括号里的程序名，里面可能有空格、括号：从最后一个右括号往后数
    let rest = &text[text.rfind(')')? + 1..];
    let mut fields = rest.split_whitespace();
    // 第 3 项是状态，第 22 项是启动时刻
    let state = fields.next()?.chars().next()?;
    let started = fields.nth(18)?.parse().ok()?;
    Some((state, started))
}

/// 进程还在跑：在、不是僵尸；`started` 不是 0 的还要启动时刻对得上（不是号被重用了）。
pub fn alive(pid: i32, started: u64) -> bool {
    match stat(pid) {
        Some((state, at)) => !matches!(state, 'Z' | 'X' | 'x') && (started == 0 || at == started),
        None => false,
    }
}

/// 常驻进程这边：给开好的终端起一个持有进程。`master` 是伪终端的主端，`card.started` 这里填。
/// 返回时它已经在听了。
pub fn start(dir: &Path, master: RawFd, mut card: Card) -> Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .with_context(|| format!("无法创建 {}", dir.display()))?;
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    card.started = stat(card.pid).map_or(0, |(_, started)| started);
    let base = base(dir, card.pid);
    let card_path = with_ext(&base, "json");
    // 先写临时文件再改名：新的常驻进程不会读到半个
    let temp = with_ext(&base, "json.tmp");
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(&temp)
        .with_context(|| format!("无法写入 {}", temp.display()))?;
    serde_json::to_writer(&mut file, &card)?;
    file.write_all(b"\n")?;
    drop(file);
    std::fs::rename(&temp, &card_path)?;

    let exe = crate::exe().context("无法确定 kuaid 路径")?;
    let mut cmd = Command::new(exe);
    cmd.arg(FLAG)
        .arg(&base)
        .arg(master.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: 闭包在 fork 之后、exec 之前的子进程里跑，只改这一个描述符的标记：让主端带进新程序
    unsafe {
        cmd.pre_exec(move || {
            if libc::fcntl(master, libc::F_SETFD, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    // 它听好以后分身，前面这个马上退出：等的就是这一下
    let started = cmd.status();
    let listening = with_ext(&base, "sock").exists();
    match started {
        Ok(status) if status.success() && listening => Ok(()),
        // 被别处收走了退出码（不该有）：套接字在就算起来了
        Err(_) if listening => Ok(()),
        other => {
            let _ = std::fs::remove_file(&card_path);
            bail!("终端持有进程没有起来：{other:?}")
        }
    }
}

/// 一个持有进程交回来的终端。
pub struct Kept {
    pub card: Card,
    pub master: OwnedFd,
}

/// 常驻进程这边，新起来时：把上一个常驻进程留下的终端都要回来。shell 已经没了的、持有进程已经没了的，
/// 把文件删掉。
pub fn collect(dir: &Path) -> Vec<Kept> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut kept = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let card = std::fs::read(&path)
            .ok()
            .and_then(|text| serde_json::from_slice::<Card>(&text).ok());
        let Some(card) = card else {
            crate::daemon::log(&format!(
                "Removing unreadable terminal owner metadata: {}",
                path.display()
            ));
            let _ = std::fs::remove_file(&path);
            continue;
        };
        let base = base(dir, card.pid);
        let forget = || {
            let _ = std::fs::remove_file(with_ext(&base, "json"));
            let _ = std::fs::remove_file(with_ext(&base, "sock"));
        };
        if !alive(card.pid, card.started) {
            forget();
            continue;
        }
        match fetch(&with_ext(&base, "sock")) {
            Ok(master) => kept.push(Kept { card, master }),
            Err(err) => {
                crate::daemon::log(&format!(
                    "Could not reattach to terminal {} through its owner: {err:#}",
                    card.id
                ));
                forget();
            }
        }
    }
    kept.sort_by(|a, b| a.card.id.cmp(&b.card.id));
    kept
}

/// 连上持有进程，要回主端。
fn fetch(socket: &Path) -> Result<OwnedFd> {
    let stream = UnixStream::connect(socket).context("连不上")?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let (version, master) = recv_fd(stream.as_raw_fd()).context("没收到主端")?;
    if version != VERSION {
        bail!("持有进程的版本不认识：{version}");
    }
    Ok(master)
}

/// `kuaid --pty-keep <文件名前缀> <主端的描述符号>` 的入口：持有进程本身。
pub fn run(base: &str, fd: &str) -> Result<()> {
    let base = PathBuf::from(base);
    let master: RawFd = fd.parse().context("主端的描述符号无效")?;
    // SAFETY: 只是查这个描述符在不在
    if unsafe { libc::fcntl(master, libc::F_GETFD) } < 0 {
        bail!("没有带来主端");
    }
    super::pty::set_cloexec(master, true);
    close_others(master);
    let card_path = with_ext(&base, "json");
    let card: Card = serde_json::from_slice(&std::fs::read(&card_path)?)?;
    let socket = with_ext(&base, "sock");
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket)?;
    let _ = std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600));
    // 分身：常驻进程等着的这个马上退出；分出来的自己一个会话，由 init 收养，常驻进程没了也不受影响。
    // 这时只有一个线程，fork 是安全的
    // SAFETY: 见上
    match unsafe { libc::fork() } {
        -1 => bail!(std::io::Error::last_os_error()),
        0 => {}
        // SAFETY: 父进程什么都不用收拾，直接退出
        _ => unsafe { libc::_exit(0) },
    }
    // SAFETY: 只改这个进程自己的会话、信号处理
    unsafe {
        libc::setsid();
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
        libc::signal(libc::SIGINT, libc::SIG_IGN);
    }
    listener.set_nonblocking(true)?;
    while alive(card.pid, card.started) {
        if !readable(listener.as_raw_fd(), CHECK_MS) {
            continue;
        }
        while let Ok((stream, _)) = listener.accept() {
            let _ = stream.set_nonblocking(false);
            if crate::daemon::same_user(&stream) {
                let _ = send_fd(stream.as_raw_fd(), master);
            }
        }
    }
    // 文件只删自己的：说明还是这个 shell 的才删
    let ours = std::fs::read(&card_path)
        .ok()
        .and_then(|text| serde_json::from_slice::<Card>(&text).ok())
        .is_some_and(|now| now.pid == card.pid && now.started == card.started);
    if ours {
        let _ = std::fs::remove_file(&socket);
        let _ = std::fs::remove_file(&card_path);
    }
    Ok(())
}

/// 除了标准输入输出和主端，从常驻进程那里带过来的描述符都关掉（不该有，稳妥起见）。
fn close_others(keep: RawFd) {
    let Ok(entries) = std::fs::read_dir("/proc/self/fd") else {
        return;
    };
    let fds: Vec<RawFd> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .collect();
    for fd in fds {
        if fd > 2 && fd != keep {
            // SAFETY: 这时只有一个线程，没有别人在用这些描述符；读目录用的那个已经关了，再关一次没事
            unsafe { libc::close(fd) };
        }
    }
}

fn readable(fd: RawFd, timeout_ms: i32) -> bool {
    let mut poll = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: 只给了一个 pollfd，数量如实
    unsafe { libc::poll(&mut poll, 1, timeout_ms) > 0 && poll.revents & libc::POLLIN != 0 }
}

/// 发一个字节的版本号，附带描述符 `fd`。
fn send_fd(socket: RawFd, fd: RawFd) -> std::io::Result<()> {
    let mut byte = [VERSION];
    let mut iov = libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    };
    // SAFETY: 只算大小
    let space = unsafe { libc::CMSG_SPACE(size_of::<RawFd>() as u32) } as usize;
    // 用 u64 的数组保证对齐
    let mut control = vec![0u64; space.div_ceil(8)];
    // SAFETY: msghdr 全零是合法初值（musl 上有填充字段）；下面填的指针都指向活着的缓冲区，
    // CMSG_FIRSTHDR 在 control 够大时不会是空指针
    unsafe {
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = control.as_mut_ptr().cast();
        msg.msg_controllen = space as _;
        let cmsg = libc::CMSG_FIRSTHDR(&msg);
        (*cmsg).cmsg_level = libc::SOL_SOCKET;
        (*cmsg).cmsg_type = libc::SCM_RIGHTS;
        (*cmsg).cmsg_len = libc::CMSG_LEN(size_of::<RawFd>() as u32) as _;
        std::ptr::write_unaligned(libc::CMSG_DATA(cmsg).cast::<RawFd>(), fd);
        if libc::sendmsg(socket, &msg, libc::MSG_NOSIGNAL) < 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

/// 收 [`send_fd`] 发的：版本号和描述符（收到的描述符带着 `FD_CLOEXEC`）。
fn recv_fd(socket: RawFd) -> std::io::Result<(u8, OwnedFd)> {
    let mut byte = [0u8];
    let mut iov = libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    };
    // SAFETY: 只算大小
    let space = unsafe { libc::CMSG_SPACE(size_of::<RawFd>() as u32) } as usize;
    let mut control = vec![0u64; space.div_ceil(8)];
    // SAFETY: 同 send_fd；内核填的控制消息按它说的长度读，只取 SCM_RIGHTS 的第一个描述符
    unsafe {
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = control.as_mut_ptr().cast();
        msg.msg_controllen = space as _;
        let got = libc::recvmsg(socket, &mut msg, libc::MSG_CMSG_CLOEXEC);
        if got < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if got == 0 {
            return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
        }
        let mut cmsg = libc::CMSG_FIRSTHDR(&msg);
        while !cmsg.is_null() {
            if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                let fd = std::ptr::read_unaligned(libc::CMSG_DATA(cmsg).cast::<RawFd>());
                return Ok((byte[0], OwnedFd::from_raw_fd(fd)));
            }
            cmsg = libc::CMSG_NXTHDR(&msg, cmsg);
        }
    }
    Err(std::io::Error::other("没有附带描述符"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 自己的进程看得到状态和启动时刻_不在的进程没有() {
        let pid = std::process::id() as i32;
        let (state, started) = stat(pid).expect("自己的 /proc/self/stat");
        assert_ne!(state, 'Z');
        assert!(started > 0);
        assert!(alive(pid, started));
        assert!(alive(pid, 0), "不知道启动时刻的只看在不在");
        assert!(!alive(pid, started + 1), "启动时刻对不上：号被别的进程用了");
        // 进程号上限以外的号
        assert!(!alive(i32::MAX, 0));
    }

    #[test]
    fn 描述符经套接字传过去_收到的是同一个文件() {
        let (a, b) = UnixStream::pair().unwrap();
        let dir = crate::files::tests::TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let path = dir.0.join("x");
        std::fs::write(&path, b"hello").unwrap();
        let file = std::fs::File::open(&path).unwrap();
        send_fd(a.as_raw_fd(), file.as_raw_fd()).unwrap();
        let (version, got) = recv_fd(b.as_raw_fd()).unwrap();
        assert_eq!(version, VERSION);
        let mut text = String::new();
        std::io::Read::read_to_string(&mut std::fs::File::from(got), &mut text).unwrap();
        assert_eq!(text, "hello");
    }

    #[test]
    fn 说明写出去读得回来_缺字段的也读得了() {
        let card = Card {
            id: "t7".into(),
            key: "/repo".into(),
            cwd: "/repo".into(),
            created: 1_700_000_000,
            pid: 4321,
            started: 99,
        };
        let text = serde_json::to_string(&card).unwrap();
        assert_eq!(serde_json::from_str::<Card>(&text).unwrap(), card);
        let old: Card = serde_json::from_str(r#"{"id":"t1","pid":5,"later":true}"#).unwrap();
        assert_eq!((old.id.as_str(), old.pid, old.started), ("t1", 5, 0));
        assert_eq!(
            with_ext(&base(Path::new("/run/pty"), 5), "sock"),
            Path::new("/run/pty/5.sock")
        );
    }
}
