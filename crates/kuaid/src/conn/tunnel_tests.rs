//! 通到别的主机的连接（握手带 `host`）：这台电脑的 kuaid 拨号，各个前端共用一条链路。
//!
//! 不经 ssh：起 ssh 的地方换成 [`FakeSsh`]，它自己演主机，主机上的 kuaid 是另一个 [`Shared`]。主机
//! 自己起 ssh 的地方（替别的电脑连它名下的主机）也是 [`FakeSsh`]，演的是再往后的一台。

use crate::sync::{CondvarExt as _, LockExt as _};
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::io::{self, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::time::Duration;

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::protocol::{self, DialFailure, ErrorCode, FailedAt, HostInfo, HostState, HostsInfo};
use fr_core::store::{Op, Server};
use serde_json::{Value, json};

use super::tests::{Client, wait_until};
use super::{Shared, serve};
use crate::dial::Runner;
use crate::dial::pipes::{Ctl, Pipes};
use crate::files::tests::{TempDir, spare_port};
use crate::term::tests::fake_registry;
use crate::workspaces::Workspaces;

/// 内存里的一根管子：容量有限（写满了等读的一头），能从外面关掉、掐断。假 ssh 的三根管子和前端的
/// 连接都用它：真的管子要等另一头关掉才读到结尾，演不了「进程被结束」「连接被挂断」。
struct Duct {
    state: Mutex<DuctState>,
    changed: Condvar,
    capacity: usize,
}

#[derive(Default)]
struct DuctState {
    bytes: VecDeque<u8>,
    /// 写的一头关了：读完剩下的就到头，再写出错
    closed: bool,
    /// 掐断了：读的马上到头，再写出错
    cut: bool,
}

struct DuctWriter(Arc<Duct>);
struct DuctReader(Arc<Duct>);

impl Duct {
    fn pair(capacity: usize) -> (DuctWriter, DuctReader) {
        let duct = Arc::new(Duct {
            state: Mutex::default(),
            changed: Condvar::new(),
            capacity,
        });
        (DuctWriter(duct.clone()), DuctReader(duct))
    }

    fn close(&self) {
        self.state.locked().closed = true;
        self.changed.notify_all();
    }

    fn cut(&self) {
        self.state.locked().cut = true;
        self.changed.notify_all();
    }

    /// 不经写的一头直接放进去（放不下也放）。
    fn feed(&self, bytes: &[u8]) {
        self.state.locked().bytes.extend(bytes);
        self.changed.notify_all();
    }
}

impl Write for DuctWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let duct = &self.0;
        let mut state = duct.state.locked();
        loop {
            if state.closed || state.cut {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            let room = duct.capacity.saturating_sub(state.bytes.len());
            if room > 0 {
                let count = room.min(buf.len());
                state.bytes.extend(&buf[..count]);
                duct.changed.notify_all();
                return Ok(count);
            }
            state = duct.changed.wait_locked(state);
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for DuctWriter {
    fn drop(&mut self) {
        self.0.close();
    }
}

impl Read for DuctReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let duct = &self.0;
        let mut state = duct.state.locked();
        loop {
            if state.cut || buf.is_empty() {
                return Ok(0);
            }
            if !state.bytes.is_empty() {
                let count = state.bytes.len().min(buf.len());
                let (first, second) = state.bytes.as_slices();
                let head = first.len().min(count);
                buf[..head].copy_from_slice(&first[..head]);
                buf[head..count].copy_from_slice(&second[..count - head]);
                state.bytes.drain(..count);
                duct.changed.notify_all();
                return Ok(count);
            }
            if state.closed {
                return Ok(0);
            }
            state = duct.changed.wait_locked(state);
        }
    }
}

impl Drop for DuctReader {
    fn drop(&mut self) {
        self.0.cut();
    }
}

/// 假的 ssh：不起进程，演的是 [`FakeHost`]。
struct FakeSsh(Arc<FakeHost>);

/// 一台主机：起的每个 ssh 在它上面登录、执行给的脚本。
struct FakeHost {
    /// 主机上的 kuaid
    remote: Arc<Shared>,
    /// 这台电脑的 kuaid：登录要密码时经它问前端（建好以后填）
    local: OnceLock<Weak<Shared>>,
    /// 起过的各个 ssh 在主机上执行的命令（只做转发的不算）
    runs: Mutex<Vec<String>>,
    /// 起过的各个只做转发的 ssh 的规则（`127.0.0.1:本机端口:localhost:主机上的端口`）
    forwards: Mutex<Vec<String>>,
    /// 接下来几次转发开不起来：本机的端口当作被占着
    no_forward: AtomicUsize,
    /// 起过的各个 ssh 连的地址
    targets: Mutex<Vec<String>>,
    /// 起过的各个 ssh 的参数
    options: Mutex<Vec<Vec<String>>>,
    /// 起过的各个 ssh
    sessions: Mutex<Vec<Arc<FakeCtl>>>,
    /// 装上去的 kuaid；没装是 None
    installed: Mutex<Option<Vec<u8>>>,
    /// 固定入口在（`~/.kuai/bin/kuai`：主机上装着哪一版，常驻进程起过）
    entry: AtomicBool,
    /// 入口的那一版是 2.1 的：没有 `hosts` 这项功能
    old: AtomicBool,
    /// 装了 kuaid，常驻进程没在跑（只连的才看它）
    stopped: AtomicBool,
    /// 它的常驻进程被人关闭了：带 `--start` 的脚本才启动
    closed: AtomicBool,
    /// `uname` 报的系统和架构
    platform: Mutex<String>,
    /// 是 Windows 主机：cmd 报的架构（`AMD64`）。None 是 Linux，cmd 的写法它跑不了
    windows: Mutex<Option<String>>,
    /// Windows 主机的 PATH 里有 Git 带的 sh：sh 的写法也跑得了
    sh: AtomicBool,
    /// `git --version` 的输出；None 是没装 git
    git: Mutex<Option<String>>,
    /// 登录要的密码；None 是用密钥，不问
    password: Mutex<Option<String>>,
    /// 问密码时说的那句话
    prompt: Mutex<String>,
    /// 问过几次密码
    asked: AtomicUsize,
    /// 一次登录里密码答错了最多问几次
    tries: AtomicUsize,
    /// 不答（取消了）也接着问：OpenSSH 先键盘交互再密码，取消了头一种，换第二种还会再问
    persist: AtomicBool,
    /// 登录上以后、脚本开口以前打印的（`.bashrc` 里的）
    greeting: Mutex<Vec<u8>>,
    /// 登录先卡着，放行了再往下
    held: Mutex<bool>,
    released: Condvar,
}

/// 假 ssh 的那个「进程」。
struct FakeCtl {
    /// 退出码；里面是 None：被结束的
    exit: Mutex<Option<Option<i32>>>,
    exited: Condvar,
    stdin: Arc<Duct>,
    stdout: Arc<Duct>,
    stderr: Arc<Duct>,
}

impl FakeCtl {
    /// 进程没了（只记头一次的退出码）：它那头的管子都关了。
    fn finish(&self, code: Option<i32>) {
        self.exit.locked().get_or_insert(code);
        self.exited.notify_all();
        self.stdin.cut();
        self.stdout.close();
        self.stderr.close();
    }

    fn exit(&self) -> Option<Option<i32>> {
        *self.exit.locked()
    }

    /// 连接断了：ssh 说一句 `said` 就退出。
    fn die(&self, said: &str) {
        self.stderr.feed(format!("{said}\n").as_bytes());
        self.finish(Some(255));
    }
}

impl Ctl for FakeCtl {
    fn kill(&self) {
        self.finish(None);
    }

    fn wait(&self) -> Option<i32> {
        let mut exit = self.exit.locked();
        loop {
            if let Some(code) = *exit {
                return code;
            }
            exit = self.exited.wait_locked(exit);
        }
    }
}

impl Runner for FakeSsh {
    fn spawn(&self, cmd: Command) -> Result<Pipes> {
        let host = self.0.clone();
        let text = |value: &OsStr| value.to_string_lossy().into_owned();
        let args: Vec<String> = cmd.get_args().map(text).collect();
        // 只做转发的：`-L 规则`，末尾是「-- 地址」，没有脚本
        let rule = (args.iter().position(|arg| arg == "-L")).map(|at| args[at + 1].clone());
        let tail = usize::from(rule.is_none());
        let script = match rule {
            Some(_) => String::new(),
            None => args.last().cloned().unwrap_or_default(),
        };
        // 命令的末尾是「-- 地址 脚本」
        let target = args.iter().rev().nth(tail).cloned().unwrap_or_default();
        host.targets.locked().push(target);
        host.options.locked().push(args.clone());
        // 不许问人的 ssh（BatchMode）要密码时直接失败
        let batch = args.iter().any(|arg| arg == "BatchMode=yes");
        let tag = (cmd.get_envs())
            .find(|(name, _)| *name == OsStr::new(fr_core::askpass::TAG_ENV))
            .and_then(|(_, value)| value.map(text));
        let (stdin_writer, stdin) = Duct::pair(1 << 20);
        let (stdout, stdout_reader) = Duct::pair(1 << 20);
        let (stderr, stderr_reader) = Duct::pair(1 << 16);
        let ctl = Arc::new(FakeCtl {
            exit: Mutex::new(None),
            exited: Condvar::new(),
            stdin: stdin.0.clone(),
            stdout: stdout.0.clone(),
            stderr: stderr.0.clone(),
        });
        match &rule {
            Some(rule) => host.forwards.locked().push(rule.clone()),
            None => host.runs.locked().push(script.clone()),
        }
        host.sessions.locked().push(ctl.clone());
        let process = ctl.clone();
        std::thread::spawn(move || {
            let login = (tag.as_deref(), batch);
            let run = (script.as_str(), rule.as_deref());
            let code = host.session(run, login, (stdin, stdout, stderr), &process);
            process.finish(Some(code));
        });
        Ok(Pipes {
            stdin: Box::new(stdin_writer),
            stdout: Box::new(stdout_reader),
            stderr: Box::new(stderr_reader),
            ctl,
        })
    }

    /// 密码转发算开着：要密码时照标记去问（见 [`FakeHost::session`]）。
    fn askpass_env(&self) -> Vec<(String, String)> {
        vec![("SSH_ASKPASS".into(), "fake-askpass".into())]
    }
}

impl FakeHost {
    /// 一个 ssh 从登录到退出，返回退出码。`rule`：只做转发的，它的规则。
    fn session(
        &self,
        (script, rule): (&str, Option<&str>),
        (tag, batch): (Option<&str>, bool),
        (mut stdin, mut stdout, mut stderr): (DuctReader, DuctWriter, DuctWriter),
        process: &FakeCtl,
    ) -> i32 {
        {
            let mut held = self.held.locked();
            while *held {
                // 卡着的时候被结束了
                if process.exit().is_some() {
                    return 255;
                }
                held = (self.released)
                    .wait_timeout_locked(held, Duration::from_millis(20))
                    .0;
            }
        }
        // 刚被结束就放行：进程已经没了，不再往下
        if process.exit().is_some() {
            return 255;
        }
        if let Some(password) = self.password.locked().clone() {
            let local = self.local.get().and_then(Weak::upgrade);
            let prompt = self.prompt.locked().clone();
            let mut passed = false;
            for _ in 0..self.tries.load(Ordering::SeqCst) {
                let answer = match (batch, tag, &local) {
                    (false, Some(tag), Some(local)) => {
                        self.asked.fetch_add(1, Ordering::SeqCst);
                        local.prompted(tag, &prompt).ok()
                    }
                    _ => None,
                };
                match answer {
                    Some(answer) if answer == password => {
                        passed = true;
                        break;
                    }
                    // 答错了再问
                    Some(_) => {}
                    // 不答（不许问人、取消了）：到此为止，或者换一种认证方式再问
                    None if self.persist.load(Ordering::SeqCst) => {}
                    None => break,
                }
            }
            if !passed {
                let _ = stderr.write_all(b"u@fake: Permission denied (publickey,password).\n");
                return 255;
            }
        }
        if let Some(rule) = rule {
            return self.forwarding(rule, &mut stderr, process);
        }
        // 脚本是 cmd 的写法还是 sh 的写法；主机跑不了这一种（登录上了，命令找不到）
        let cmd = script.starts_with("cmd ");
        let windows = self.windows.locked().clone();
        let runnable = match (&windows, cmd) {
            (None, true) => false,
            (Some(_), false) => self.sh.load(Ordering::SeqCst),
            _ => true,
        };
        if !runnable {
            let _ = stderr.write_all(b"command not found\n");
            return 127;
        }
        let platform = match (&windows, cmd) {
            (Some(arch), true) => format!("Windows {arch}"),
            _ => self.platform.locked().clone(),
        };
        let installed = self.installed.locked().is_some();
        let entry = self.entry.load(Ordering::SeqCst);
        let _ = stdout.write_all(&self.greeting.locked());
        if script.contains("git --version") {
            // 测试连接的脚本：只看。sh 找的是不带 .exe 的，Windows 主机上它找不到
            if let Some(git) = self.git.locked().as_deref() {
                let _ = writeln!(stdout, "{git}");
            }
            let seen = cmd || windows.is_none();
            let (found, linked) = (u8::from(installed && seen), u8::from(entry && seen));
            let _ = writeln!(stdout, "KUAID-MISSING {platform} {found} {linked}");
            return 0;
        }
        let attach = script.contains("--attach");
        if !attach && !script.contains("--connect") {
            // 安装脚本：标准输入里的就是 kuaid
            let mut kuaid = Vec::new();
            let _ = stdin.read_to_end(&mut kuaid);
            *self.installed.locked() = Some(kuaid);
            return 0;
        }
        // 经固定入口的那一条不挑版本
        let by_entry = script.contains("/.kuai/bin/kuai") || script.contains(r"\.kuai\bin ");
        let found = match by_entry {
            true => entry,
            false => installed,
        };
        if !found {
            let _ = writeln!(stdout, "KUAID-MISSING {platform}");
            return 0;
        }
        let _ = stdout.write_all(b"KUAID-START\n");
        if attach && self.old.load(Ordering::SeqCst) {
            let _ = stderr.write_all(b"error: unexpected argument '--attach' found\n");
            return 2;
        }
        if attach && self.stopped.load(Ordering::SeqCst) {
            let response = protocol::Response {
                error: Some(protocol::ApiError::new(
                    ErrorCode::NotFound,
                    tr("常驻进程未运行"),
                )),
                ..Default::default()
            };
            let _ = protocol::write_message(&mut stdout, &response, &[]);
            return 0;
        }
        if script.contains("--connect --start") {
            self.closed.store(false, Ordering::SeqCst);
        }
        if self.closed.load(Ordering::SeqCst) {
            let response = protocol::Response {
                error: Some(protocol::ApiError::closed()),
                ..Default::default()
            };
            let _ = protocol::write_message(&mut stdout, &response, &[]);
            return 0;
        }
        if by_entry && self.old.load(Ordering::SeqCst) {
            return Self::old_kuaid(stdin, stdout, process);
        }
        serve(&self.remote, stdin, stdout, || {});
        0
    }

    /// 2.1 的 kuaid：握手照答，没有 `hosts` 这项功能；之后不说话，到被结束为止。
    fn old_kuaid(stdin: DuctReader, mut stdout: DuctWriter, process: &FakeCtl) -> i32 {
        let mut reader = BufReader::new(stdin);
        let asked = protocol::read_message::<_, protocol::Request>(&mut reader);
        if let Ok(Some((request, _))) = asked {
            let hello = protocol::Hello {
                api: protocol::API,
                version: "2.1.0".into(),
                capabilities: vec![protocol::CAP_PROXY.into()],
                ..Default::default()
            };
            let response = protocol::Response {
                id: request.id,
                result: Some(json!(hello)),
                ..Default::default()
            };
            let _ = protocol::write_message(&mut stdout, &response, &[]);
        }
        while process.exit().is_none() {
            std::thread::sleep(Duration::from_millis(10));
        }
        255
    }

    /// 只做转发的 ssh 登录上以后：在本机的端口上听着，来的连接接到「主机上」的那个端口（就是这台
    /// 电脑的同一个端口），到被结束为止。
    fn forwarding(&self, rule: &str, stderr: &mut DuctWriter, process: &FakeCtl) -> i32 {
        let _ = stderr.write_all(b"Authenticated to fake ([127.0.0.1]:22) using \"none\".\n");
        let ports: Vec<u16> = (rule.split(':'))
            .filter_map(|part| part.parse().ok())
            .collect();
        let (listen, target) = (ports[0], ports[1]);
        let busy = (self.no_forward).try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
            left.checked_sub(1)
        });
        let bound = match busy {
            Ok(_) => None,
            Err(_) => TcpListener::bind(("127.0.0.1", listen)).ok(),
        };
        let Some(listener) = bound else {
            let said = format!(
                "bind [127.0.0.1]:{listen}: Address already in use\n\
                 channel_setup_fwd_listener_tcpip: cannot listen to port: {listen}\n\
                 Could not request local forwarding.\n"
            );
            let _ = stderr.write_all(said.as_bytes());
            return 255;
        };
        listener.set_nonblocking(true).unwrap();
        while process.exit().is_none() {
            let Ok((near, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            };
            let _ = near.set_nonblocking(false);
            // 主机上那个端口没人听：这条连接关掉
            if let Ok(far) = TcpStream::connect(("127.0.0.1", target)) {
                splice(near, far);
            }
        }
        255
    }

    fn runs(&self) -> Vec<String> {
        self.runs.locked().clone()
    }

    fn forwards(&self) -> Vec<String> {
        self.forwards.locked().clone()
    }

    fn targets(&self) -> Vec<String> {
        self.targets.locked().clone()
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    /// 最近起的那个 ssh。
    fn last(&self) -> Arc<FakeCtl> {
        self.sessions.locked().last().unwrap().clone()
    }

    /// 主机上已经装了 kuaid。
    fn install(&self) {
        *self.installed.locked() = Some(Vec::new());
    }

    fn require(&self, password: &str) {
        *self.password.locked() = Some(password.into());
    }

    fn hold(&self, held: bool) {
        *self.held.locked() = held;
        self.released.notify_all();
    }

    /// 主机上的 kuaid 现在有几条连接（链路自己的算一条，上面每个前端各一条）。
    fn conns(&self) -> usize {
        self.remote.conns.locked().len()
    }
}

/// 两条连接对接：一头来的写到另一头，一头读到头了另一头也不再写。
fn splice(a: TcpStream, b: TcpStream) {
    for (mut from, mut to) in [(a.try_clone().unwrap(), b.try_clone().unwrap()), (b, a)] {
        std::thread::spawn(move || {
            let _ = io::copy(&mut from, &mut to);
            let _ = to.shutdown(Shutdown::Write);
        });
    }
}

/// 三个 kuaid：这台电脑的（`local`）、主机上的（`host.remote`）、主机再往后一台上的
/// （`far.remote`）。本机名单里有一台主机 `s1`；主机的名单是空的，要连再往后那台的测试自己加
/// （[`World::list_far`]）。
struct World {
    dir: TempDir,
    local: Arc<Shared>,
    host: Arc<FakeHost>,
    /// 主机自己起的 ssh 连到的那台
    far: Arc<FakeHost>,
    /// 前端随带的安装包（握手时给）
    bundle: Value,
}

/// 一台主机，上面的 kuaid 是 `remote`。
fn fake_host(remote: Arc<Shared>) -> Arc<FakeHost> {
    Arc::new(FakeHost {
        remote,
        local: OnceLock::new(),
        runs: Mutex::default(),
        forwards: Mutex::default(),
        no_forward: AtomicUsize::new(0),
        targets: Mutex::default(),
        options: Mutex::default(),
        sessions: Mutex::default(),
        installed: Mutex::default(),
        entry: AtomicBool::new(false),
        old: AtomicBool::new(false),
        stopped: AtomicBool::new(false),
        closed: AtomicBool::new(false),
        platform: Mutex::new("Linux x86_64".into()),
        windows: Mutex::default(),
        sh: AtomicBool::new(true),
        git: Mutex::default(),
        password: Mutex::default(),
        prompt: Mutex::new("u@fake's password: ".into()),
        asked: AtomicUsize::new(0),
        tries: AtomicUsize::new(1),
        persist: AtomicBool::new(false),
        greeting: Mutex::default(),
        held: Mutex::new(false),
        released: Condvar::new(),
    })
}

/// `password_auth`：名单里那台主机用密码登录。
fn world(password_auth: bool) -> World {
    let dir = TempDir::new();
    for side in ["local", "remote", "far"] {
        std::fs::create_dir_all(dir.0.join(side)).unwrap();
    }
    let workspaces = |side: &str| Workspaces::new(dir.0.join(side).join("workspaces.json"));
    let far = fake_host(Shared::with_dirs(
        fake_registry().0,
        None,
        "8.8.8-far".into(),
        dir.0.join("far"),
        workspaces("far"),
    ));
    let remote = Shared::with_runner(
        fake_registry().0,
        "9.9.9-remote".into(),
        dir.0.join("remote"),
        workspaces("remote"),
        Box::new(FakeSsh(far.clone())),
    );
    // 再往后那台要密码时经主机的 kuaid 问它的客户端
    let _ = far.local.set(Arc::downgrade(&remote));
    let host = fake_host(remote);
    let local = Shared::with_runner(
        fake_registry().0,
        "1.0.0-local".into(),
        dir.0.join("local"),
        workspaces("local"),
        Box::new(FakeSsh(host.clone())),
    );
    let _ = host.local.set(Arc::downgrade(&local));
    let server = Server {
        id: "s1".into(),
        name: "测试主机".into(),
        destination: "u@fake".into(),
        password_auth,
        ..Default::default()
    };
    local.workspaces.apply(&[Op::AddServer { server }]).unwrap();
    let kuaid = dir.0.join("kuaid-linux");
    std::fs::write(&kuaid, b"fake-kuaid").unwrap();
    let bundle = json!({
        "build": "2.2.0-test",
        "kits": [{
            "os": "linux",
            "arch": "x86_64",
            "files": [{ "name": "kuaid", "path": kuaid }],
        }],
    });
    World {
        dir,
        local,
        host,
        far,
        bundle,
    }
}

impl World {
    /// 名单里的 `s1` 现在的设置。
    fn server(&self) -> Server {
        self.local.workspaces.get().server("s1").unwrap().clone()
    }

    /// 连主机 `s1` 的握手参数，加上 `extra` 里的。
    fn hello(&self, extra: Value) -> Value {
        let mut params = json!({ "api": protocol::API, "client": "test/1", "host": "s1" });
        for (key, value) in extra.as_object().into_iter().flatten() {
            params[key] = value.clone();
        }
        params
    }

    /// 主机的名单里加一台 `s2`（就是 `far`）。`password_auth`：它用密码登录。
    fn list_far(&self, password_auth: bool) {
        let server = Server {
            id: "s2".into(),
            name: "再往后一台".into(),
            destination: "u@far".into(),
            password_auth,
            ..Default::default()
        };
        let remote = &self.host.remote;
        remote
            .workspaces
            .apply(&[Op::AddServer { server }])
            .unwrap();
    }

    /// 连主机名下的 `s2` 的握手参数（带着安装包），加上 `extra` 里的。
    fn hello_far(&self, extra: Value) -> Value {
        let mut params = self.hello(extra);
        params["host"] = json!("s1>s2");
        params["bundle"] = self.bundle.clone();
        params
    }

    /// 一个前端：经内存里的管子连这台电脑的 kuaid。第二项：kuaid 把这条连接挂断了没有。
    fn front(&self) -> (Client, Arc<AtomicBool>) {
        let (to, requests) = Duct::pair(1 << 16);
        let (responses, from) = Duct::pair(1 << 16);
        let hung = Arc::new(AtomicBool::new(false));
        let hangup = {
            let (hung, requests, responses) =
                (hung.clone(), requests.0.clone(), responses.0.clone());
            move || {
                hung.store(true, Ordering::Release);
                // 两头都读到结尾：kuaid 这头马上，前端那头读完已经写出去的
                requests.cut();
                responses.close();
            }
        };
        let shared = self.local.clone();
        std::thread::spawn(move || serve(&shared, requests, responses, hangup));
        let client = Client {
            to: Box::new(to),
            from: BufReader::new(Box::new(from)),
            next: 1,
        };
        (client, hung)
    }
}

/// 这条连接现在通到谁：再握一次手，看回话的是哪个 kuaid。
fn build_of(client: &mut Client) -> Value {
    client.call("hello", json!({ "api": protocol::API }))["build"].clone()
}

/// 握手，等到结果（途中的进度跳过）；途中不该有提问。
fn joined(client: &mut Client, params: Value) -> Value {
    let id = client.send("hello", params, &[]);
    loop {
        let (response, _) = client.next();
        assert_eq!(response.id, id);
        assert!(response.ask.is_none(), "不该问：{:?}", response.ask);
        if response.chunk {
            continue;
        }
        assert_eq!(response.error, None);
        return response.result.unwrap();
    }
}

/// 把名单里的主机换成 `server` 的那个改动。
fn set_server(server: &Server) -> Value {
    json!({ "ops": [{ "op": "set_server", "server": server }] })
}

/// 链路断了：前端收到原因（一条 `id` 为 0 的错误），然后被挂断。返回原因。
fn dropped(client: &mut Client) -> String {
    let (gone, _) = client.next();
    assert_eq!(gone.id, 0);
    let error = gone.error.expect("断开的原因");
    assert!(client.next_or_end().is_none());
    error.message
}

/// 握手，等到出错。
fn refused(client: &mut Client, params: Value) -> protocol::ApiError {
    failed(client, "hello", params)
}

/// 调一个方法，等到出错（途中的进度跳过）。
fn failed(client: &mut Client, method: &str, params: Value) -> protocol::ApiError {
    let id = client.send(method, params, &[]);
    loop {
        let (response, _) = client.next();
        assert_eq!(response.id, id);
        if !response.chunk {
            return response.error.expect("应该出错");
        }
    }
}

/// `host.test` 的参数：照 `server` 测，加上 `extra` 里的。
fn test_of(server: &Server, extra: Value) -> Value {
    let mut params = json!({ "server": server });
    for (key, value) in extra.as_object().into_iter().flatten() {
        params[key] = value.clone();
    }
    params
}

#[test]
fn 头一个前端拨号_没装就装上_之后的前端共用这条链路() {
    let world = world(false);
    let (mut a, _) = world.front();
    // 握手带 `host` 以前，这条连接是这台电脑的 kuaid 的
    assert_eq!(build_of(&mut a), "1.0.0-local");
    let id = a.send("hello", world.hello(json!({ "bundle": world.bundle })), &[]);
    // 主机上没有这一版：先说在装，再回主机的握手结果
    let (installing, _) = a.next();
    assert_eq!((installing.id, installing.chunk), (id, true));
    assert_eq!(installing.result.unwrap()["installing"], true);
    let (greeted, _) = a.next();
    assert_eq!((greeted.id, greeted.chunk), (id, false));
    assert_eq!(greeted.error, None);
    let hello = greeted.result.unwrap();
    assert_eq!(hello["build"], "9.9.9-remote");
    let machine = world.host.remote.workspaces.machine();
    assert_eq!(hello["machine"], machine);
    // 它是哪台电脑，连上了就记进名单
    let listed = world.local.workspaces.get();
    assert_eq!(
        listed.server("s1").unwrap().machine.as_deref(),
        Some(machine)
    );
    // 起了三次 ssh：问（没装）、装、再连。装的是前端随带的那一版
    let runs = world.host.runs();
    assert_eq!(runs.len(), 3, "{runs:?}");
    assert!(runs[0].contains("/.kuai/2.2.0-test/kuaid") && runs[0].contains("--connect"));
    assert!(runs[1].contains("2.2.0-test") && !runs[1].contains("--connect"));
    assert_eq!(runs[2], runs[0]);
    let installed = world.host.installed.locked().clone();
    assert_eq!(installed.as_deref(), Some(&b"fake-kuaid"[..]));

    // 之后这条连接上的消息都原样到主机，带负载的也是
    assert_eq!(build_of(&mut a), "9.9.9-remote");
    let repo = world.dir.0.join("remote");
    let note = json!({ "repo": repo, "path": "note.txt" });
    a.send("fs.write", note.clone(), "经隧道写的".as_bytes());
    assert_eq!(a.next().0.error, None);
    assert_eq!(
        std::fs::read_to_string(repo.join("note.txt")).unwrap(),
        "经隧道写的"
    );
    a.send("fs.read", note.clone(), &[]);
    assert_eq!(a.next().1, "经隧道写的".as_bytes());

    // 第二个前端：共用这条链路，不再起 ssh
    let (mut b, _) = world.front();
    assert_eq!(
        joined(&mut b, world.hello(json!({})))["build"],
        "9.9.9-remote"
    );
    assert_eq!(world.host.runs().len(), 3);
    // 主机上：链路自己的连接，加两个前端各一条虚拟连接
    assert_eq!(world.host.conns(), 3);
    b.send("fs.read", note.clone(), &[]);
    assert_eq!(b.next().1, "经隧道写的".as_bytes());
    // 已经通到主机的连接不能再连别的（这句也是原样转过去的，主机回的）
    let nested = refused(&mut b, world.hello(json!({})));
    assert_eq!(nested.code, ErrorCode::Unsupported);

    // 一个前端断开：主机上它的那条关掉，别的照常；有人用着的链路不收
    drop(b);
    wait_until("主机上关掉断开的那条", || world.host.conns() == 2);
    world.local.hosts.sweep(Duration::ZERO);
    assert_eq!(build_of(&mut a), "9.9.9-remote");

    // 都走了：链路先留着，到时间才收（ssh 结束，主机上的连接都没了）
    drop(a);
    wait_until("主机上只剩链路自己的连接", || {
        world.host.conns() == 1
    });
    assert!(world.local.hosts.busy());
    world.local.hosts.sweep(Duration::ZERO);
    assert!(!world.local.hosts.busy());
    assert_eq!(world.host.last().exit(), Some(None));
    wait_until("主机上的连接都没了", || world.host.conns() == 0);

    // 再来的重新拨：已经装了，起一次 ssh 就够
    let (mut c, _) = world.front();
    assert_eq!(
        joined(&mut c, world.hello(json!({})))["build"],
        "9.9.9-remote"
    );
    assert_eq!(world.host.runs().len(), 4);
}

#[test]
fn 链路断了_各个前端收到原因后被挂断_再连重新拨() {
    let world = world(false);
    world.host.install();
    let (mut a, a_hung) = world.front();
    let (mut b, b_hung) = world.front();
    joined(&mut a, world.hello(json!({})));
    joined(&mut b, world.hello(json!({ "lang": "en" })));
    assert_eq!(world.host.runs().len(), 1);

    world
        .host
        .last()
        .die("client_loop: send disconnect: Connection reset");
    let mut said = Vec::new();
    for (client, hung) in [(&mut a, &a_hung), (&mut b, &b_hung)] {
        // 一条 `id` 为 0 的错误（原因），然后挂断
        let (gone, _) = client.next();
        assert_eq!(gone.id, 0);
        let error = gone.error.expect("断开的原因");
        assert_eq!(error.code, ErrorCode::Failed);
        assert!(
            error.message.contains("Connection reset"),
            "{}",
            error.message
        );
        assert!(client.next_or_end().is_none());
        assert!(hung.load(Ordering::Acquire));
        said.push(error.message);
    }
    // 原因照各个前端的语言写
    assert!(said[0].starts_with("主机连接已断开"), "{}", said[0]);
    assert!(said[1].starts_with("Disconnected from host"), "{}", said[1]);

    let (mut c, _) = world.front();
    assert_eq!(
        joined(&mut c, world.hello(json!({})))["build"],
        "9.9.9-remote"
    );
    assert_eq!(world.host.runs().len(), 2);
}

#[test]
fn 要重拨的_现成的链路断开_上面的前端被挂断_再来的共用新拨的() {
    let world = world(false);
    world.host.install();
    let (mut a, a_hung) = world.front();
    joined(&mut a, world.hello(json!({})));
    assert_eq!(world.host.runs().len(), 1);

    // 人点了「重新连接」：不用现成的那条，新拨一条
    let (mut b, _) = world.front();
    let redial = world.hello(json!({ "redial": true }));
    assert_eq!(joined(&mut b, redial.clone())["build"], "9.9.9-remote");
    assert_eq!(world.host.runs().len(), 2);
    // 原来那条上的前端收到原因、被挂断
    assert_eq!(dropped(&mut a), "主机连接已关闭");
    assert!(a_hung.load(Ordering::Acquire));
    // 新的那条照常；再来的共用它
    assert_eq!(build_of(&mut b), "9.9.9-remote");
    let (mut c, _) = world.front();
    joined(&mut c, world.hello(json!({})));
    assert_eq!(world.host.runs().len(), 2);
    wait_until("主机上只剩新的那条和两个前端", || {
        world.host.conns() == 3
    });

    // 没有现成的链路：照常拨
    drop((b, c));
    wait_until("前端都走了", || world.host.conns() == 1);
    world.local.hosts.sweep(Duration::ZERO);
    let (mut d, _) = world.front();
    assert_eq!(joined(&mut d, redial)["build"], "9.9.9-remote");
    assert_eq!(world.host.runs().len(), 3);
}

#[test]
fn 主机的常驻进程被关闭了_前端认得出_说启动才拉起来() {
    let world = world(false);
    world.host.install();
    world.host.closed.store(true, Ordering::SeqCst);
    let (mut a, _) = world.front();
    let error = refused(&mut a, world.hello(json!({})));
    assert!(error.is_closed(), "{error:?}");
    assert_eq!(error.message, "常驻进程已关闭");
    // 还是关着：没说启动的再来多少次都一样
    let (mut b, _) = world.front();
    assert!(refused(&mut b, world.hello(json!({ "quiet": true }))).is_closed());
    // 后台的正拨着，人点了「启动」：不跟着用它那次的结果，自己拨
    world.host.hold(true);
    let (mut c, _) = world.front();
    let background = c.send("hello", world.hello(json!({})), &[]);
    wait_until("后台的在拨", || world.host.runs().len() == 3);
    let (mut d, _) = world.front();
    let started = d.send("hello", world.hello(json!({ "start": true })), &[]);
    std::thread::sleep(Duration::from_millis(200));
    world.host.hold(false);
    let (response, _) = c.next();
    assert_eq!(response.id, background);
    assert!(response.error.unwrap().is_closed());
    let (response, _) = d.next();
    assert_eq!((response.id, response.error), (started, None));
    // 起来了：之后的照常
    let (mut e, _) = world.front();
    assert_eq!(
        joined(&mut e, world.hello(json!({})))["build"],
        "9.9.9-remote"
    );
}

#[test]
fn 一个前端不收_积多了只断开它() {
    let world = world(false);
    world.host.install();
    let (mut slow, slow_hung) = world.front();
    let (mut other, other_hung) = world.front();
    joined(&mut slow, world.hello(json!({})));
    joined(&mut other, world.hello(json!({})));
    let repo = world.dir.0.join("remote");
    std::fs::write(repo.join("big.bin"), vec![7u8; 4 << 20]).unwrap();
    let read = json!({ "repo": repo, "path": "big.bin" });

    // 要了很多却不收：这台电脑的 kuaid 替它积着，积到上限就断开它
    for _ in 0..8 {
        slow.send("fs.read", read.clone(), &[]);
    }
    wait_until("不收的那个被挂断", || {
        slow_hung.load(Ordering::Acquire)
    });
    wait_until("主机上它的那条关掉", || world.host.conns() == 2);

    // 别的前端、链路都不受影响
    let id = other.send("fs.read", read, &[]);
    let (response, payload) = other.next();
    assert_eq!((response.id, payload.len()), (id, 4 << 20));
    assert!(!other_hung.load(Ordering::Acquire));
    assert_eq!(world.host.runs().len(), 1);
}

/// 经这台电脑看主机上刷屏的终端，前端收得慢：主机知道它收下多少，停发、之后补一屏，旧输出不积在中间。
#[test]
fn 前端收得慢_主机上的终端停发_不积在中间() {
    let world = world(false);
    world.host.install();
    let (mut slow, hung) = world.front();
    joined(&mut slow, world.hello(json!({})));
    let open = json!({ "key": "k", "cwd": "/", "cols": 80, "rows": 24 });
    let stream = slow.send("term.open", open, &[]);
    let opened = slow.next().0;
    assert_eq!((opened.id, opened.error), (stream, None));
    let session = world.host.remote.terms.all().remove(0);

    // 不收的时候程序刷了 20 MB
    let flood = "x".repeat(79) + "\r\n";
    let flood = flood.repeat((16 << 10) / flood.len());
    for _ in 0..(20 << 20) / flood.len() {
        session.output(flood.as_bytes());
    }
    session.output(b"END\r\n");
    // 真的终端由读输出的线程隔一会儿看一次
    let (ticked, done) = (session.clone(), Arc::new(AtomicBool::new(false)));
    let stop = done.clone();
    let ticker = std::thread::spawn(move || {
        while !stop.load(Ordering::Acquire) {
            ticked.tick();
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    // 开始收：很快就到最后那一行，一路收到的比刷出来的少得多
    let mut got = 0;
    loop {
        let (response, payload) = slow.next();
        assert_eq!(response.id, stream);
        got += payload.len();
        if payload.windows(3).any(|part| part == b"END") {
            break;
        }
    }
    assert!(got < 4 << 20, "收到了 {got} 字节");
    assert!(!hung.load(Ordering::Acquire));
    // 之后的照常一行行到
    session.output(b"after\r\n");
    let mut seen = Vec::new();
    while !seen.windows(5).any(|part| part == b"after") {
        seen.extend(slow.next().1);
    }
    assert_eq!(build_of(&mut slow), "9.9.9-remote");
    done.store(true, Ordering::Release);
    ticker.join().unwrap();
}

#[test]
fn 登录要密码_问发起的前端_答过的这次运行里不再问() {
    let world = world(true);
    world.host.require("pw");
    // 一直连着的前端（没通到主机）：有它在，输入过的密码就留着
    let (keeper, _) = world.front();
    let (mut a, _) = world.front();
    let with_bundle = world.hello(json!({ "bundle": world.bundle }));

    // 答错：登录被拒绝，错误里带着细节（哪一步、要不要人来处理）
    let id = a.send("hello", with_bundle.clone(), &[]);
    let ask = a.next().0.ask.expect("要问密码");
    assert_eq!(ask.request, id);
    assert!(ask.prompt.contains("password"), "{}", ask.prompt);
    // 带着是登录哪台主机时问的；头一次问，不是答错了再问
    assert_eq!((ask.server.as_deref(), ask.retry), (Some("s1"), false));
    a.send("answer", json!({ "id": ask.id, "answer": "wrong" }), &[]);
    let (refused, _) = a.next();
    assert_eq!(refused.id, id);
    let failure: DialFailure = serde_json::from_value(refused.error.unwrap().details).unwrap();
    assert!(failure.denied && failure.needs_user());
    assert_eq!(failure.at, FailedAt::Login);
    assert!(!world.local.hosts.busy());

    // 答对：只问这一次，后面装、再连的两次 ssh 用它自动回答
    let id = a.send("hello", with_bundle, &[]);
    let ask = a.next().0.ask.expect("要问密码");
    assert_eq!(ask.request, id);
    a.send("answer", json!({ "id": ask.id, "answer": "pw" }), &[]);
    let (installing, _) = a.next();
    assert!(installing.chunk && installing.ask.is_none());
    let (greeted, _) = a.next();
    assert_eq!(greeted.result.unwrap()["build"], "9.9.9-remote");
    // 主机问了四次：答错的一次，之后三次 ssh 各一次
    assert_eq!(world.host.asked.load(Ordering::SeqCst), 4);

    // 链路断了，后台重连（不许问人）：用登录用上过的密码
    world.host.last().die("");
    assert_eq!(a.next().0.id, 0);
    assert!(a.next_or_end().is_none());
    let (mut b, _) = world.front();
    let quiet = world.hello(json!({ "quiet": true }));
    assert_eq!(joined(&mut b, quiet.clone())["build"], "9.9.9-remote");
    assert_eq!(world.host.asked.load(Ordering::SeqCst), 5);

    // 前端都走了：输入过的密码不留。之后不许问人的连不上，也不去问
    world.host.last().die("");
    drop((keeper, a, b));
    let s1 = world.server();
    wait_until("输入过的密码清掉", || {
        world.local.hosts.secret(&s1).is_none()
    });
    let (mut c, _) = world.front();
    let error = refused_quietly(&mut c, quiet);
    let failure: DialFailure = serde_json::from_value(error.details).unwrap();
    assert!(failure.denied);
    assert_eq!(world.host.asked.load(Ordering::SeqCst), 5);
}

/// 握手，等到出错；途中不该有提问。
fn refused_quietly(client: &mut Client, params: Value) -> protocol::ApiError {
    let id = client.send("hello", params, &[]);
    let (response, _) = client.next();
    assert_eq!(response.id, id);
    assert!(response.ask.is_none() && !response.chunk);
    response.error.expect("应该连不上")
}

#[test]
fn 同时来连同一台_只拨一次() {
    let world = world(false);
    world.host.install();
    world.host.hold(true);
    let (mut a, _) = world.front();
    let (mut b, _) = world.front();
    let first = a.send("hello", world.hello(json!({})), &[]);
    wait_until("头一个在拨", || world.host.runs().len() == 1);
    let second = b.send("hello", world.hello(json!({})), &[]);
    // 第二个等头一个的结果，不另起 ssh
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(world.host.runs().len(), 1);
    world.host.hold(false);
    for (client, id) in [(&mut a, first), (&mut b, second)] {
        let (greeted, _) = client.next();
        assert_eq!(greeted.id, id);
        assert_eq!(greeted.result.unwrap()["build"], "9.9.9-remote");
    }
    assert_eq!(world.host.runs().len(), 1);
    assert_eq!(world.host.conns(), 3);
}

#[test]
fn 发起的取消了_等着的自己拨() {
    let world = world(false);
    world.host.install();
    world.host.hold(true);
    let (mut a, _) = world.front();
    let (mut b, _) = world.front();
    let first = a.send("hello", world.hello(json!({})), &[]);
    wait_until("头一个在拨", || world.host.runs().len() == 1);
    let second = b.send("hello", world.hello(json!({})), &[]);
    std::thread::sleep(Duration::from_millis(300));

    // 头一个取消：它的 ssh 结束，它得到「已取消」
    a.send("cancel", json!({ "id": first }), &[]);
    let (cancelled, _) = a.next();
    assert_eq!(cancelled.id, first);
    assert_eq!(cancelled.error.unwrap().code, ErrorCode::Cancelled);
    assert_eq!(world.host.sessions.locked()[0].exit(), Some(None));
    // 等着的那个不跟着失败，自己拨
    wait_until("等着的那个自己拨", || world.host.runs().len() == 2);
    world.host.hold(false);
    let (greeted, _) = b.next();
    assert_eq!(greeted.id, second);
    assert_eq!(greeted.result.unwrap()["build"], "9.9.9-remote");

    // 取消了的那条连接还是这台电脑的，可以再连：共用拨好的
    assert_eq!(build_of(&mut a), "1.0.0-local");
    assert_eq!(
        joined(&mut a, world.hello(json!({})))["build"],
        "9.9.9-remote"
    );
    assert_eq!(world.host.runs().len(), 2);
}

#[test]
fn 发起的不许问人没连上_等着的可以问人就自己拨() {
    let world = world(true);
    world.host.require("pw");
    world.host.install();
    world.host.hold(true);
    let (mut background, _) = world.front();
    let (mut user, _) = world.front();
    let first = background.send("hello", world.hello(json!({ "quiet": true })), &[]);
    wait_until("后台的在拨", || world.host.runs().len() == 1);
    let second = user.send("hello", world.hello(json!({})), &[]);
    std::thread::sleep(Duration::from_millis(300));
    world.host.hold(false);

    // 后台的：没有密码、不许问，登录被拒绝
    let (refused, _) = background.next();
    assert_eq!(refused.id, first);
    let failure: DialFailure = serde_json::from_value(refused.error.unwrap().details).unwrap();
    assert!(failure.denied);
    // 人在等的那个：不拿后台那次的失败当结果，自己拨、问到它这里
    let ask = user.next().0.ask.expect("要问密码");
    assert_eq!(ask.request, second);
    user.send("answer", json!({ "id": ask.id, "answer": "pw" }), &[]);
    let (greeted, _) = user.next();
    assert_eq!(greeted.id, second);
    assert_eq!(greeted.result.unwrap()["build"], "9.9.9-remote");
    assert_eq!(world.host.runs().len(), 2);
}

#[test]
fn 拨号途中前端走了_停下_不留链路() {
    let world = world(false);
    world.host.install();
    world.host.hold(true);
    let (mut a, _) = world.front();
    a.send("hello", world.hello(json!({})), &[]);
    wait_until("在拨", || world.host.runs().len() == 1);
    drop(a);
    wait_until("拨号停下", || !world.local.hosts.busy());
    assert_eq!(world.host.last().exit(), Some(None));
    world.host.hold(false);
    // 放行了也不会再连进去（连进去也只是一瞬间，要盯着看）
    let until = std::time::Instant::now() + Duration::from_millis(100);
    while std::time::Instant::now() < until {
        assert_eq!(world.host.conns(), 0);
        std::thread::yield_now();
    }
}

#[test]
fn 连不了的主机_说清原因_不占位置() {
    let world = world(false);
    let (mut a, _) = world.front();
    // 名单里没有
    let missing = refused(&mut a, json!({ "api": protocol::API, "host": "nope" }));
    assert_eq!(missing.code, ErrorCode::NotFound);
    assert!(missing.message.contains("nope"), "{}", missing.message);
    // 写得不像样的
    for odd in ["s1>", ">s1", "s1>>s2", "s1> s2"] {
        let refused = refused(&mut a, json!({ "api": protocol::API, "host": odd }));
        assert_eq!(refused.code, ErrorCode::BadRequest, "{odd}");
    }

    // 主机是随带的安装包里没有的架构
    *world.host.platform.locked() = "Linux riscv64".into();
    let other = refused(&mut a, world.hello(json!({ "bundle": world.bundle })));
    assert!(other.message.contains("riscv64"), "{}", other.message);
    // 没带安装包：只装得了和这台电脑同系统同架构的
    let own = refused(&mut a, world.hello(json!({})));
    assert!(own.message.contains("riscv64"), "{}", own.message);
    // 安装包的目录名要拼进主机上执行的脚本：不像样的不收
    let mut bad = world.bundle.clone();
    bad["build"] = json!("2.2.0; rm -rf ~");
    let rejected = refused(&mut a, world.hello(json!({ "bundle": bad })));
    assert_eq!(rejected.code, ErrorCode::BadRequest);

    assert!(!world.local.hosts.busy());
    assert_eq!(world.host.conns(), 0);
    // 这条连接还是这台电脑的
    assert_eq!(build_of(&mut a), "1.0.0-local");
}

#[test]
fn 没有给它装的安装包_主机上已有的那一版照用_没有或者太旧就说清原因() {
    let world = world(false);
    // 和哪台电脑都对不上的平台：前端没随带安装包时，这台电脑自己那份装不上去
    *world.host.platform.locked() = "Linux riscv64".into();
    let (mut a, _) = world.front();

    // 主机上什么都没有：先找这一版，再找固定入口，都没有
    let bare = refused(&mut a, world.hello(json!({})));
    assert!(bare.message.contains("riscv64"), "{}", bare.message);
    let runs = world.host.runs();
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert!(runs[0].contains("/.kuai/1.0.0-local/kuaid") && runs[0].contains("--connect"));
    assert!(runs[1].contains("/.kuai/bin/kuai") && runs[1].contains("--connect"));

    // 有入口，但那一版太旧（没有 hosts 这项功能，一条链路上分不出虚拟连接）：不用它，ssh 结束掉
    world.host.entry.store(true, Ordering::SeqCst);
    world.host.old.store(true, Ordering::SeqCst);
    let old = refused(&mut a, world.hello(json!({})));
    assert_eq!(old.message, bare.message);
    assert!(world.host.last().exit().is_some());
    assert!(!world.local.hosts.busy());
    assert_eq!(build_of(&mut a), "1.0.0-local");

    // 够新的：经入口接上，什么都不装
    world.host.old.store(false, Ordering::SeqCst);
    let hello = joined(&mut a, world.hello(json!({})));
    assert_eq!(hello["build"], "9.9.9-remote");
    assert!(world.host.installed.locked().is_none());
    assert_eq!(build_of(&mut a), "9.9.9-remote");

    // 前端随带的安装包里没有这种架构时也一样
    let (mut b, _) = world.front();
    world.local.hosts.stop_all();
    let hello = joined(&mut b, world.hello(json!({ "bundle": world.bundle })));
    assert_eq!(hello["build"], "9.9.9-remote");
    assert!(world.host.installed.locked().is_none());
}

#[test]
fn 测试连接_没有给它装的安装包_主机上有固定入口就算装了() {
    let world = world(false);
    *world.host.platform.locked() = "Linux riscv64".into();
    let (mut a, _) = world.front();
    let seen = |tested: &Value| (tested["arch_supported"].clone(), tested["kuaid"].clone());
    let params = test_of(&world.server(), json!({}));
    let bare = a.call("host.test", params.clone());
    assert_eq!(seen(&bare), (json!(false), json!(false)));
    world.host.entry.store(true, Ordering::SeqCst);
    let linked = a.call("host.test", params);
    assert_eq!(seen(&linked), (json!(false), json!(true)));
    // 有给它装的：不看入口，这一版没装就是没装
    *world.host.platform.locked() = "Linux x86_64".into();
    let params = test_of(&world.server(), json!({ "bundle": world.bundle }));
    let packed = a.call("host.test", params);
    assert_eq!(seen(&packed), (json!(true), json!(false)));
}

#[test]
fn 登录时打印的不是_utf_8_也连得上() {
    let world = world(false);
    // GBK 的「欢迎」
    *world.host.greeting.locked() = b"\xbb\xb6\xd3\xad\r\n\xff\n".to_vec();
    world.host.install();
    let (mut a, _) = world.front();
    let params = test_of(&world.server(), json!({ "bundle": world.bundle }));
    let tested = a.call("host.test", params);
    assert_eq!(tested["kuaid"], true, "{tested}");
    a.call("hello", world.hello(json!({})));
    assert_eq!(build_of(&mut a), "9.9.9-remote");
}

#[test]
fn 取消了密码_换一种认证方式再问也不再问前端() {
    let world = world(true);
    world.host.require("pw");
    world.host.install();
    world.host.tries.store(2, Ordering::SeqCst);
    world.host.persist.store(true, Ordering::SeqCst);
    let (mut a, _) = world.front();
    let id = a.send("hello", world.hello(json!({})), &[]);
    let ask = a.next().0.ask.expect("要问密码");
    assert_eq!(ask.request, id);
    a.send("answer", json!({ "id": ask.id, "answer": null }), &[]);
    // 主机又问了一次，这回没问前端：登录被拒绝
    let (response, _) = a.next();
    assert_eq!(response.id, id);
    assert!(response.ask.is_none(), "又问了：{:?}", response.ask);
    let failure: DialFailure =
        serde_json::from_value(response.error.expect("连不上").details).unwrap();
    assert!(failure.denied);
    assert_eq!(world.host.asked(), 2);
}

#[test]
fn 存着的密码_自动回答_不对了再问() {
    let world = world(true);
    world.host.require("pw");
    world.host.install();
    world.host.tries.store(3, Ordering::SeqCst);
    let (mut keeper, _) = world.front();
    let saved = |client: &mut Client, secret: &str| {
        let set = json!({ "host": "s1", "secret": secret });
        assert_eq!(client.call("host.secret.set", set)["status"], "usable");
    };
    let quiet = world.hello(json!({ "quiet": true }));

    // 存着对的：后台重连（不许问人）也登录得上，谁也不问
    saved(&mut keeper, "pw");
    let (mut a, _) = world.front();
    assert_eq!(joined(&mut a, quiet.clone())["build"], "9.9.9-remote");
    assert_eq!(world.host.asked(), 1);

    // 主机上改了密码，存着的不对了。不许问人的：试过存着的就失败
    world.host.require("new");
    world.host.last().die("");
    dropped(&mut a);
    let (mut b, _) = world.front();
    let failure: DialFailure =
        serde_json::from_value(refused_quietly(&mut b, quiet.clone()).details).unwrap();
    assert!(failure.denied);
    // 主机问了两次：存着的答了头一次，第二次没人答
    assert_eq!(world.host.asked(), 3);

    // 人在等的：存着的先试一次，不对，再问它（说明上次的不对）
    let id = b.send("hello", world.hello(json!({})), &[]);
    let ask = b.next().0.ask.expect("要问密码");
    assert_eq!(ask.request, id);
    assert_eq!((ask.server.as_deref(), ask.retry), (Some("s1"), true));
    b.send("answer", json!({ "id": ask.id, "answer": "new" }), &[]);
    let (greeted, _) = b.next();
    assert_eq!(greeted.id, id);
    assert_eq!(greeted.result.unwrap()["build"], "9.9.9-remote");
    assert_eq!(world.host.asked(), 5);

    // 这次运行里输入过、登录上了的排在存着的前面：再连一次就过
    world.host.last().die("");
    dropped(&mut b);
    let (mut c, _) = world.front();
    assert_eq!(joined(&mut c, quiet)["build"], "9.9.9-remote");
    assert_eq!(world.host.asked(), 6);
    // 之后另存了一个（表单里改的）：用新存的，输入过的不再排在它前面
    let s1 = world.server();
    assert_eq!(world.local.hosts.secret(&s1).as_deref(), Some("new"));
    saved(&mut keeper, "later");
    assert_eq!(world.local.hosts.secret(&s1).as_deref(), Some("later"));
    // 清除：存着的、输入过的都不留
    let cleared = keeper.call("host.secret.delete", json!({ "host": "s1" }));
    assert_eq!(cleared["status"], "absent");
    assert_eq!(world.local.hosts.secret(&s1), None);
}

#[test]
fn 名单里改了地址_照旧设置连着的断开_密码不交给新地址() {
    let world = world(true);
    world.host.require("pw");
    world.host.install();
    let (mut keeper, _) = world.front();
    let (mut a, a_hung) = world.front();
    let id = a.send("hello", world.hello(json!({})), &[]);
    let ask = a.next().0.ask.expect("要问密码");
    a.send("answer", json!({ "id": ask.id, "answer": "pw" }), &[]);
    assert_eq!(a.next().0.result.unwrap()["build"], "9.9.9-remote");
    assert_eq!(world.host.targets(), ["u@fake"]);
    let known = || world.local.hosts.secret(&world.server());
    assert_eq!(known().as_deref(), Some("pw"));
    let _ = id;

    // 只改名字：连接不动，输入过的密码照用
    let mut server = world.server();
    server.name = "改了名".into();
    keeper.call("state.apply", set_server(&server));
    assert_eq!(build_of(&mut a), "9.9.9-remote");
    assert_eq!(known().as_deref(), Some("pw"));

    // 改了地址：照旧地址连着的断开（说明原因），旧密码不留
    server.destination = "u@moved".into();
    keeper.call("state.apply", set_server(&server));
    assert_eq!(dropped(&mut a), "主机设置已更改，已断开");
    assert!(a_hung.load(Ordering::Acquire));
    assert!(!world.local.hosts.busy());
    assert_eq!(known(), None);

    // 再连是照新地址拨的。不许问人的直接失败：旧密码没有交给新地址
    let (mut b, _) = world.front();
    let error = refused_quietly(&mut b, world.hello(json!({ "quiet": true })));
    let failure: DialFailure = serde_json::from_value(error.details).unwrap();
    assert!(failure.denied);
    assert_eq!(world.host.targets(), ["u@fake", "u@moved"]);
    assert_eq!(world.host.asked(), 1);
}

#[test]
fn 主机停用了_删掉了_连着的断开_不再连() {
    let world = world(false);
    world.host.install();
    let (mut keeper, _) = world.front();
    let (mut a, _) = world.front();
    joined(&mut a, world.hello(json!({})));

    // 停用：连着的断开，再连不给连
    let mut server = world.server();
    server.disabled = true;
    keeper.call("state.apply", set_server(&server));
    assert_eq!(dropped(&mut a), "主机设置已更改，已断开");
    let (mut b, _) = world.front();
    let off = refused(&mut b, world.hello(json!({})));
    assert_eq!(
        (off.code, off.message.as_str()),
        (ErrorCode::Conflict, "主机已停用")
    );
    assert_eq!(world.host.runs().len(), 1);

    // 启用：照常连
    server.disabled = false;
    keeper.call("state.apply", set_server(&server));
    assert_eq!(
        joined(&mut b, world.hello(json!({})))["build"],
        "9.9.9-remote"
    );
    assert_eq!(world.host.runs().len(), 2);

    // 删掉：连着的断开，名单里没有了
    let remove = json!({ "ops": [{ "op": "remove_server", "id": "s1" }] });
    keeper.call("state.apply", remove);
    dropped(&mut b);
    let (mut c, _) = world.front();
    assert_eq!(
        refused(&mut c, world.hello(json!({}))).code,
        ErrorCode::NotFound
    );
    // 另连一次告诉它被移除了，说完就断开
    wait_until("说完了", || world.host.runs().len() == 3);
    wait_until("不留着", || !world.local.hosts.busy());
}

#[test]
fn 拨号途中名单改了_拨好的不留_新来的马上照新的拨() {
    let world = world(false);
    world.host.install();
    world.host.hold(true);
    let (mut keeper, _) = world.front();
    let (mut a, _) = world.front();
    let first = a.send("hello", world.hello(json!({})), &[]);
    wait_until("在拨", || world.host.runs().len() == 1);

    let mut server = world.server();
    server.destination = "u@moved".into();
    keeper.call("state.apply", set_server(&server));
    // 新来的不等照旧地址拨的那一次
    let (mut b, _) = world.front();
    let second = b.send("hello", world.hello(json!({})), &[]);
    wait_until("照新地址拨", || world.host.runs().len() == 2);
    assert_eq!(world.host.targets(), ["u@fake", "u@moved"]);
    world.host.hold(false);

    // 照旧地址拨好的不留：发起的得到原因
    let (failed, _) = a.next();
    assert_eq!(failed.id, first);
    assert_eq!(failed.error.unwrap().message, "主机设置已更改，已断开");
    let (greeted, _) = b.next();
    assert_eq!(greeted.id, second);
    assert_eq!(greeted.result.unwrap()["build"], "9.9.9-remote");
    // 主机上只剩新的那条链路和它上面的一个前端
    wait_until("照旧地址拨的那条断开", || world.host.conns() == 2);
    assert_eq!(world.host.runs().len(), 2);
}

#[test]
fn 测试连接_只看不装_报出系统_git_和这一版装没装() {
    let world = world(false);
    *world.host.git.locked() = Some("git version 2.43.0".into());
    let (mut a, _) = world.front();
    let s1 = world.server();
    let with_bundle = test_of(&s1, json!({ "bundle": world.bundle }));

    let tested = a.call("host.test", with_bundle.clone());
    let fresh = json!({
        "os": "Linux",
        "arch": "x86_64",
        "supported": true,
        "arch_supported": true,
        "kuaid": false,
        "git": "git version 2.43.0",
    });
    assert_eq!(tested, fresh);
    // 起了一次 ssh，跑的是只看的脚本，查的是前端随带的那一版
    let runs = world.host.runs();
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert!(runs[0].contains("git --version") && runs[0].contains("/.kuai/2.2.0-test/kuaid"));
    assert!(!runs[0].contains("--connect"), "{}", runs[0]);
    // 主机上什么都没装；没占链路；这条连接还是这台电脑的
    assert!(world.host.installed.locked().is_none());
    assert!(!world.local.hosts.busy());
    assert_eq!(world.host.conns(), 0);
    assert_eq!(build_of(&mut a), "1.0.0-local");

    // 装了的
    world.host.install();
    assert_eq!(a.call("host.test", with_bundle.clone())["kuaid"], true);
    // 没带安装包：查的是这台电脑的 kuaid 自己那一版，只有同系统同架构的主机装得了
    let own = a.call("host.test", test_of(&s1, json!({})));
    let last = world.host.runs().pop().unwrap();
    assert!(last.contains("/.kuai/1.0.0-local/kuaid"), "{last}");
    let same = cfg!(all(target_os = "linux", target_arch = "x86_64"));
    assert_eq!(own["arch_supported"], same);

    // 没有 git；随带的安装包里没有的架构；装不了的系统（只报系统那一项）
    *world.host.git.locked() = None;
    *world.host.platform.locked() = "Linux riscv64".into();
    let other = a.call("host.test", with_bundle.clone());
    assert_eq!(other.get("git"), None);
    assert_eq!(
        (&other["supported"], &other["arch_supported"]),
        (&json!(true), &json!(false))
    );
    *world.host.platform.locked() = "Darwin arm64".into();
    let mac = a.call("host.test", with_bundle);
    assert_eq!(mac["os"], "Darwin");
    assert_eq!(
        (&mac["supported"], &mac["arch_supported"]),
        (&json!(false), &json!(true))
    );
}

#[test]
fn 测试连接_windows_主机_装没装按_cmd_的写法问() {
    let world = world(false);
    *world.host.windows.locked() = Some("AMD64".into());
    *world.host.platform.locked() = "MINGW64_NT-10.0-26100 x86_64".into();
    *world.host.git.locked() = Some("git version 2.47.0.windows.1".into());
    world.host.install();
    let (mut a, _) = world.front();
    let mut bundle = world.bundle.clone();
    let windows = json!({ "os": "windows", "arch": "AMD64", "files": [{ "name": "kuaid.exe", "path": "x" }] });
    bundle["kits"].as_array_mut().unwrap().push(windows);
    let tested = json!({
        "os": "Windows",
        "arch": "AMD64",
        "supported": true,
        "arch_supported": true,
        "kuaid": true,
        "git": "git version 2.47.0.windows.1",
    });
    let shell = |run: &str| run.split(' ').next().unwrap_or_default().to_string();
    let shells = || {
        world
            .host
            .runs()
            .iter()
            .map(|run| shell(run))
            .collect::<Vec<_>>()
    };

    // PATH 里有 Git 带的 sh：头一遍（sh 的写法）问出是 Windows，再按 cmd 的写法问一遍
    let params = test_of(&world.server(), json!({ "bundle": bundle }));
    assert_eq!(a.call("host.test", params.clone()), tested);
    assert_eq!(shells(), ["sh", "cmd"]);
    // 已经知道是 Windows：直接按 cmd 的写法
    assert_eq!(a.call("host.test", params.clone()), tested);
    assert_eq!(shells(), ["sh", "cmd", "cmd"]);

    // 没有 sh 的（另一台，还不知道是什么系统）：sh 的写法跑不了，换 cmd 的
    world.host.sh.store(false, Ordering::SeqCst);
    let other = Server {
        id: "s2".into(),
        ..world.server()
    };
    let params = test_of(&other, json!({ "bundle": bundle }));
    assert_eq!(a.call("host.test", params), tested);
    assert_eq!(shells(), ["sh", "cmd", "cmd", "sh", "cmd"]);
}

#[test]
fn 测试连接_照给的设置和带来的密码_名单不动() {
    let world = world(true);
    world.host.require("pw");
    world.host.tries.store(2, Ordering::SeqCst);
    let (mut a, _) = world.front();

    // 还没存进名单的主机：照给的地址连，带来的密码自动回答，不问人
    let new = Server {
        id: "s2".into(),
        name: "新主机".into(),
        destination: "u@new".into(),
        password_auth: true,
        ..Default::default()
    };
    let tested = a.call("host.test", test_of(&new, json!({ "secret": "pw" })));
    assert_eq!(tested["os"], "Linux");
    assert_eq!(world.host.targets(), ["u@new"]);
    assert_eq!(world.host.asked(), 1);
    // 名单没动；带来的密码不存、不记
    assert!(world.local.workspaces.get().server("s2").is_none());
    assert_eq!(world.local.hosts.secret(&new), None);

    // 名单里的主机改了地址没存：照改了的连。带来的不对，再问发起的前端
    let mut edited = world.server();
    edited.destination = "u@edited".into();
    let id = a.send(
        "host.test",
        test_of(&edited, json!({ "secret": "wrong" })),
        &[],
    );
    let ask = a.next().0.ask.expect("要问密码");
    assert_eq!(ask.request, id);
    a.send("answer", json!({ "id": ask.id, "answer": "pw" }), &[]);
    let (tested, _) = a.next();
    assert_eq!(tested.id, id);
    assert_eq!(tested.result.unwrap()["os"], "Linux");
    assert_eq!(world.host.targets(), ["u@new", "u@edited"]);
    // 输入的是给改了的地址的：名单里那台还是旧地址，不用它
    assert_eq!(world.local.hosts.secret(&world.server()), None);

    // 存了改动，地址就是测过的那个：输入过的留着，连接不用再问
    a.call("state.apply", set_server(&edited));
    assert_eq!(
        world.local.hosts.secret(&world.server()).as_deref(),
        Some("pw")
    );
    world.host.install();
    let (mut b, _) = world.front();
    let quiet = world.hello(json!({ "quiet": true }));
    assert_eq!(joined(&mut b, quiet)["build"], "9.9.9-remote");
    assert_eq!(world.host.targets().pop().as_deref(), Some("u@edited"));
}

#[test]
fn 测试连接_说了不用存着的_照常问_带来的照用() {
    let world = world(true);
    world.host.require("pw");
    let (mut a, _) = world.front();
    let saved = json!({ "host": "s1", "secret": "pw" });
    assert_eq!(a.call("host.secret.set", saved)["status"], "usable");
    let s1 = world.server();

    // 存着的照用：不问
    assert_eq!(a.call("host.test", test_of(&s1, json!({})))["os"], "Linux");
    assert_eq!(world.host.asked(), 1);
    // 表单里点了「清除」还没保存：存着的不用，问发起的前端（头一次问，不是答错了再问）
    let id = a.send("host.test", test_of(&s1, json!({ "no_saved": true })), &[]);
    let ask = a.next().0.ask.expect("要问密码");
    assert_eq!((ask.request, ask.retry), (id, false));
    a.send("answer", json!({ "id": ask.id, "answer": "pw" }), &[]);
    let (tested, _) = a.next();
    assert_eq!(tested.id, id);
    assert_eq!(tested.result.unwrap()["os"], "Linux");
    // 同时带了填的：用带来的，不问
    let given = test_of(&s1, json!({ "no_saved": true, "secret": "pw" }));
    assert_eq!(a.call("host.test", given)["os"], "Linux");
    assert_eq!(world.host.asked(), 3);
}

#[test]
fn 测试连接_登录不了_设置不对_说清原因_可以取消() {
    let world = world(true);
    world.host.require("pw");
    let (mut a, _) = world.front();
    let s1 = world.server();

    // 不答密码：登录被拒绝，错误带着细节
    let id = a.send("host.test", test_of(&s1, json!({})), &[]);
    let ask = a.next().0.ask.expect("要问密码");
    assert_eq!(ask.request, id);
    a.send("answer", json!({ "id": ask.id }), &[]);
    let (denied, _) = a.next();
    assert_eq!(denied.id, id);
    let failure: DialFailure = serde_json::from_value(denied.error.unwrap().details).unwrap();
    assert!(failure.denied);
    assert_eq!(failure.at, FailedAt::Login);

    // 设置不对的不去连：没填地址、跳板机不在名单里、跳板机停用着
    let runs = world.host.runs().len();
    let blank = Server {
        destination: " ".into(),
        ..s1.clone()
    };
    let error = failed(&mut a, "host.test", test_of(&blank, json!({})));
    assert_eq!(error.code, ErrorCode::BadRequest);
    let lost = Server {
        jump: Some("nope".into()),
        ..s1.clone()
    };
    let error = failed(&mut a, "host.test", test_of(&lost, json!({})));
    assert_eq!(error.code, ErrorCode::BadRequest);
    assert!(error.message.contains("nope"), "{}", error.message);
    let jump = Server {
        id: "j1".into(),
        name: "跳板".into(),
        destination: "u@jump".into(),
        disabled: true,
        ..Default::default()
    };
    a.call(
        "state.apply",
        json!({ "ops": [{ "op": "add_server", "server": jump }] }),
    );
    let via = Server {
        jump: Some("j1".into()),
        ..s1.clone()
    };
    let off = failed(&mut a, "host.test", test_of(&via, json!({})));
    assert_eq!(
        (off.code, off.message.as_str()),
        (ErrorCode::Conflict, "跳板机 跳板 已停用")
    );
    assert_eq!(world.host.runs().len(), runs);
    // 它自己停用着的照试
    let disabled = Server {
        disabled: true,
        ..s1.clone()
    };
    let tested = a.call("host.test", test_of(&disabled, json!({ "secret": "pw" })));
    assert_eq!(tested["os"], "Linux");

    // 取消：ssh 结束，得到「已取消」
    world.host.hold(true);
    let id = a.send("host.test", test_of(&s1, json!({ "secret": "pw" })), &[]);
    wait_until("在连", || world.host.runs().len() == runs + 2);
    a.send("cancel", json!({ "id": id }), &[]);
    let (cancelled, _) = a.next();
    assert_eq!(cancelled.id, id);
    assert_eq!(cancelled.error.unwrap().code, ErrorCode::Cancelled);
    assert_eq!(world.host.last().exit(), Some(None));
    world.host.hold(false);
    assert_eq!(build_of(&mut a), "1.0.0-local");
}

/// 主机 `server` 改成不经 ssh 的，由插件给出怎么进去：没开着、又不许开起来（`wake`）的说没开。返回问过
/// 插件的那几次的 `wake`。
fn reachable(shared: &Arc<Shared>, server: &Server, keep: bool) -> Arc<Mutex<Vec<bool>>> {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let noted = asked.clone();
    shared.hosts.set_reacher(Box::new(move |reach, wake| {
        noted.locked().push(wake);
        assert_eq!(reach.kind(), "box/docker");
        if !wake {
            anyhow::bail!("容器 web 未运行");
        }
        Ok(into_web(keep))
    }));
    plugged(shared, server);
    asked
}

/// 进到容器 web 里的命令。
fn into_web(keep: bool) -> fr_plugin::proto::ReachCommand {
    fr_plugin::proto::ReachCommand {
        prefix: ["docker", "exec", "-i", "web"].map(String::from).into(),
        shell: ["sh", "-c"].map(String::from).into(),
        env: Default::default(),
        os: Some(fr_plugin::proto::ReachOs::Linux),
        keep,
    }
}

/// 名单里的 `server` 改成照 `box/docker` 接入的。
fn plugged(shared: &Shared, server: &Server) {
    let reach = fr_core::store::Reach {
        plugin: "box".into(),
        id: "docker".into(),
        values: Default::default(),
    };
    let server = Server {
        destination: String::new(),
        reach: Some(reach),
        ..server.clone()
    };
    shared
        .workspaces
        .apply(&[Op::SetServer { server }])
        .unwrap();
}

#[test]
fn 不经_ssh_的_照插件给的命令装上再握手_测试连接_转发端口() {
    let world = world(false);
    let asked = reachable(&world.local, &world.server(), false);
    *world.host.git.locked() = Some("git version 2.43.0".into());
    let (mut a, _) = world.front();
    let tested = test_of(&world.server(), json!({ "bundle": world.bundle }));
    let tested = a.call("host.test", tested);
    assert_eq!(
        (&tested["os"], &tested["kuaid"]),
        (&json!("Linux"), &json!(false))
    );
    let hello = world.hello(json!({ "bundle": world.bundle }));
    assert_eq!(joined(&mut a, hello.clone())["build"], "9.9.9-remote");
    let installed = world.host.installed.locked().clone();
    assert_eq!(installed.as_deref(), Some(&b"fake-kuaid"[..]));
    for args in world.host.options.locked().iter() {
        assert_eq!(args[..5], ["exec", "-i", "web", "sh", "-c"]);
        assert_eq!(args.len(), 6);
    }
    // 一次拨号问一次插件，不是每起一个命令都问
    assert_eq!(*asked.locked(), [true, true]);

    // 转发端口：没有另起的命令，在链路上搬
    let runs = world.host.runs().len();
    let service = echo();
    let (mut b, _) = world.front();
    let (id, port) = forwarded(&mut b, json!({ "host": "s1", "port": service }));
    assert!(echoed(port));
    assert!(echoed(port));
    assert_eq!(
        (world.host.forwards().len(), world.host.runs().len()),
        (0, runs)
    );
    // 那头没人听的：这一条关掉，别的照常。测试里两头是同一台，那头连到的就是这里转的端口
    let closed = spare_port();
    let (other, dead) = forwarded(&mut b, json!({ "host": "s1", "port": closed }));
    // 这里的「主机」和这台电脑共用网络：在同一个端口上听，那头连的就是自己
    assert_ne!(dead, closed);
    assert!(!echoed(dead));
    let strict = json!({ "host": "s1", "port": closed, "listen": closed, "strict": true });
    let same = format!("主机与此电脑共用网络，无需转发端口 {closed}");
    assert_eq!(failed(&mut b, "host.forward", strict).message, same);
    assert!(echoed(port));
    // 开着转发的链路不收；取消了就不听了
    drop(a);
    wait_until("前端走了", || world.host.conns() == 1);
    world.local.hosts.sweep(Duration::ZERO);
    assert!(echoed(port));
    b.send("cancel", json!({ "id": id }), &[]);
    let (ended, _) = b.next();
    assert_eq!((ended.id, ended.error), (id, None));
    wait_until("不再听", || !echoed(port));

    // 进去的那个程序停了：连着的断开，原因是它说的
    let (mut c, _) = world.front();
    joined(&mut c, hello);
    let (last, port) = forwarded(&mut b, json!({ "host": "s1", "port": service }));
    world.host.last().die("Error: container web is not running");
    let said = "主机连接已断开：Error: container web is not running";
    assert_eq!(dropped(&mut c), said);
    // 两条转发都停：没人听的那条也在
    let mut ends = [b.next().0, b.next().0];
    ends.sort_by_key(|end| end.id);
    assert_eq!((ends[0].id, ends[1].id), (other, last));
    for end in ends {
        assert_eq!(end.error.unwrap().message, said);
    }
    wait_until("不再听", || !echoed(port));
}

#[test]
fn 不经_ssh_的_插件说进不去就到此为止_后台重连不把它开起来() {
    let world = world(false);
    world.host.install();
    let asked = reachable(&world.local, &world.server(), false);
    let (mut a, _) = world.front();
    let error = refused(&mut a, world.hello(json!({ "quiet": true })));
    assert_eq!(error.message, "容器 web 未运行");
    assert!(error.details.is_null(), "{}", error.details);
    assert!(world.host.runs().is_empty());
    assert_eq!(*asked.locked(), [false]);
    // 用不成跳板机
    let through = Server {
        id: "s3".into(),
        name: "里面".into(),
        destination: "u@in".into(),
        jump: Some("s1".into()),
        ..Default::default()
    };
    let error = failed(&mut a, "host.test", test_of(&through, json!({})));
    assert!(
        error.message.contains("不能用作跳板机"),
        "{}",
        error.message
    );
}

#[test]
fn 问插件怎么进去时_它问得到连主机的人_叫停得了_后台重连不问() {
    use crate::native::caller;
    let world = world(false);
    world.list_far(false);
    let remote = world.host.remote.clone();
    let s2 = remote.workspaces.get().server("s2").unwrap().clone();
    // 问一句验证码才给进；答「等」的一直等到叫停
    for shared in [&world.local, &remote] {
        shared.hosts.set_reacher(Box::new(|_, wake| {
            let caller = caller::current().expect("知道替谁连的");
            assert_eq!(caller.person.here(), wake);
            let form = protocol::AskForm {
                title: "输入验证码".into(),
                ..Default::default()
            };
            let answer = caller.person.ask(form);
            while answer.as_deref() == Some("等") && !caller.stopped() {
                std::thread::sleep(Duration::from_millis(5));
            }
            match answer.as_deref() {
                Some("402713") => Ok(into_web(false)),
                _ => Err(protocol::ApiError::new(ErrorCode::Cancelled, "没有验证码").into()),
            }
        }));
    }
    plugged(&remote, &s2);
    let far = |extra| world.hello_far(extra);
    let (mut a, _) = world.front();
    // 主机名下的：那边的插件问的转到这边的人；后台重连的不问
    let quiet = refused(&mut a, far(json!({ "quiet": true })));
    assert_eq!(quiet.message, "没有验证码");
    let answer = |client: &mut Client, params: Value, said: &str| {
        let id = client.send("hello", params, &[]);
        loop {
            let response = client.next().0;
            if let Some(ask) = response.ask {
                assert_eq!((ask.request, ask.prompt.as_str()), (id, "输入验证码"));
                assert_eq!(ask.form.unwrap().title, "输入验证码");
                client.send("answer", json!({ "id": ask.id, "answer": said }), &[]);
                if said == "等" {
                    client.send("cancel", json!({ "id": id }), &[]);
                }
            } else if !response.chunk {
                return response;
            }
        }
    };
    let stopped = answer(&mut a, far(json!({})), "等");
    assert_eq!(stopped.error.unwrap().code, ErrorCode::Cancelled);
    let joined = answer(&mut a, far(json!({})), "402713");
    assert_eq!(joined.result.unwrap()["build"], "8.8.8-far");
    // 这台电脑名单里的一样
    plugged(&world.local, &world.server());
    let direct = |extra| world.hello(extra);
    let (mut b, _) = world.front();
    world.local.hosts.sweep(Duration::ZERO);
    let quiet = refused(&mut b, direct(json!({ "quiet": true })));
    assert_eq!(quiet.message, "没有验证码");
    let stopped = answer(&mut b, direct(json!({})), "等");
    assert_eq!(stopped.error.unwrap().code, ErrorCode::Cancelled);
    let joined = answer(&mut b, direct(json!({})), "402713");
    assert_eq!(joined.result.unwrap()["build"], "9.9.9-remote");
}

#[test]
fn 主机名下不经_ssh_的_经它进去_转发端口_进不去的照它说的() {
    let world = world(false);
    world.list_far(false);
    let s2 = world
        .host
        .remote
        .workspaces
        .get()
        .server("s2")
        .unwrap()
        .clone();
    let asked = reachable(&world.host.remote, &s2, false);
    let (mut a, _) = world.front();
    let quiet = world.hello_far(json!({ "quiet": true }));
    assert_eq!(refused(&mut a, quiet).message, "容器 web 未运行");
    assert!(world.far.runs().is_empty());
    let hello = joined(&mut a, world.hello_far(json!({})));
    assert_eq!(hello["build"], "8.8.8-far");
    let args = world.far.options.locked()[0].clone();
    assert_eq!(args[..5], ["exec", "-i", "web", "sh", "-c"]);
    assert!(!asked.locked().is_empty());
    let service = echo();
    let (mut b, _) = world.front();
    let (id, port) = forwarded(&mut b, json!({ "host": "s1>s2", "port": service }));
    assert!(echoed(port));
    b.send("cancel", json!({ "id": id }), &[]);
    assert_eq!(b.next().0.error, None);
    wait_until("不再听", || !echoed(port));
    // 主机的名单里停用了：断开
    let mut s2 = world
        .host
        .remote
        .workspaces
        .get()
        .server("s2")
        .unwrap()
        .clone();
    s2.disabled = true;
    let off = Op::SetServer { server: s2 };
    let applied = json!({ "ops": [off] });
    let (mut c, _) = world.front();
    joined(&mut c, world.hello(json!({})));
    c.call("state.apply", applied);
    dropped(&mut a);
}

#[test]
fn 里面有会话的链路没人用也不收_会话没了才收() {
    let world = world(false);
    world.host.install();
    reachable(&world.local, &world.server(), true);
    let (mut a, _) = world.front();
    joined(&mut a, world.hello(json!({})));
    let open = json!({ "cwd": world.dir.0, "cols": 80, "rows": 24 });
    let stream = a.send("term.open", open, &[]);
    let (opened, _) = a.next();
    assert_eq!((opened.id, opened.error), (stream, None));
    drop(a);
    wait_until("前端走了", || world.host.conns() == 1);
    for _ in 0..5 {
        world.local.hosts.sweep(Duration::ZERO);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(world.local.hosts.busy());
    for session in world.host.remote.terms.sessions() {
        assert!(world.host.remote.terms.close(&session.term));
    }
    wait_until("收掉", || {
        world.local.hosts.sweep(Duration::ZERO);
        !world.local.hosts.busy()
    });
}

/// 「主机上」的一个服务：收到什么回什么。返回它的端口。
fn echo() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut back = stream.try_clone().unwrap();
            std::thread::spawn(move || io::copy(&mut &stream, &mut back));
        }
    });
    port
}

/// 经这台电脑的 `port` 说一句，对面原样回一句。
fn echoed(port: u16) -> bool {
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut back = [0u8; 4];
    stream.write_all(b"ping").is_ok() && stream.read_exact(&mut back).is_ok() && &back == b"ping"
}

/// `host.forward`，等到开起来（途中不该有提问）：返回请求的编号和这台电脑上监听的端口。
fn forwarded(client: &mut Client, params: Value) -> (u64, u16) {
    let id = client.send("host.forward", params, &[]);
    let (opened, _) = client.next();
    assert!(opened.ask.is_none(), "不该问：{:?}", opened.ask);
    assert_eq!(opened.error, None);
    assert_eq!((opened.id, opened.chunk), (id, true));
    let port = opened.result.unwrap()["port"].as_u64().expect("监听的端口");
    (id, port as u16)
}

/// 点名要一个空着的端口，写进 `params`，开起来。挑好以后转眼被别的程序占了的，换一个再要。
fn wanted(client: &mut Client, params: &mut Value) -> u16 {
    for _ in 0..10 {
        let port = spare_port();
        params["listen"] = json!(port);
        let id = client.send("host.forward", params.clone(), &[]);
        let (opened, _) = client.next();
        assert_eq!(opened.id, id);
        match opened.error {
            None => {
                assert_eq!(opened.result.unwrap()["port"], port);
                return port;
            }
            Some(error) => assert_eq!(error.code, ErrorCode::Conflict, "{}", error.message),
        }
    }
    panic!("十个端口都被占着");
}

/// 转的是另一台 kuaid 开出来、只听 127.0.0.1 的端口（`ipv4`）：直接连这个地址，不写 localhost。
#[test]
fn 端口转发_转另一台_kuaid_开的端口时连_127_0_0_1() {
    let world = world(false);
    let service = echo();
    let (mut a, _) = world.front();
    let ask = json!({ "host": "s1", "port": service, "ipv4": true });
    let (id, port) = forwarded(&mut a, ask);
    assert!(echoed(port));
    let rule = format!("127.0.0.1:{port}:127.0.0.1:{service}");
    assert_eq!(world.host.forwards(), [rule]);
    a.send("cancel", json!({ "id": id }), &[]);
}

#[test]
fn 端口转发_开起来回本机端口_接得通_取消就停() {
    let world = world(false);
    let service = echo();
    let (mut a, _) = world.front();
    // 主机上的那个端口在这台电脑上被占着（测试里两头是同一台）：换一个空着的
    let ask = json!({ "host": "s1", "port": service });
    let (id, port) = forwarded(&mut a, ask.clone());
    assert_ne!(port, service);
    assert!(echoed(port));
    assert_eq!(world.host.targets(), ["u@fake"]);
    let rule = format!("127.0.0.1:{port}:localhost:{service}");
    assert_eq!(world.host.forwards(), [rule]);
    // 只登录，不在主机上执行什么；不占链路；开着的时候常驻进程不算闲着
    assert!(world.host.runs().is_empty());
    assert_eq!(world.host.conns(), 0);
    assert!(world.local.hosts.busy());

    // 取消：ssh 结束，这台电脑上不再听
    a.send("cancel", json!({ "id": id }), &[]);
    let (ended, _) = a.next();
    assert_eq!((ended.id, ended.chunk), (id, false));
    assert_eq!(ended.error, None);
    assert_eq!(world.host.last().exit(), Some(None));
    assert!(!world.local.hosts.busy());
    wait_until("不再听", || !echoed(port));

    // 点名要的端口：空着就用它；被占着、又不许换的报错，不起 ssh
    let mut strict = ask.clone();
    strict["strict"] = json!(true);
    let wanted = wanted(&mut a, &mut strict);
    assert!(echoed(wanted));
    let taken = failed(&mut a, "host.forward", strict.clone());
    assert_eq!(taken.code, ErrorCode::Conflict);
    assert!(
        taken.message.contains(&wanted.to_string()),
        "{}",
        taken.message
    );
    assert_eq!(world.host.forwards().len(), 2);
    // 许换的：换一个
    strict["strict"] = json!(false);
    let (_, other) = forwarded(&mut a, strict);
    assert_ne!(other, wanted);

    // 登录上了、ssh 却没听上（查的时候空着，转眼被占了）：换一个再开，总不行的说端口被占，不算登录失败
    let before = world.host.forwards().len();
    world.host.no_forward.store(1, Ordering::SeqCst);
    let (id, port) = forwarded(&mut a, ask.clone());
    assert!(echoed(port));
    assert_eq!(world.host.forwards().len(), before + 2);
    a.send("cancel", json!({ "id": id }), &[]);
    let (ended, _) = a.next();
    assert_eq!((ended.id, ended.error), (id, None));
    world.host.no_forward.store(3, Ordering::SeqCst);
    let late = failed(&mut a, "host.forward", ask);
    assert_eq!(late.code, ErrorCode::Conflict);
    assert!(late.details.is_null(), "{}", late.details);

    // 不像样的参数
    let bad = failed(&mut a, "host.forward", json!({ "host": "s1", "port": 0 }));
    assert_eq!(bad.code, ErrorCode::BadRequest);
    // 前端断开：开着的两条跟着停
    assert!(world.local.hosts.busy());
    drop(a);
    wait_until("都停了", || !world.local.hosts.busy());
}

#[test]
fn 端口转发_登录要密码_问发起的前端_答过的不再问() {
    let world = world(true);
    world.host.require("pw");
    let service = echo();
    let (mut a, _) = world.front();
    let forward = json!({ "host": "s1", "port": service });

    // 答错：登录被拒绝，错误带着细节
    let id = a.send("host.forward", forward.clone(), &[]);
    let ask = a.next().0.ask.expect("要问密码");
    assert_eq!((ask.request, ask.server.as_deref()), (id, Some("s1")));
    a.send("answer", json!({ "id": ask.id, "answer": "wrong" }), &[]);
    let (refused, _) = a.next();
    assert_eq!(refused.id, id);
    let failure: DialFailure = serde_json::from_value(refused.error.unwrap().details).unwrap();
    assert!(failure.denied);
    assert_eq!(failure.at, FailedAt::Login);
    assert!(!world.local.hosts.busy());

    // 答对：开起来，这个密码记下
    let id = a.send("host.forward", forward.clone(), &[]);
    let ask = a.next().0.ask.expect("要问密码");
    a.send("answer", json!({ "id": ask.id, "answer": "pw" }), &[]);
    let (opened, _) = a.next();
    assert_eq!((opened.id, opened.chunk), (id, true));
    let port = opened.result.unwrap()["port"].as_u64().unwrap() as u16;
    assert!(echoed(port));
    let known = world.local.hosts.secret(&world.server());
    assert_eq!(known.as_deref(), Some("pw"));

    // 再开一条、之后连这台主机：都不再问
    let (_, second) = forwarded(&mut a, forward);
    assert!(second != port && echoed(second));
    world.host.install();
    let (mut b, _) = world.front();
    assert_eq!(
        joined(&mut b, world.hello(json!({})))["build"],
        "9.9.9-remote"
    );
    // 主机问了四次：答错的、答对的，后两次是自动回答的
    assert_eq!(world.host.asked(), 4);
}

#[test]
fn 端口转发_ssh_断了_名单改了_带着原因结束() {
    let world = world(false);
    let service = echo();
    let (mut keeper, _) = world.front();
    let (mut a, _) = world.front();
    let ask = json!({ "host": "s1", "port": service });

    // ssh 断了：带着它最后说的话
    let (id, _) = forwarded(&mut a, ask.clone());
    world
        .host
        .last()
        .die("client_loop: send disconnect: Connection reset");
    let (ended, _) = a.next();
    assert_eq!(ended.id, id);
    let error = ended.error.expect("断开的原因");
    assert_eq!(error.code, ErrorCode::Failed);
    assert!(
        error.message.contains("Connection reset"),
        "{}",
        error.message
    );
    assert!(error.details.is_null());
    assert!(!world.local.hosts.busy());

    // 只改名字、改转不转发 ssh-agent：开着的不动
    let (id, port) = forwarded(&mut a, ask.clone());
    let mut server = world.server();
    (server.name, server.forward_agent) = ("改了名".into(), true);
    keeper.call("state.apply", set_server(&server));
    assert!(echoed(port));
    // 改了地址：照旧地址开着的停掉，说明原因
    server.destination = "u@moved".into();
    keeper.call("state.apply", set_server(&server));
    let (ended, _) = a.next();
    assert_eq!(ended.id, id);
    assert_eq!(ended.error.unwrap().message, "主机设置已更改，已断开");
    assert!(!world.local.hosts.busy());
    // 再开是照新地址登录的
    let (id, _) = forwarded(&mut a, ask.clone());
    assert_eq!(world.host.targets().pop().as_deref(), Some("u@moved"));

    // 停用：开着的停掉，再开不给开
    server.disabled = true;
    keeper.call("state.apply", set_server(&server));
    let (ended, _) = a.next();
    assert_eq!(ended.id, id);
    assert_eq!(ended.error.unwrap().message, "主机设置已更改，已断开");
    let off = failed(&mut a, "host.forward", ask);
    assert_eq!(
        (off.code, off.message.as_str()),
        (ErrorCode::Conflict, "主机已停用")
    );
    // 名单里没有的；经停用的这台连的也不给开
    let missing = failed(
        &mut a,
        "host.forward",
        json!({ "host": "nope", "port": 80 }),
    );
    assert_eq!(missing.code, ErrorCode::NotFound);
    let nested = json!({ "host": "s1>s2", "port": 80 });
    let nested = failed(&mut a, "host.forward", nested);
    assert_eq!(
        (nested.code, nested.message.as_str()),
        (ErrorCode::Conflict, "主机已停用")
    );
    assert_eq!(world.host.forwards().len(), 3);
}

#[test]
fn 端口转发_登录途中取消_常驻进程要退出_都停() {
    let world = world(false);
    let service = echo();
    let (mut a, _) = world.front();
    let ask = json!({ "host": "s1", "port": service });

    // 登录还卡着就取消：ssh 结束，不报错
    world.host.hold(true);
    let id = a.send("host.forward", ask.clone(), &[]);
    wait_until("在登录", || world.host.forwards().len() == 1);
    a.send("cancel", json!({ "id": id }), &[]);
    let (ended, _) = a.next();
    assert_eq!((ended.id, ended.error), (id, None));
    assert_eq!(world.host.last().exit(), Some(None));
    world.host.hold(false);

    // 常驻进程要退出、升级：开着的停掉
    let (id, port) = forwarded(&mut a, ask);
    world.local.hosts.stop_all();
    let (ended, _) = a.next();
    assert_eq!(ended.id, id);
    assert_eq!(ended.error.unwrap().message, "主机连接已关闭");
    wait_until("不再听", || !echoed(port));
    assert!(!world.local.hosts.busy());
}

/// 只做转发的 ssh 的规则（`127.0.0.1:本机端口:localhost:主机上的端口`）里的两个端口。
fn rule_ports(rule: &str) -> (u16, u16) {
    let ports: Vec<u16> = rule
        .split(':')
        .filter_map(|part| part.parse().ok())
        .collect();
    (ports[0], ports[1])
}

#[test]
fn 名下的主机转发端口_主机转到它那边_这边再转过来_取消两段都停() {
    let world = world(false);
    world.list_far(false);
    let service = echo();
    // 到主机的链路先有着（前端连过它）
    let (mut keeper, _) = world.front();
    let hello = world.hello(json!({ "bundle": world.bundle.clone() }));
    assert_eq!(joined(&mut keeper, hello)["build"], "9.9.9-remote");
    let (mut a, _) = world.front();
    let (id, port) = forwarded(&mut a, json!({ "host": "s1>s2", "port": service }));
    assert!(echoed(port));
    // 主机照自己的名单起 ssh，把名下那台的端口转到它那边一个空着的端口；这边再转那个端口
    let far = world.far.forwards();
    assert_eq!(far.len(), 1);
    let (middle, target) = rule_ports(&far[0]);
    assert_eq!(target, service);
    // 要转的是用户的端口：主机那边照样连 localhost（只听 ::1 的服务也连得上）
    assert!(
        far[0].ends_with(&format!(":localhost:{service}")),
        "{}",
        far[0]
    );
    assert_eq!(world.far.targets(), ["u@far"]);
    // 它那边的端口只听 127.0.0.1，直接写这个地址
    let near = format!("127.0.0.1:{port}:127.0.0.1:{middle}");
    assert_eq!(world.host.forwards(), [near]);
    // 名下那台不用连 kuaid；到主机的链路开着时不算没人用
    assert_eq!(world.far.conns(), 0);
    drop(keeper);
    world.local.hosts.sweep(Duration::ZERO);
    assert!(echoed(port));

    // 取消：两段的 ssh 都结束
    a.send("cancel", json!({ "id": id }), &[]);
    let (ended, _) = a.next();
    assert_eq!((ended.id, ended.error), (id, None));
    wait_until("两段都停", || {
        world.host.last().exit().is_some() && world.far.last().exit().is_some()
    });
    wait_until("不再听", || !echoed(port));
    // 转发不再占着到主机的链路：没人用了就收掉
    wait_until("到主机的链路收掉", || {
        world.local.hosts.sweep(Duration::ZERO);
        !world.local.hosts.busy()
    });
}

#[test]
fn 名下的主机转发端口_要密码经这边问_它那边停了这边跟着停() {
    let world = world(false);
    world.list_far(true);
    world.far.require("pw2");
    let service = echo();
    let (mut keeper, _) = world.front();
    let hello = world.hello(json!({ "bundle": world.bundle.clone() }));
    joined(&mut keeper, hello);
    let (mut a, _) = world.front();
    let ask = json!({ "host": "s1>s2", "port": service });

    // 名下那台的密码：主机替它的 ssh 问，经这边问前端，问的是哪台写成主机的键加它名单里的 id
    let id = a.send("host.forward", ask.clone(), &[]);
    let asked = a.next().0.ask.expect("要问密码");
    assert_eq!(asked.request, id);
    assert_eq!(
        (asked.server.as_deref(), asked.retry),
        (Some("s1>s2"), false)
    );
    a.send("answer", json!({ "id": asked.id, "answer": "pw2" }), &[]);
    let (opened, _) = a.next();
    assert_eq!((opened.id, opened.chunk, opened.error), (id, true, None));
    let port = opened.result.unwrap()["port"].as_u64().unwrap() as u16;
    assert!(echoed(port));

    // 主机那边的 ssh 断了：这边的也停，带着它说的原因
    world
        .far
        .last()
        .die("client_loop: send disconnect: Connection reset");
    let (ended, _) = a.next();
    assert_eq!(ended.id, id);
    let error = ended.error.expect("停下的原因");
    assert!(
        error.message.contains("Connection reset"),
        "{}",
        error.message
    );
    wait_until("这边的 ssh 也结束", || {
        world.host.last().exit().is_some()
    });
    wait_until("不再听", || !echoed(port));

    // 再开：主机记着答对的密码，不再问；主机的名单里名下那台改了地址，它那边停，这边跟着停
    let (id, port) = forwarded(&mut a, ask);
    assert!(echoed(port));
    let listed = world.host.remote.workspaces.get();
    let moved = Server {
        destination: "u@far2".into(),
        ..listed.server("s2").unwrap().clone()
    };
    // 经通到主机的那条连接改它的名单
    keeper.call("state.apply", set_server(&moved));
    let (ended, _) = a.next();
    assert_eq!(ended.id, id);
    assert_eq!(ended.error.unwrap().message, "主机设置已更改，已断开");
    wait_until("不再听", || !echoed(port));
}

#[test]
fn 主机名下的主机_经它转接_装上再握手_各是各的链路() {
    let world = world(false);
    world.list_far(false);
    let (mut a, _) = world.front();
    // 主机、它名下的那台都没装 kuaid：都装前端随带的那一版；回的是名下那台的握手结果
    let hello = joined(&mut a, world.hello_far(json!({})));
    assert_eq!(hello["build"], "8.8.8-far");
    // 连名下那台的 ssh 是主机照自己的名单起的：问（没装）、装、再连
    assert_eq!(world.far.targets(), ["u@far"; 3]);
    let runs = world.far.runs();
    assert!(runs[0].contains("/.kuai/2.2.0-test/kuaid") && runs[0].contains("--connect"));
    assert!(!runs[1].contains("--connect"), "{runs:?}");
    assert_eq!(runs[2], runs[0]);
    let installed = world.far.installed.locked().clone();
    assert_eq!(installed.as_deref(), Some(&b"fake-kuaid"[..]));
    // 主机上只有链路自己的连接（转接在它上面，不占虚拟连接）；名下那台：链路自己的，加这个前端的
    assert_eq!((world.host.conns(), world.far.conns()), (1, 2));

    // 之后这条连接上的消息都原样到名下那台，带负载的也是
    assert_eq!(build_of(&mut a), "8.8.8-far");
    let repo = world.dir.0.join("far");
    let note = json!({ "repo": repo, "path": "note.txt" });
    a.send("fs.write", note.clone(), "经两段写的".as_bytes());
    assert_eq!(a.next().0.error, None);
    assert_eq!(
        std::fs::read_to_string(repo.join("note.txt")).unwrap(),
        "经两段写的"
    );
    a.send("fs.read", note, &[]);
    assert_eq!(a.next().1, "经两段写的".as_bytes());

    // 连主机的共用到主机的那条链路，再来连名下那台的共用名下那台的：都不再起 ssh
    let (mut b, _) = world.front();
    assert_eq!(
        joined(&mut b, world.hello(json!({})))["build"],
        "9.9.9-remote"
    );
    let (mut c, _) = world.front();
    assert_eq!(
        joined(&mut c, world.hello_far(json!({})))["build"],
        "8.8.8-far"
    );
    assert_eq!((world.host.runs().len(), world.far.runs().len()), (3, 3));
    assert_eq!((world.host.conns(), world.far.conns()), (2, 3));

    // 到主机的链路上没有前端了，转接还用着它：不收
    drop(b);
    wait_until("主机上关掉断开的那条", || world.host.conns() == 1);
    world.local.hosts.sweep(Duration::ZERO);
    assert_eq!(build_of(&mut a), "8.8.8-far");
    assert_eq!(build_of(&mut c), "8.8.8-far");

    // 名下那台的前端都走了：它的链路到时间收掉，主机上那个 ssh 跟着结束；到主机的那条这才没人用
    drop((a, c));
    wait_until("名下那台只剩链路自己的连接", || {
        world.far.conns() == 1
    });
    world.local.hosts.sweep(Duration::ZERO);
    wait_until("主机起的 ssh 结束", || world.far.conns() == 0);
    assert_eq!(world.far.last().exit(), Some(None));
    assert_eq!(world.host.conns(), 1);
    wait_until("到主机的链路也收掉", || {
        world.local.hosts.sweep(Duration::ZERO);
        !world.local.hosts.busy()
    });
    wait_until("主机上的连接都没了", || world.host.conns() == 0);
}

#[test]
fn 名下那台的链路断了_到主机的还在_到主机的断了_名下那台的跟着断() {
    let world = world(false);
    world.list_far(false);
    world.host.install();
    world.far.install();
    let (mut a, _) = world.front();
    assert_eq!(
        joined(&mut a, world.hello_far(json!({})))["build"],
        "8.8.8-far"
    );
    assert_eq!((world.host.runs().len(), world.far.runs().len()), (1, 1));

    // 主机到名下那台的 ssh 断了：前端收到 ssh 最后说的话；到主机的链路还在，再连只起后一段
    world
        .far
        .last()
        .die("Connection to far closed by remote host.");
    let reason = dropped(&mut a);
    assert!(reason.contains("closed by remote host"), "{reason}");
    assert_eq!(world.host.conns(), 1);
    let (mut b, _) = world.front();
    assert_eq!(
        joined(&mut b, world.hello_far(json!({})))["build"],
        "8.8.8-far"
    );
    assert_eq!((world.host.runs().len(), world.far.runs().len()), (1, 2));

    // 到主机的 ssh 断了：转接跟着没了，名下那台的前端被挂断；再连两段都重新拨
    world.host.last().die("Connection to fake closed.");
    dropped(&mut b);
    wait_until("名下那台上的连接都没了", || {
        world.far.conns() == 0
    });
    let (mut c, _) = world.front();
    assert_eq!(
        joined(&mut c, world.hello_far(json!({})))["build"],
        "8.8.8-far"
    );
    assert_eq!((world.host.runs().len(), world.far.runs().len()), (2, 3));
    assert_eq!(build_of(&mut c), "8.8.8-far");
}

#[test]
fn 名下的主机要密码_经这边问前端_答对的主机记着_之后不再问() {
    let world = world(false);
    world.list_far(true);
    world.host.install();
    world.far.require("pw2");
    let (mut a, _) = world.front();

    // 答错：登录被拒绝，错误里带着细节
    let id = a.send("hello", world.hello_far(json!({})), &[]);
    let ask = a.next().0.ask.expect("要问密码");
    assert_eq!(ask.request, id);
    assert!(ask.prompt.contains("password"), "{}", ask.prompt);
    // 问的是哪台：主机的键加它名单里那台的 id
    assert_eq!((ask.server.as_deref(), ask.retry), (Some("s1>s2"), false));
    a.send("answer", json!({ "id": ask.id, "answer": "wrong" }), &[]);
    let (refused, _) = a.next();
    assert_eq!(refused.id, id);
    let failure: DialFailure = serde_json::from_value(refused.error.unwrap().details).unwrap();
    assert!(failure.denied && failure.needs_user());
    assert_eq!(failure.at, FailedAt::Login);
    // 到主机的链路留着
    assert_eq!(world.host.conns(), 1);

    // 答对：只问这一次，后面装、再连的两次 ssh 主机自己答
    let id = a.send("hello", world.hello_far(json!({})), &[]);
    let ask = a.next().0.ask.expect("要问密码");
    assert_eq!((ask.request, ask.retry), (id, false));
    a.send("answer", json!({ "id": ask.id, "answer": "pw2" }), &[]);
    let (installing, _) = a.next();
    assert!(installing.chunk && installing.ask.is_none());
    let (greeted, _) = a.next();
    assert_eq!(greeted.result.unwrap()["build"], "8.8.8-far");
    // 名下那台问了四次：答错的一次，之后三次 ssh 各一次
    assert_eq!(world.far.asked(), 4);

    // 名下那台的链路断了，后台重连（不许问人）：主机用登录用上过的密码
    world.far.last().die("");
    dropped(&mut a);
    let (mut b, _) = world.front();
    let quiet = world.hello_far(json!({ "quiet": true }));
    assert_eq!(joined(&mut b, quiet)["build"], "8.8.8-far");
    assert_eq!(world.far.asked(), 5);
    assert_eq!(world.host.runs().len(), 1);
}

#[test]
fn 名下的主机_没有的_停用的说清原因_取消和改名单都停() {
    let world = world(false);
    world.host.install();
    world.far.install();
    let (mut a, _) = world.front();
    // 主机的名单里没有
    let missing = refused(&mut a, world.hello_far(json!({})));
    assert_eq!(missing.code, ErrorCode::NotFound);
    assert!(missing.message.contains("s2"), "{}", missing.message);
    // 本机的名单里没有前面那台
    let mut nowhere = world.hello_far(json!({}));
    nowhere["host"] = json!("nope>s2");
    let missing = refused(&mut a, nowhere);
    assert_eq!(missing.code, ErrorCode::NotFound);
    assert!(missing.message.contains("nope"), "{}", missing.message);
    // 主机的名单里它停用着
    world.list_far(false);
    let remote = &world.host.remote;
    let listed = remote.workspaces.get().server("s2").unwrap().clone();
    let off = Server {
        disabled: true,
        ..listed.clone()
    };
    remote
        .workspaces
        .apply(&[Op::SetServer { server: off }])
        .unwrap();
    let disabled = refused(&mut a, world.hello_far(json!({})));
    assert_eq!(
        (disabled.code, disabled.message.as_str()),
        (ErrorCode::Conflict, "主机已停用")
    );
    remote
        .workspaces
        .apply(&[Op::SetServer { server: listed }])
        .unwrap();
    // 都没去连名下那台；到主机的链路是通的
    assert!(world.far.runs().is_empty());
    assert_eq!(world.host.conns(), 1);

    // 登录还卡着就取消：主机上那个 ssh 结束，位置不占
    world.far.hold(true);
    let id = a.send("hello", world.hello_far(json!({})), &[]);
    wait_until("在登录", || world.far.runs().len() == 1);
    a.send("cancel", json!({ "id": id }), &[]);
    let (cancelled, _) = a.next();
    assert_eq!(cancelled.id, id);
    assert_eq!(cancelled.error.unwrap().code, ErrorCode::Cancelled);
    wait_until("主机起的 ssh 结束", || {
        world.far.last().exit() == Some(None)
    });
    world.far.hold(false);
    assert_eq!(build_of(&mut a), "1.0.0-local");

    // 连上以后本机名单里前面那台改了地址：两条链路都断开，前端收到的是这个原因
    assert_eq!(
        joined(&mut a, world.hello_far(json!({})))["build"],
        "8.8.8-far"
    );
    let (mut editor, _) = world.front();
    let moved = Server {
        destination: "u@elsewhere".into(),
        ..world.server()
    };
    editor.call("state.apply", set_server(&moved));
    assert_eq!(dropped(&mut a), "主机设置已更改，已断开");
    wait_until("两台上的连接都没了", || {
        world.far.conns() == 0 && world.host.conns() == 0
    });
    assert!(!world.local.hosts.busy());
}

#[test]
fn 存着的私钥口令只用公钥登录不上_不带它再连一次_主机问的交给前端() {
    // 用密钥登录的主机，存着私钥口令；主机问一句像解私钥的话，答案是别的（比如动态口令）
    let world = world(false);
    world.host.install();
    world.host.require("otp");
    *world.host.prompt.locked() = "Enter passphrase for key '/k/id': ".into();
    let (mut keeper, _) = world.front();
    let set = json!({ "host": "s1", "secret": "口令" });
    assert_eq!(keeper.call("host.secret.set", set)["status"], "usable");

    // 不许问人的：带着存着的口令试一次，被拒绝就算连不上，不再连
    let (mut a, _) = world.front();
    let quiet = world.hello(json!({ "quiet": true }));
    let failure: DialFailure =
        serde_json::from_value(refused_quietly(&mut a, quiet).details).unwrap();
    assert!(failure.denied);
    assert_eq!((world.host.runs().len(), world.host.asked()), (1, 1));

    // 人在等的：头一次自动回答了口令、被拒绝；再连一次不带它，主机问的交给前端
    let id = a.send("hello", world.hello(json!({})), &[]);
    let ask = a.next().0.ask.expect("要问");
    assert_eq!((ask.request, ask.retry), (id, false));
    assert!(ask.prompt.contains("passphrase"), "{}", ask.prompt);
    a.send("answer", json!({ "id": ask.id, "answer": "otp" }), &[]);
    let (greeted, _) = a.next();
    assert_eq!(greeted.id, id);
    assert_eq!(greeted.result.unwrap()["build"], "9.9.9-remote");
    assert_eq!((world.host.runs().len(), world.host.asked()), (3, 3));
    // 头一次那个 ssh 只用公钥认证，再连的那次不限
    let only_key = |index: usize| {
        let sessions = world.host.options.locked();
        sessions[index].contains(&"PreferredAuthentications=publickey".to_string())
    };
    assert!(only_key(1) && !only_key(2));
}

#[test]
fn 主机的名单里名下那台改了_停用了_它起的_ssh_结束_再连照新的() {
    let world = world(false);
    world.list_far(false);
    world.host.install();
    world.far.install();
    let (mut a, _) = world.front();
    assert_eq!(
        joined(&mut a, world.hello_far(json!({})))["build"],
        "8.8.8-far"
    );
    // 在主机上改它的名单：经一条通到主机的连接
    let (mut editor, _) = world.front();
    assert_eq!(
        joined(&mut editor, world.hello(json!({})))["build"],
        "9.9.9-remote"
    );
    let listed = world.host.remote.workspaces.get();
    let listed = listed.server("s2").unwrap().clone();

    // 改名字：连接不动
    let renamed = Server {
        name: "换了名字".into(),
        ..listed.clone()
    };
    editor.call("state.apply", set_server(&renamed));
    assert_eq!(build_of(&mut a), "8.8.8-far");

    // 改地址：主机结束照旧地址起的那个 ssh，前端被挂断；再连照新地址
    let moved = Server {
        destination: "u@far2".into(),
        ..renamed
    };
    editor.call("state.apply", set_server(&moved));
    dropped(&mut a);
    let (mut b, _) = world.front();
    assert_eq!(
        joined(&mut b, world.hello_far(json!({})))["build"],
        "8.8.8-far"
    );
    assert_eq!(world.far.targets(), ["u@far", "u@far2"]);

    // 停用：连着的断开，不再给连（这台电脑的 kuaid 读名单时就拦下了；直接请主机转接也不给）
    let off = Server {
        disabled: true,
        ..moved
    };
    editor.call("state.apply", set_server(&off));
    dropped(&mut b);
    let (mut c, _) = world.front();
    let refused_far = refused(&mut c, world.hello_far(json!({})));
    assert_eq!(
        (refused_far.code, refused_far.message.as_str()),
        (ErrorCode::Conflict, "主机已停用")
    );
    let relay = json!({ "server": "s2", "command": "true" });
    let refused_relay = failed(&mut editor, "relay.open", relay);
    assert_eq!(refused_relay.code, ErrorCode::Conflict);
    assert_eq!(world.far.runs().len(), 2);
    // 到主机的链路一直是那一条
    assert_eq!(build_of(&mut editor), "9.9.9-remote");
    assert_eq!(world.host.runs().len(), 1);
}

#[test]
fn 同步_经链路和名单里的主机交换_不许问人() {
    use fr_core::store::Host;
    let world = world(false);
    // 主机上有够新的固定入口：后台拨号不装东西
    world.host.entry.store(true, Ordering::SeqCst);
    let host = |id: &str, name: &str, destination: &str| Host {
        id: id.into(),
        name: name.into(),
        destination: destination.into(),
        ..Default::default()
    };
    (world.local.workspaces)
        .apply(&[Op::PutHost {
            host: host("h1", "web", "10.0.0.1"),
        }])
        .unwrap();
    (world.host.remote.workspaces)
        .apply(&[Op::PutHost {
            host: host("h2", "nas", "10.0.0.8"),
        }])
        .unwrap();
    crate::replica::exchange(&world.local, &world.server()).unwrap();
    let names = |shared: &Shared| {
        let mut names: Vec<String> = (shared.workspaces.get().hosts.into_iter())
            .map(|host| host.name)
            .collect();
        names.sort();
        names
    };
    assert_eq!(names(&world.local), ["nas", "web"]);
    assert_eq!(names(&world.host.remote), ["nas", "web"]);
    let (a, b) = (
        world.local.replica.status(&world.local),
        world.host.remote.replica.status(&world.host.remote),
    );
    assert_eq!(a.digests, b.digests);

    // 要密码的主机：不许问人，直接失败，不卡住
    let mut server = world.server();
    server.password_auth = true;
    (world.local.workspaces)
        .apply(&[Op::SetServer {
            server: server.clone(),
        }])
        .unwrap();
    world.local.hosts.stop_all();
    world.host.require("pw");
    let started = std::time::Instant::now();
    assert!(crate::replica::exchange(&world.local, &server).is_err());
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn 同步_本机改了_过一会儿自己推给名单里的主机() {
    use fr_core::store::Host;
    let world = world(false);
    world.host.entry.store(true, Ordering::SeqCst);
    crate::replica::start(&world.local);
    let host = Host {
        id: "h1".into(),
        name: "web".into(),
        destination: "10.0.0.1".into(),
        ..Default::default()
    };
    (world.local.workspaces)
        .apply(&[Op::PutHost { host }])
        .unwrap();
    let remote = world.host.remote.clone();
    wait_until("主机推过去", || {
        !remote.workspaces.get().hosts.is_empty()
    });
    assert_eq!(remote.workspaces.get().hosts[0].name, "web");
    // 本机在「参与的主机」里报了自己的摘要
    let me = world.local.workspaces.machine().to_string();
    wait_until("报了自己", || {
        remote.workspaces.get().replica.members.contains_key(&me)
            || world
                .local
                .workspaces
                .get()
                .replica
                .members
                .contains_key(&me)
    });
}

#[test]
fn 找路_经名单里的主机开连接_字节来回_结果记下() {
    use fr_core::store::Host;
    let world = world(false);
    world.host.entry.store(true, Ordering::SeqCst);
    // 只有主机那边连得到的服务：先打招呼（同 sshd），再收到什么回什么，前面加上 pong:
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.write_all(b"hi;").unwrap();
        let mut buf = [0u8; 64];
        let n = stream.read(&mut buf).unwrap();
        let mut reply = b"pong:".to_vec();
        reply.extend_from_slice(&buf[..n]);
        stream.write_all(&reply).unwrap();
    });
    let host = Host {
        id: "h1".into(),
        name: "web".into(),
        destination: "10.0.0.1".into(),
        ..Default::default()
    };
    (world.local.workspaces)
        .apply(&[Op::PutHost { host }])
        .unwrap();
    let (mut a, _) = world.front();
    let plan = a.call(
        "ssh.route",
        json!({ "host": "h1", "to_host": "127.0.0.1", "to_port": port }),
    );
    let steps = plan["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 2);
    assert_eq!(
        (steps[0]["via"].as_str(), steps[0]["wait"].as_u64()),
        (None, Some(3000))
    );
    assert_eq!(steps[1]["via"], "s1");
    let run = plan["run"].as_u64().unwrap();
    // 直连不通（报上来），经 s1 开
    a.send(
        "ssh.route.report",
        json!({ "run": run, "step": 0, "ok": false, "said": "超时（3 秒）" }),
        &[],
    );
    let open = json!({
        "host": "127.0.0.1", "port": port, "wait": 3000, "via": "s1", "run": run, "step": 1,
    });
    let id = a.send("net.open", open, &[]);
    let mut got = Vec::new();
    let end = loop {
        let (response, payload) = a.next();
        assert_eq!(response.id, id, "{response:?}");
        if response.chunk {
            assert!(!response.err, "{}", String::from_utf8_lossy(&payload));
            // 连上了（头一块来了）才写：没连上的不吃掉写的
            if got.is_empty() {
                a.send("relay.input", json!({ "relay": id, "eof": true }), b"ping");
            }
            got.extend_from_slice(&payload);
            continue;
        }
        break response;
    };
    assert_eq!(got, b"hi;pong:ping");
    assert_eq!(end.error, None);
    // 结果记下了：从本机连 h1，直连不通、经 s1 通了
    let store = world.local.workspaces.get();
    let me = world.local.workspaces.machine().to_string();
    assert_eq!(store.last_route("h1", &me), Some("s1"));
    let tries = store.route_tries("h1", &me).unwrap();
    assert!(!tries[fr_core::store::DIRECT].ok);

    // 主机那边也连不上的：报原因
    let refused = spare_port();
    let open = json!({ "host": "127.0.0.1", "port": refused, "wait": 8000, "via": "s1" });
    let error = failed_or_said(&mut a, open);
    assert!(error.contains(fr_core::i18n::tr("连接被拒绝")), "{error}");
}

#[test]
fn 插件在别的主机上开的网页_经链路转给浏览器() {
    use crate::web::Web;
    use fr_core::plugins::{TicketAsk, WebPage};
    let world = world(false);
    world.host.entry.store(true, Ordering::SeqCst);
    let web = &world.local.web;
    web.set_verify(Box::new(|typed| Ok(typed == "right")));
    let set = fr_core::web::Set {
        enabled: Some(true),
        port: Some(spare_port()),
        origin: None,
    };
    let port = Web::set(&world.local, set).unwrap().listening.unwrap();
    // 每条连接只有一个请求，读到头
    let send = |head: &str, body: &str| {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let text = format!(
            "{head} HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: http://localhost:{port}\r\n\
             X-Kuai: 1\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(text.as_bytes()).unwrap();
        let mut reply = String::new();
        let _ = stream.read_to_string(&mut reply);
        reply
    };
    assert!(send("POST /api/login", r#"{"password":"right"}"#).starts_with("HTTP/1.1 200"));
    let browser = web.status().browsers[0].id.clone();

    // 插件在主机 s1 上
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let own = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut buf = [0u8; 1024];
            let got = stream.read(&mut buf).unwrap();
            let first = String::from_utf8_lossy(&buf[..got]);
            let first = first.lines().next().unwrap_or_default().to_string();
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{first}",
                    first.len()
                )
                .as_bytes(),
            );
        }
    });
    let opens = &world.host.remote.native.plugins().opens;
    let held = opens.add("vnc", "connect", "办公室");
    let page = |port| WebPage {
        port,
        path: "/0123456789abcdef/".into(),
        height: 0,
    };
    held.web(page(own)).unwrap();
    let ask = |host: &str, view: &str| {
        let ask = TicketAsk {
            host: host.into(),
            view: view.into(),
        };
        crate::web::ticket(&world.local, Some(&browser), &ask)
    };
    assert!(ask("", &held.key).is_err(), "网关这台没有这一样");
    assert!(ask("s1", "k0").is_err());
    assert!(ask("s9", &held.key).is_err());
    let path = ask("s1", &held.key).unwrap().path;
    let reply = send(&format!("GET {path}a?b=1"), "");
    assert!(
        reply.ends_with("\r\n\r\nGET /0123456789abcdef/a?b=1 HTTP/1.1"),
        "{reply}"
    );
    assert!(reply.contains("sandbox allow-scripts allow-forms"));
    // 端口上没人听了：说原因
    held.web(page(spare_port())).unwrap();
    wait_until("换到新的端口", || {
        send(&format!("GET {path}"), "").starts_with("HTTP/1.1 502")
    });
    drop(held);
    wait_until("票作废", || {
        send(&format!("GET {path}"), "").starts_with("HTTP/1.1 404")
    });
    let off = fr_core::web::Set {
        enabled: Some(false),
        ..Default::default()
    };
    Web::set(&world.local, off).unwrap();
}

/// `net.open` 没连上：出错的原因，或者标准错误里说的。
fn failed_or_said(client: &mut Client, open: Value) -> String {
    let id = client.send("net.open", open, &[]);
    let mut said = Vec::new();
    loop {
        let (response, payload) = client.next();
        assert_eq!(response.id, id);
        if response.chunk {
            assert!(response.err, "不该连上");
            said.extend_from_slice(&payload);
            continue;
        }
        return match response.error {
            Some(error) => error.message,
            None => String::from_utf8_lossy(&said).into_owned(),
        };
    }
}

// ---- 主机信息 ----

/// 开始看各台主机的主机信息（`hosts`：`linked`、`all`），返回请求的编号。
fn look(client: &mut Client, hosts: &str) -> u64 {
    client.send("system.watch", json!({ "hosts": hosts }), &[])
}

/// 接着读，直到主机 `s1` 那一项照 `done` 说的好了；返回那一份里的各台。
fn seen(client: &mut Client, id: u64, done: impl Fn(&HostInfo) -> bool) -> Vec<HostInfo> {
    loop {
        let (response, _) = client.next();
        assert_eq!((response.id, response.chunk), (id, true), "{response:?}");
        let all: HostsInfo = serde_json::from_value(response.result.unwrap()).unwrap();
        let own = &all.hosts[0];
        assert_eq!((own.host.as_str(), own.state), ("", HostState::On));
        assert!(own.info.as_ref().is_some_and(|info| info.mem.total > 0));
        if all.hosts[1..]
            .iter()
            .any(|host| host.host == "s1" && done(host))
        {
            return all.hosts;
        }
    }
}

/// 不看了：等到流结束。
fn stop_looking(client: &mut Client, id: u64) {
    client.send("cancel", json!({ "id": id }), &[]);
    loop {
        let (response, _) = client.next();
        if response.id == id && !response.chunk {
            return;
        }
    }
}

const ON: fn(&HostInfo) -> bool = |host| host.state == HostState::On;
const OFF: fn(&HostInfo) -> bool = |host| host.state == HostState::Off;

#[test]
fn 主机信息_只问已经连着的_不让链路一直留着() {
    let world = world(false);
    world.host.install();
    let (mut a, _) = world.front();
    let id = look(&mut a, "linked");
    let hosts = seen(&mut a, id, OFF);
    assert_eq!((hosts.len(), hosts[1].why.as_str()), (2, tr("未连接")));
    assert!(world.host.runs().is_empty(), "没连着的不去连");

    // 别处连上了：问得到；它名下的主机连着的也列，名字照那台的名单
    let (mut b, _) = world.front();
    joined(&mut b, world.hello(json!({ "bundle": world.bundle })));
    let hosts = seen(&mut a, id, ON);
    assert!(
        hosts[1]
            .info
            .as_ref()
            .is_some_and(|info| info.mem.total > 0)
    );
    world.list_far(false);
    let name = (world
        .host
        .remote
        .workspaces
        .get()
        .server("s2")
        .unwrap()
        .name)
        .clone();
    world.far.install();
    let (mut c, _) = world.front();
    joined(&mut c, world.hello_far(json!({ "bundle": world.bundle })));
    loop {
        let hosts = seen(&mut a, id, ON);
        if let Some(far) = hosts.iter().find(|host| host.host == "s1>s2")
            && far.state == HostState::On
            && far.name == name
        {
            break;
        }
    }

    // 都不用了：看着主机信息不算有人用，照常收掉
    drop((b, c));
    wait_until("链路收掉", || {
        world.local.hosts.sweep(Duration::ZERO);
        world.local.hosts.live().is_empty()
    });
    let hosts = seen(&mut a, id, |host| OFF(host) && host.why == tr("未连接"));
    assert_eq!(hosts.len(), 2);
    stop_looking(&mut a, id);
}

#[test]
fn 主机信息_没有链路的只连在跑的_不装也不占平常的位置() {
    let world = world(false);
    world.host.install();
    world.host.entry.store(true, Ordering::SeqCst);
    let (mut a, _) = world.front();
    let id = look(&mut a, "all");
    let hosts = seen(&mut a, id, ON);
    assert_eq!(hosts[1].name, "测试主机");
    let info = hosts[1].info.as_ref().unwrap();
    assert!(info.mem.total > 0 && !info.disks.is_empty() && info.os.is_empty());
    let runs = world.host.runs();
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert!(runs[0].contains("/.kuai/bin/kuai") && runs[0].contains("--attach"));
    assert!(world.local.hosts.live().is_empty(), "不算平常的链路");

    // 前端来连：照常拨一条，看主机信息的换到它上面，只连的那条没人用了
    let (mut b, _) = world.front();
    let hello = joined(&mut b, world.hello(json!({ "bundle": world.bundle })));
    assert_eq!(hello["build"], "9.9.9-remote");
    assert_eq!(world.host.runs().len(), 2);
    wait_until("换到平常的链路上", || {
        world.local.hosts.sweep(Duration::ZERO);
        world.host.conns() == 2 && world.host.sessions.locked()[0].exit().is_some()
    });
    seen(&mut a, id, ON);
    assert_eq!(world.host.runs().len(), 2, "没有再起 ssh");
    stop_looking(&mut a, id);
}

#[test]
fn 主机信息_连不上的写明原因_不动那台主机() {
    let off = |state: HostState, ready: &dyn Fn(&World)| {
        let world = world(false);
        ready(&world);
        let (mut a, _) = world.front();
        let id = look(&mut a, "all");
        let why = seen(&mut a, id, |host| host.state == state)
            .pop()
            .unwrap()
            .why;
        stop_looking(&mut a, id);
        assert_eq!(world.host.asked(), 0, "不问人");
        (why, world.host.runs().len(), world)
    };
    let entry = |world: &World| world.host.entry.store(true, Ordering::SeqCst);

    let (why, runs, world) = off(HostState::Off, &|_| {});
    assert_eq!((why.as_str(), runs), (tr("尚未安装 Kuai"), 1));
    assert!(world.host.installed.locked().is_none());

    let (why, runs, _) = off(HostState::Off, &|world| {
        entry(world);
        world.host.stopped.store(true, Ordering::SeqCst);
    });
    assert_eq!((why.as_str(), runs), (tr("常驻进程未运行"), 1));

    let (why, runs, _) = off(HostState::Old, &|world| {
        entry(world);
        world.host.old.store(true, Ordering::SeqCst);
    });
    assert_eq!(
        (why.as_str(), runs),
        (tr("此主机的常驻进程版本过旧，请更新"), 1)
    );

    // 停用的不连
    let set = |change: fn(&mut Server)| {
        move |world: &World| {
            entry(world);
            let mut server = world.server();
            change(&mut server);
            let ops = [Op::SetServer { server }];
            world.local.workspaces.apply(&ops).unwrap();
        }
    };
    let (why, runs, _) = off(HostState::Disabled, &set(|server| server.disabled = true));
    assert_eq!((why.as_str(), runs), (tr("已停用"), 0));
}

#[test]
fn 主机信息_没存密码的不问人_改了设置重新连() {
    let world = world(true);
    world.host.entry.store(true, Ordering::SeqCst);
    world.host.require("pw");
    let (mut a, _) = world.front();
    let id = look(&mut a, "all");
    let why = seen(&mut a, id, OFF).pop().unwrap().why;
    assert_eq!(why, tr("登录被拒绝：密钥或密码错误，或已取消输入"));
    assert_eq!((world.host.asked(), world.host.runs().len()), (0, 1));

    // 主机换成了 Windows，名单里的设置也改了：照新的重新连，两种写法都试
    *world.host.password.locked() = None;
    *world.host.windows.locked() = Some("AMD64".into());
    world.host.sh.store(false, Ordering::SeqCst);
    let mut server = world.server();
    server.password_auth = false;
    let ops = [Op::SetServer { server }];
    world.local.workspaces.apply(&ops).unwrap();
    seen(&mut a, id, ON);
    let runs = world.host.runs();
    assert_eq!(runs.len(), 3, "{runs:?}");
    assert!(runs[2].starts_with("cmd ") && runs[2].contains(r".\kuai.exe --attach"));

    // 从名单里删掉：不列了
    let ops = [Op::RemoveServer { id: "s1".into() }];
    world.local.workspaces.apply(&ops).unwrap();
    loop {
        let (response, _) = a.next();
        let all: HostsInfo = serde_json::from_value(response.result.unwrap()).unwrap();
        if all.hosts.len() == 1 {
            break;
        }
    }
    stop_looking(&mut a, id);
}
