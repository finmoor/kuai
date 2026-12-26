//! 终端托管进程（`kuaid --pty-host`，只有 Windows 上有）：一个终端一个，拿着伪控制台和里面的 shell。
//!
//! 为什么要它：Linux 上常驻进程升级是原地换程序（`exec`），伪终端的文件描述符留着，终端不断。
//! Windows 没有 `exec`，常驻进程一换终端就没了。所以把伪控制台放在这个小进程里：常驻进程升级时
//! 只是和它断开，新的常驻进程再连上来，里面的程序不受影响。
//!
//! 它活得比常驻进程的这一版久，和常驻进程之间的约定（[`wire`]）只加不改。
//!
//! - 启动：它不继承常驻进程的任何句柄（见 `crate::win`），启动参数放在一个文件里
//!   （[`Launch`]，命令行上给路径，读完就删）；它开好伪控制台和监听口，把回答（[`Launched`]）
//!   写到旁边的 [`answer_path`] 里。
//! - 连接：只听 127.0.0.1 的一个随机端口，连上来先交口令（[`wire::greeting`]）。同一时间只认最新的
//!   那条连接。
//! - 输出：程序的输出一块块发给连着的常驻进程；没有连着的就留在手里等，不丢。常驻进程升级前发
//!   「先停一下」，它回「停好了」之后不再发，直到「接着发」或者新的连接。
//! - 没人管：常驻进程意外退出后，新起来的照说明（`term::card`）连回来，说从第几个字节起没画
//!   （[`wire::rewind`]），这里把留着的那段（[`KEEP`]）补发给它，画面一个字不差。说明还在就等
//!   [`ABANDONED`]，没有说明的等 [`ORPHAN`]，之后结束里面的程序，自己退出。

use crate::sync::{CondvarExt as _, LockExt as _};
use fr_core::i18n::{Lang, tr};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

use super::Size;
use super::conpty::Console;

/// 没有常驻进程连着这么久，就当它不会回来了
const ORPHAN: Duration = Duration::from_secs(60);
/// 说明还在的（新的常驻进程接得回来），等这么久：没有客户端连上来，就没有人把常驻进程再起起来
const ABANDONED: Duration = Duration::from_secs(12 * 3600);
/// 发出去的输出留着最近这么多，常驻进程意外退出后补发用。画面每 30 秒存一次，要够这么久的
const KEEP: usize = 1 << 20;
/// 补发时留着的不够了，从头几个换行后面起：不从一条转义序列、一个字的中间开始
const SKIP: usize = 64 * 1024;
/// 让程序结束（关掉伪控制台）以后等这么久，还不退就强杀
const KILL_GRACE: Duration = Duration::from_secs(2);

/// 回答写在哪：启动参数的文件名后面加 `.out`。
pub fn answer_path(launch: &Path) -> PathBuf {
    let mut name = launch.as_os_str().to_owned();
    name.push(".out");
    PathBuf::from(name)
}

/// 常驻进程给托管进程的启动参数（一个文件，里面是 JSON）。
#[derive(Serialize, Deserialize)]
pub struct Launch {
    /// 连上来要交的口令
    pub token: String,
    /// 程序和参数
    pub program: Vec<String>,
    pub cwd: String,
    pub cols: u16,
    pub rows: u16,
    /// shell 的全部环境变量
    pub env: Vec<(String, String)>,
    /// 起不来时的原因用什么语言写（[`Lang::code`]）
    #[serde(default)]
    pub lang: String,
    /// 各终端的说明放在哪个目录（见 `term::card`）；空的是这个终端没有说明
    #[serde(default)]
    pub cards: String,
}

/// 托管进程的回答（一个文件，里面是 JSON）。
#[derive(Serialize, Deserialize, Default)]
pub struct Launched {
    /// 在 127.0.0.1 上听的端口
    #[serde(default)]
    pub port: u16,
    /// shell 的进程号
    #[serde(default)]
    pub pid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 认得 [`wire::rewind`]
    #[serde(default)]
    pub rewind: bool,
}

/// 常驻进程和托管进程之间的约定。只加不改：托管进程是旧版本留下来的，新的常驻进程要认得它。
///
/// 连上以后常驻进程先发一行 [`greeting`]（意外退出后重新接的发 [`rewind`]），之后两边都是一帧帧的：1 个字节的种类、
/// 4 个字节的长度（小端）、内容。不认得的种类跳过。
pub mod wire {
    use std::io::{Read, Write};

    /// 常驻进程 → 托管进程：用户敲的字
    pub const INPUT: u8 = 1;
    /// 改大小：列数、行数，各 2 个字节（小端）
    pub const RESIZE: u8 = 2;
    /// 结束里面的程序
    pub const KILL: u8 = 3;
    /// 先停一下：回 [`PAUSED`] 之后不再发输出
    pub const PAUSE: u8 = 4;
    /// 接着发
    pub const RESUME: u8 = 5;

    /// 托管进程 → 常驻进程：程序的输出
    pub const OUTPUT: u8 = 1;
    /// 程序结束了：1 个字节（有没有退出码）加 4 个字节的退出码（小端）
    pub const EXIT: u8 = 2;
    /// 停好了
    pub const PAUSED: u8 = 3;
    /// 回答 [`rewind`]，在补发的输出前面，见 [`Rewound`]
    pub const REWOUND: u8 = 4;

    /// 一帧的内容最长这么多，再长就是对面乱了
    pub const MAX_FRAME: usize = 1 << 20;

    pub fn greeting(token: &str) -> String {
        format!("KUAI-PTY 1 {token}\n")
    }

    /// 同 [`greeting`]，并且要从头数第 `from` 个字节起的输出，发过的也再发一遍；留着的不够了从最早的
    /// 起。先回一帧 [`REWOUND`]。
    pub fn rewind(token: &str, from: u64) -> String {
        format!("KUAI-PTY 2 {token} {from}\n")
    }

    /// 连接开头的那一行：口令对得上才有，里面是要不要从哪个字节起补发。
    pub fn parse_greeting(line: &str, token: &str) -> Option<Option<u64>> {
        if line == greeting(token) {
            return Some(None);
        }
        let from = line.strip_prefix("KUAI-PTY 2 ")?.strip_prefix(token)?;
        Some(Some(from.strip_prefix(' ')?.trim_end().parse().ok()?))
    }

    /// 接着补发哪一段：从第 `from` 个字节起的 `len` 个（各 8 个字节），终端现在的列数、行数（各 2 个
    /// 字节），都是小端。
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Rewound {
        pub from: u64,
        pub len: u64,
        pub cols: u16,
        pub rows: u16,
    }

    impl Rewound {
        pub fn payload(&self) -> Vec<u8> {
            let mut payload = self.from.to_le_bytes().to_vec();
            payload.extend(self.len.to_le_bytes());
            payload.extend(self.cols.to_le_bytes());
            payload.extend(self.rows.to_le_bytes());
            payload
        }

        pub fn parse(payload: &[u8]) -> Option<Rewound> {
            let u64_at = |at| {
                let bytes = payload.get(at..at + 8)?;
                Some(u64::from_le_bytes(bytes.try_into().ok()?))
            };
            let u16_at = |at| {
                let bytes = payload.get(at..at + 2)?;
                Some(u16::from_le_bytes(bytes.try_into().ok()?))
            };
            Some(Rewound {
                from: u64_at(0)?,
                len: u64_at(8)?,
                cols: u16_at(16)?,
                rows: u16_at(18)?,
            })
        }
    }

    pub fn write_frame(to: &mut impl Write, kind: u8, payload: &[u8]) -> std::io::Result<()> {
        let mut frame = Vec::with_capacity(5 + payload.len());
        frame.push(kind);
        frame.extend((payload.len() as u32).to_le_bytes());
        frame.extend(payload);
        to.write_all(&frame)
    }

    /// 读一帧；对面正常关了返回 `None`。
    pub fn read_frame(from: &mut impl Read) -> std::io::Result<Option<(u8, Vec<u8>)>> {
        let mut head = [0u8; 5];
        match from.read_exact(&mut head) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(err) => return Err(err),
        }
        let len = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
        if len > MAX_FRAME {
            return Err(std::io::Error::other("帧过长"));
        }
        let mut payload = vec![0u8; len];
        from.read_exact(&mut payload)?;
        Ok(Some((head[0], payload)))
    }

    pub fn exit_payload(code: Option<i32>) -> Vec<u8> {
        let mut payload = vec![u8::from(code.is_some())];
        payload.extend(code.unwrap_or(0).to_le_bytes());
        payload
    }

    pub fn parse_exit(payload: &[u8]) -> Option<i32> {
        match payload {
            [1, a, b, c, d, ..] => Some(i32::from_le_bytes([*a, *b, *c, *d])),
            _ => None,
        }
    }
}

/// 现在连着的常驻进程。
#[derive(Default)]
struct Link {
    stream: Option<TcpStream>,
    /// 第几条连接：旧连接的读线程退出时看得出自己是不是已经被换掉了
    generation: u64,
    paused: bool,
    /// 从什么时候起没人连着
    alone_since: Option<Instant>,
    sent: Sent,
}

/// 发出去的输出。
#[derive(Default)]
struct Sent {
    /// 最近的 [`KEEP`] 个字节
    tail: VecDeque<u8>,
    /// 一共多少个字节
    total: u64,
}

impl Sent {
    fn push(&mut self, bytes: &[u8]) {
        self.total += bytes.len() as u64;
        self.tail.extend(bytes);
        let extra = self.tail.len().saturating_sub(KEEP);
        self.tail.drain(..extra);
    }

    /// 从第 `from` 个字节起的，和实际从第几个起：留着的不够了从最早的起，对齐到一行的开头。
    fn since(&mut self, from: u64) -> (u64, &[u8]) {
        let first = self.total - self.tail.len() as u64;
        let tail = &*self.tail.make_contiguous();
        if let Some(skip) = from.checked_sub(first).filter(|_| from <= self.total) {
            return (from, &tail[skip as usize..]);
        }
        let head = &tail[..tail.len().min(SKIP)];
        let skip = match first {
            0 => 0,
            _ => (head.iter().position(|byte| *byte == b'\n')).map_or(0, |at| at + 1),
        };
        (first + skip as u64, &tail[skip..])
    }
}

struct Host {
    console: Console,
    /// 伪控制台现在的大小
    size: Mutex<Size>,
    /// 这个终端的说明（见 `term::card`）；没有的不多等
    card: Option<PathBuf>,
    link: Mutex<Link>,
    changed: Condvar,
    input: Sender<Vec<u8>>,
    /// 常驻进程说了结束：之后它走了就不用再等谁来收退出码
    killed: AtomicBool,
}

impl Host {
    /// 发一帧给常驻进程；没有连着（或者叫停了）就等。发不出去的换下一条连接重发，不丢。
    fn deliver(&self, kind: u8, payload: &[u8]) {
        let mut link = self.link.locked();
        loop {
            let ready = link.stream.is_some() && !(link.paused && kind == wire::OUTPUT);
            if !ready {
                // 是常驻进程让结束的，它又已经走了（叫停、退出）：没有人要这一帧了
                if link.stream.is_none() && self.killed.load(Ordering::Acquire) {
                    return;
                }
                link = self.changed.wait_locked(link);
                continue;
            }
            let stream = link.stream.as_mut().expect("刚看过");
            if wire::write_frame(stream, kind, payload).is_ok() {
                if kind == wire::OUTPUT {
                    link.sent.push(payload);
                }
                return;
            }
            // 这条连接坏了：等下一条
            self.drop_link(&mut link);
        }
    }

    fn drop_link(&self, link: &mut Link) {
        if let Some(stream) = link.stream.take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        link.paused = false;
        link.alone_since = Some(Instant::now());
        self.changed.notify_all();
    }

    /// 结束里面的程序：先关伪控制台（程序收到「窗口关了」），过一会儿还没退就强杀。
    fn kill(self: &Arc<Self>) {
        self.killed.store(true, Ordering::Release);
        self.forget();
        let host = self.clone();
        std::thread::spawn(move || {
            let closer = host.clone();
            std::thread::spawn(move || closer.console.close());
            if host
                .console
                .wait(Some(KILL_GRACE.as_millis() as u32))
                .is_none()
            {
                host.console.terminate();
            }
        });
    }

    /// 结束了，或者马上要结束：说明不要了。
    fn forget(&self) {
        if let Some(card) = &self.card {
            let _ = std::fs::remove_file(card);
        }
    }

    /// 没有常驻进程连着，等多久当它不会回来了。
    fn patience(&self) -> Duration {
        match self.card.as_ref().is_some_and(|card| card.is_file()) {
            true => ABANDONED,
            false => ORPHAN,
        }
    }

    /// 从第 `from` 个字节起补发给刚连上来的。
    fn rewind(&self, sent: &mut Sent, stream: &mut TcpStream, from: u64) -> std::io::Result<()> {
        let size = *self.size.locked();
        let (from, bytes) = sent.since(from);
        let head = wire::Rewound {
            from,
            len: bytes.len() as u64,
            cols: size.cols,
            rows: size.rows,
        };
        wire::write_frame(stream, wire::REWOUND, &head.payload())?;
        for part in bytes.chunks(wire::MAX_FRAME / 2) {
            wire::write_frame(stream, wire::OUTPUT, part)?;
        }
        Ok(())
    }

    /// 服务一条连上来的连接，直到它断开。
    fn serve(self: &Arc<Self>, mut stream: TcpStream, token: &str) {
        let _ = stream.set_nodelay(true);
        let Ok(mut reader) = stream.try_clone() else {
            return;
        };
        let Some(from) = greeted(&mut reader, token) else {
            return;
        };
        let generation = {
            let mut link = self.link.locked();
            if let Some(old) = link.stream.take() {
                let _ = old.shutdown(Shutdown::Both);
            }
            // 拿着锁补：之后的输出接在后面
            if let Some(from) = from
                && self.rewind(&mut link.sent, &mut stream, from).is_err()
            {
                self.drop_link(&mut link);
                return;
            }
            link.stream = Some(stream);
            link.generation += 1;
            link.paused = false;
            link.alone_since = None;
            self.changed.notify_all();
            link.generation
        };
        while let Ok(Some((kind, payload))) = wire::read_frame(&mut reader) {
            match kind {
                wire::INPUT => {
                    let _ = self.input.send(payload);
                }
                wire::RESIZE => {
                    // 照常驻进程给的：客户端报的它收过边了，临时改高的可以更高
                    if let [a, b, c, d, ..] = payload[..] {
                        let size = Size {
                            cols: u16::from_le_bytes([a, b]),
                            rows: u16::from_le_bytes([c, d]),
                        };
                        *self.size.locked() = size;
                        self.console.resize(size);
                    }
                }
                wire::KILL => self.kill(),
                wire::PAUSE => {
                    // 拿着锁回「停好了」：这之后发输出的线程看到 paused，不会再往这条连接上写
                    let mut link = self.link.locked();
                    if link.generation == generation {
                        link.paused = true;
                        let sent = link
                            .stream
                            .as_mut()
                            .is_some_and(|s| wire::write_frame(s, wire::PAUSED, &[]).is_ok());
                        if !sent {
                            self.drop_link(&mut link);
                        }
                    }
                }
                wire::RESUME => {
                    let mut link = self.link.locked();
                    if link.generation == generation {
                        link.paused = false;
                        self.changed.notify_all();
                    }
                }
                _ => {}
            }
        }
        let mut link = self.link.locked();
        if link.generation == generation && link.stream.is_some() {
            self.drop_link(&mut link);
        }
    }
}

/// 读连接开头的那一行（见 [`wire::parse_greeting`]）。一个字节一个字节地读，不多读后面的帧。
fn greeted(reader: &mut TcpStream, token: &str) -> Option<Option<u64>> {
    let _ = reader.set_read_timeout(Some(Duration::from_secs(5)));
    let longest = wire::rewind(token, u64::MAX).len();
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    while line.len() < longest {
        match reader.read(&mut byte) {
            Ok(1) => {
                line.push(byte[0]);
                if byte[0] == b'\n' {
                    break;
                }
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            _ => return None,
        }
    }
    let _ = reader.set_read_timeout(None);
    wire::parse_greeting(std::str::from_utf8(&line).ok()?, token)
}

/// `kuaid --pty-host <启动参数文件>` 的入口。
pub fn run(launch_path: &str) -> Result<()> {
    let launch_path = Path::new(launch_path);
    if let Some(dir) = launch_path.parent() {
        // 启动时没有继承到标准输出：出了错写到常驻进程的日志里
        crate::win::log_to(&dir.join("kuaid.log"));
    }
    // 不占着启动时所在的目录
    let _ = std::env::set_current_dir(crate::dirs::home_dir());
    // 我们是带着「新进程组」起来的，系统顺手把「不理 Ctrl+C」记在了我们身上，子进程会沿用：
    // 不改回来的话，终端里按 Ctrl+C 停不下正在跑的程序
    // SAFETY: 只是改这个进程的一个标记
    unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 0) };
    let text = std::fs::read_to_string(launch_path).context("读不到启动参数");
    // 里面有口令和环境变量，读完就删
    let _ = std::fs::remove_file(launch_path);
    let launch: Launch = serde_json::from_str(&text?).context("启动参数格式错误")?;
    if let Some(lang) = Lang::parse(&launch.lang) {
        fr_core::i18n::set_lang(lang);
    }
    let report = |launched: &Launched| {
        // 先写临时文件再改名：常驻进程不会读到半个
        let answer = answer_path(launch_path);
        let mut temp = answer.clone().into_os_string();
        temp.push(".tmp");
        if let Ok(text) = serde_json::to_string(launched) {
            let _ = std::fs::write(&temp, text).and_then(|()| std::fs::rename(&temp, &answer));
        }
    };
    let prepared = (|| -> Result<_> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).context(tr("无法打开监听端口"))?;
        let port = listener.local_addr()?.port();
        let size = Size::new(launch.cols, launch.rows);
        let (console, output, input) =
            Console::spawn(&launch.program, &launch.cwd, &launch.env, size)?;
        Ok((listener, port, console, output, input))
    })();
    let (listener, port, console, output, input) = match prepared {
        Ok(prepared) => prepared,
        Err(err) => {
            report(&Launched {
                error: Some(format!("{err:#}")),
                ..Default::default()
            });
            return Ok(());
        }
    };
    report(&Launched {
        port,
        pid: console.pid,
        error: None,
        rewind: true,
    });

    let (input_tx, input_rx) = mpsc::channel::<Vec<u8>>();
    let host = Arc::new(Host {
        size: Mutex::new(Size::new(launch.cols, launch.rows)),
        card: (!launch.cards.is_empty())
            .then(|| super::card::path(Path::new(&launch.cards), console.pid)),
        console,
        link: Mutex::new(Link {
            alone_since: Some(Instant::now()),
            ..Default::default()
        }),
        changed: Condvar::new(),
        input: input_tx,
        killed: AtomicBool::new(false),
    });

    // 用户敲的字：写可能卡住（程序不读输入），不能卡住读连接的线程
    std::thread::spawn(move || {
        let mut input: File = input;
        while let Ok(bytes) = input_rx.recv() {
            if input.write_all(&bytes).is_err() {
                break;
            }
        }
    });

    // shell 退出：关掉伪控制台，输出的那一头才读得到头
    let exit: Arc<Mutex<Option<i32>>> = Arc::default();
    {
        let (host, exit) = (host.clone(), exit.clone());
        std::thread::spawn(move || {
            let code = host.console.wait(None);
            *exit.locked() = code;
            host.console.close();
        });
    }

    // 程序的输出；读到头了报告退出码，然后退出
    {
        let (host, exit) = (host.clone(), exit.clone());
        std::thread::spawn(move || {
            let mut output: File = output;
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                match output.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => host.deliver(wire::OUTPUT, &buf[..n]),
                    Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            // 伪控制台关了才读得到头，这时退出码已经有了；稳妥起见再等一下
            let code = exit
                .locked()
                .or_else(|| host.console.wait(Some(KILL_GRACE.as_millis() as u32)));
            host.deliver(wire::EXIT, &wire::exit_payload(code));
            finish(&host);
        });
    }

    // 没人管太久：结束
    {
        let host = host.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(1));
                let alone = host.link.locked().alone_since;
                if alone.is_some_and(|since| {
                    since.elapsed() >= ORPHAN && since.elapsed() >= host.patience()
                }) {
                    host.forget();
                    host.console.terminate();
                    std::process::exit(0);
                }
            }
        });
    }

    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let (host, token) = (host.clone(), launch.token.clone());
        std::thread::spawn(move || host.serve(stream, &token));
    }
    Ok(())
}

/// 退出码送到了：结束剩下的程序，把连接好好关掉再退出。
fn finish(host: &Host) -> ! {
    host.forget();
    host.console.terminate();
    if let Some(stream) = host.link.locked().stream.take() {
        let _ = stream.shutdown(Shutdown::Write);
        // 等对面读完关掉
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut rest = [0u8; 256];
        let mut reader = &stream;
        while matches!(reader.read(&mut rest), Ok(n) if n > 0) {}
    }
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::{KEEP, Sent, wire};

    #[test]
    fn 帧写出去读得回来() {
        let mut bytes = Vec::new();
        wire::write_frame(&mut bytes, wire::OUTPUT, b"hello").unwrap();
        wire::write_frame(&mut bytes, wire::PAUSED, &[]).unwrap();
        wire::write_frame(&mut bytes, wire::EXIT, &wire::exit_payload(Some(-3))).unwrap();
        let mut reader = &bytes[..];
        assert_eq!(
            wire::read_frame(&mut reader).unwrap(),
            Some((wire::OUTPUT, b"hello".to_vec()))
        );
        assert_eq!(
            wire::read_frame(&mut reader).unwrap(),
            Some((wire::PAUSED, vec![]))
        );
        let (kind, payload) = wire::read_frame(&mut reader).unwrap().unwrap();
        assert_eq!((kind, wire::parse_exit(&payload)), (wire::EXIT, Some(-3)));
        assert_eq!(wire::read_frame(&mut reader).unwrap(), None);
        assert_eq!(wire::parse_exit(&wire::exit_payload(None)), None);
        let rewound = wire::Rewound {
            from: 1 << 40,
            len: 7,
            cols: 120,
            rows: 36,
        };
        let payload = rewound.payload();
        assert_eq!(wire::Rewound::parse(&payload), Some(rewound));
        assert_eq!(wire::Rewound::parse(&payload[..19]), None);
    }

    #[test]
    fn 开头那一行_口令对得上才认() {
        let parse = |line: &str| wire::parse_greeting(line, "abc");
        assert_eq!(parse(&wire::greeting("abc")), Some(None));
        assert_eq!(parse(&wire::rewind("abc", 77)), Some(Some(77)));
        for bad in [
            wire::greeting("abcd"),
            wire::rewind("ab", 7),
            wire::rewind("abcd", 7),
            "KUAI-PTY 2 abc\n".into(),
            "KUAI-PTY 2 abc x\n".into(),
            String::new(),
        ] {
            assert_eq!(parse(&bad), None, "{bad}");
        }
    }

    #[test]
    fn 补发从要的那个字节起_留着的不够了从一行的开头起() {
        let mut sent = Sent::default();
        sent.push(b"one\ntwo\n");
        assert_eq!(sent.since(0), (0, &b"one\ntwo\n"[..]));
        assert_eq!(sent.since(5), (5, &b"wo\n"[..]));
        assert_eq!(sent.since(8), (8, &b""[..]));
        // 对不上的（比发过的还多）：有多少给多少
        assert_eq!(sent.since(9), (0, &b"one\ntwo\n"[..]));
        let line = [b"x".repeat(99), b"\n".to_vec()].concat();
        for _ in 0..KEEP / 100 + 1 {
            sent.push(&line);
        }
        assert_eq!(sent.tail.len(), KEEP);
        let total = sent.total;
        let (from, bytes) = sent.since(5);
        assert_eq!(from + bytes.len() as u64, total);
        assert_eq!(bytes[..100], line);
        assert_eq!(sent.since(total - 3).1, b"xx\n");
    }
}
