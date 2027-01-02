//! 在 Linux 上拿真的 kuaid 程序测常驻这一套：拉起、终端断开后还在、原地升级、结束。
//!
//! 每个测试用一个自己的临时主目录（`HOME`），所以各有各的常驻进程，互不相干，也不碰真的 `~/.kuai`。
//! 测的是经转接程序（`kuaid --connect`）说协议，和客户端经 ssh 用它的方式一样。
//!
//! kuaid 程序：环境变量 `KUAID_BIN` 给的，没给就用 cargo 编出来的。开发机是 Windows，
//! 这个文件是交叉编译成 Linux 的测试程序，拿到 Linux 机器上跑：
//!
//! ```text
//! cargo test --no-run --release -p kuaid --target x86_64-unknown-linux-musl
//! # 把 target/x86_64-unknown-linux-musl/release/ 下的 kuaid 和 deps/linux-<哈希> 拷到 Linux 机器上
//! KUAID_BIN=./kuaid ./linux-<哈希>
//! ```
#![cfg(unix)]

use std::collections::VecDeque;
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use fr_core::protocol::{
    self, ArchiveReason, Archived, DaemonInfo, FilePutReply, Hello, Request, Response, TermExit,
    TermInfo, TermOpened,
};
use serde_json::{Value, json};

const TIMEOUT: Duration = Duration::from_secs(15);

/// 不让测试继承的代理变量（大小写两种都去掉）
const PROXY_VARS: [&str; 4] = ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY"];

fn kuaid_bin() -> PathBuf {
    std::env::var_os("KUAID_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_kuaid")))
}

/// 一个临时的主目录，里面按客户端上传的样子装着 kuaid。丢弃时让常驻进程退出、删掉目录。
struct Home {
    dir: PathBuf,
    /// 另给 kuaid 的环境变量（常驻进程从转接程序那里带过去）
    env: Vec<(String, String)>,
}

impl Home {
    fn new() -> Home {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "kuaid-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Home {
            dir,
            env: Vec::new(),
        }
    }

    /// 装一个版本：`~/.kuai/<build>/kuaid`。
    fn install(&self, build: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = self.dir.join(".kuai").join(build);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("kuaid");
        // 硬链接，不拷贝：拷贝要开着文件写，这时别的测试线程正好在启动子进程的话，子进程会带着
        // 这个开着写的文件，接下来启动这个程序就报「Text file busy」。不在一个盘上才拷贝
        if std::fs::hard_link(kuaid_bin(), &exe).is_err() {
            std::fs::copy(kuaid_bin(), &exe).unwrap();
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        exe
    }

    fn command(&self, exe: &Path) -> Command {
        let mut cmd = Command::new(exe);
        cmd.env("KUAI_LANG", "zh-CN");
        // 测的是正式版的样子：开发版自己隔开（`fr_core::profile`），不登记入口、目录也不一样
        cmd.env("FR_PROFILE", "release");
        // 状态文件和机器标识也在临时主目录下（~/.config/kuai/），不碰跑测试的人自己的
        cmd.env("HOME", &self.dir)
            .env("SHELL", "/bin/sh")
            .env_remove("SSH_AUTH_SOCK")
            .env_remove("XDG_CONFIG_HOME");
        // 跑测试的机器自己设的代理（CI、公司网络常有）不带进来：常驻进程和终端里的 shell 会继承，
        // 测代理的用例看到的 NO_PROXY 就成了「机器上原有的加本机地址」，和预期的对不上
        for name in PROXY_VARS {
            cmd.env_remove(name).env_remove(name.to_ascii_lowercase());
        }
        cmd.envs(self.env.iter().cloned()).current_dir(&self.dir);
        cmd
    }

    /// 像客户端那样连上来：启动转接程序。
    fn connect(&self, exe: &Path) -> Client {
        self.connect_with(exe, None)
    }

    /// `agent`：这条 ssh 连接转发过来的 ssh-agent 的套接字。
    fn connect_with(&self, exe: &Path, agent: Option<&str>) -> Client {
        self.connect_by(exe, &["--connect"], agent)
    }

    fn connect_by(&self, exe: &Path, how: &[&str], agent: Option<&str>) -> Client {
        let mut cmd = self.command(exe);
        if let Some(agent) = agent {
            cmd.env("SSH_AUTH_SOCK", agent);
        }
        let mut child = cmd
            .args(how)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            while let Ok(Some(message)) = protocol::read_message::<_, Response>(&mut reader) {
                if tx.send(message).is_err() {
                    break;
                }
            }
        });
        Client {
            child,
            stdin: Some(stdin),
            rx,
            kept: VecDeque::new(),
            next: 1,
        }
    }

    fn run(&self, exe: &Path, args: &[&str]) -> (bool, String) {
        let out = self.command(exe).args(args).output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.success(), text)
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join(".kuai/run/kuaid.log")).unwrap_or_default()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        // 用哪个版本的程序去叫停都行
        if let Ok(entries) = std::fs::read_dir(self.dir.join(".kuai")) {
            for entry in entries.flatten() {
                let exe = entry.path().join("kuaid");
                if exe.is_file() {
                    let _ = self.command(&exe).arg("--stop").output();
                    break;
                }
            }
        }
        if std::thread::panicking() {
            eprintln!("---- 常驻进程的日志 ----\n{}", self.log());
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Client {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: Receiver<(Response, Vec<u8>)>,
    /// 收到了、还没人要的消息：等某一条时别的先留在这里。几条流上的消息谁先到不一定
    /// （比如结束终端的回答和终端的退出消息），不能因为先等了一个就把另一个丢了
    kept: VecDeque<(Response, Vec<u8>)>,
    next: u64,
}

impl Client {
    fn send(&mut self, method: &str, params: Value, payload: &[u8]) -> u64 {
        let id = self.next;
        self.next += 1;
        let request = Request {
            id,
            method: method.into(),
            params,
            bytes: payload.len() as u64,
        };
        let stdin = self.stdin.as_mut().unwrap();
        // 关着的那头不等问就回答、退出，这时写不进去：回答照样在等的时候拿
        let _ = protocol::write_message(stdin, &request, payload).and_then(|()| stdin.flush());
        id
    }

    /// 等第一条符合 `want` 的消息；`what` 是在等什么，等不到时报出来。
    fn take(&mut self, what: &str, want: impl Fn(&Response) -> bool) -> (Response, Vec<u8>) {
        if let Some(at) = self.kept.iter().position(|(response, _)| want(response)) {
            return self.kept.remove(at).unwrap();
        }
        loop {
            let Ok(message) = self.rx.recv_timeout(TIMEOUT) else {
                panic!("等不到：{what}");
            };
            if want(&message.0) {
                return message;
            }
            self.kept.push_back(message);
        }
    }

    /// 请求 `id` 最后的那条响应（不是中间的一块，也不是要密码的询问：询问的编号是另一套）。
    fn reply(&mut self, id: u64, what: &str) -> (Response, Vec<u8>) {
        self.take(what, |r| r.id == id && !r.chunk && r.ask.is_none())
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.send(method, params, &[]);
        let (response, _) = self.reply(id, &format!("{method} 的回答"));
        assert_eq!(response.error, None, "{method} 失败");
        response.result.unwrap_or(Value::Null)
    }

    fn hello(&mut self) -> Hello {
        serde_json::from_value(self.call("hello", json!({ "api": 1 }))).unwrap()
    }

    fn info(&mut self) -> DaemonInfo {
        serde_json::from_value(self.call("daemon.info", json!({}))).unwrap()
    }

    fn terms(&mut self) -> Vec<TermInfo> {
        serde_json::from_value(self.call("session.list", json!({}))["items"].clone()).unwrap()
    }

    /// 现在的归档（订阅一下取快照，再取消）。
    fn archives(&mut self) -> Vec<Archived> {
        let id = self.send("events.subscribe", json!({ "topics": ["archives"] }), &[]);
        let (response, _) = self.take("归档列表", |r| r.id == id && r.chunk);
        self.send("cancel", json!({ "id": id }), &[]);
        assert_eq!(response.error, None);
        let snapshot = &response.result.unwrap()["snapshot"];
        (snapshot.as_array().unwrap().iter())
            .map(|item| serde_json::from_value(item["data"].clone()).unwrap())
            .collect()
    }

    /// 一条归档存下的画面里的字。
    fn archive_screen(&mut self, id: &str) -> String {
        let stream = self.send("archive.view", json!({ "id": id }), &[]);
        let (response, _) = self.take("archive_view 的回答", |r| r.id == stream);
        assert_eq!(response.error, None, "{response:?}");
        let opened: TermOpened = serde_json::from_value(response.result.unwrap()).unwrap();
        let seen = self.restored(stream, &opened);
        self.exit_of(stream);
        seen
    }

    /// 开（或者接上）名字是 `key` 的终端。返回流的编号和开头那条消息。
    fn open(&mut self, key: &str, cwd: &Path) -> (u64, TermOpened) {
        let id = self.send(
            "term.open",
            json!({ "key": key, "cwd": cwd, "cols": 80, "rows": 24 }),
            &[],
        );
        // 这个流上的第一条：开好了，或者开不了的报错
        let (response, _) = self.take("term.open 的回答", |r| r.id == id && r.ask.is_none());
        assert_eq!(response.error, None, "开不了终端");
        (
            id,
            serde_json::from_value(response.result.unwrap()).unwrap(),
        )
    }

    fn input(&mut self, term: &str, text: &str) {
        self.send("term.input", json!({ "term": term }), text.as_bytes());
    }

    /// 收这个流上的输出，直到里面出现 `needle`。返回收到的全部。
    fn output_until(&mut self, stream: u64, needle: &str) -> String {
        let mut seen = String::new();
        let deadline = Instant::now() + TIMEOUT;
        while !seen.contains(needle) {
            let what = format!("终端里的 {needle:?}，收到的是：{seen:?}");
            assert!(Instant::now() < deadline, "等不到：{what}");
            let (response, payload) = self.take(&what, |r| r.id == stream && r.ask.is_none());
            assert!(
                response.chunk,
                "终端提前结束了：{response:?}，收到的是：{seen:?}"
            );
            seen.push_str(&String::from_utf8_lossy(&payload));
        }
        seen
    }

    /// 接上已有的终端后，先收完还原屏幕的那几段（`TermOpened::restore`），返回里面的字。之后收到的
    /// 才是接上以后的输出：等命令的结果时不会把还原出来的旧结果当成新的。
    fn restored(&mut self, stream: u64, opened: &TermOpened) -> String {
        let mut left: u64 = opened.restore.iter().sum();
        assert!(left > 0, "接上已有的终端应当有还原屏幕的输出");
        let mut seen = String::new();
        while left > 0 {
            let what = format!("还原屏幕的输出（还差 {left} 字节），收到的是：{seen:?}");
            let (response, payload) = self.take(&what, |r| {
                r.id == stream && r.ask.is_none() && r.result.is_none()
            });
            assert!(response.chunk, "终端提前结束了：{response:?}");
            left = left
                .checked_sub(payload.len() as u64)
                .expect("还原屏幕的输出比说的多");
            seen.push_str(&String::from_utf8_lossy(&payload));
        }
        seen
    }

    /// 收到这个流结束：程序的退出码。
    fn exit_of(&mut self, stream: u64) -> Option<i32> {
        let (response, _) = self.reply(stream, "终端结束的消息");
        assert_eq!(response.error, None);
        let exit: TermExit = serde_json::from_value(response.result.unwrap()).unwrap();
        exit.exit
    }

    /// 等常驻进程来要密码：询问的编号和它问的话。
    fn next_ask(&mut self) -> (u64, String) {
        let (response, _) = self.take("要密码的询问", |r| r.ask.is_some());
        let ask = response.ask.unwrap();
        (ask.id, ask.prompt)
    }

    /// 像 ssh 断开那样走掉：关掉标准输入，转接程序应当自己退出。
    fn leave(mut self) {
        drop(self.stdin.take());
        let deadline = Instant::now() + TIMEOUT;
        while self.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "转接程序没有退出");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// 等转接程序自己退出（常驻进程把连接断了）。
    fn wait_closed(mut self) {
        let deadline = Instant::now() + TIMEOUT;
        while self.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "连接没有被断开");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wait_until(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !check() {
        assert!(Instant::now() < deadline, "等不到：{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn process_exists(pid: &str) -> bool {
    Path::new("/proc").join(pid).exists()
}

/// 终端里问一句、答一句：敲 `echo <前缀>$((6*7))` 这类命令，回显里没有算出来的结果，
/// 等到结果出现才算程序真的执行了。
fn pid_of_shell(client: &mut Client, stream: u64, term: &str) -> String {
    client.input(term, "echo pid=$$ ok-$((1+1))\n");
    let seen = client.output_until(stream, "ok-2");
    let at = seen.rfind("pid=").unwrap();
    seen[at + 4..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect()
}

#[test]
fn 拉起常驻进程_终端在客户端走了以后还在() {
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    // 拉起常驻进程的这条连接带着 ssh-agent 转发
    let mut first = home.connect_with(&exe, Some("/nonexistent/first-connection"));
    let hello = first.hello();
    assert!(hello.daemon);
    assert_eq!(hello.build, "1.0.0-aaaaaaaaaaaa");
    assert_eq!(hello.api, protocol::API);
    let daemon_pid = first.info().pid;

    let (stream, opened) = first.open("repo", &home.dir);
    assert!(opened.created);
    first.input(&opened.term, "echo KUAID-$((6*7))\n");
    first.output_until(stream, "KUAID-42");
    // 在仓库目录里、环境变量对
    first.input(
        &opened.term,
        "echo cwd=$PWD term=$TERM in=$KUAI_TERM auth=[$SSH_AUTH_SOCK] done-$((1+1))\n",
    );
    let seen = first.output_until(stream, "done-2");
    assert!(
        seen.contains(&format!("cwd={}", home.dir.display())),
        "{seen}"
    );
    assert!(seen.contains("term=xterm-256color"), "{seen}");
    assert!(seen.contains(&format!("in={}", opened.term)), "{seen}");
    // 终端拿到的是固定的地址，指向这条连接的 ssh-agent：以后换了连接，改指过去就行
    let link = home.dir.join(".kuai/run/auth.sock");
    assert!(
        seen.contains(&format!("auth=[{}]", link.display())),
        "{seen}"
    );
    assert_eq!(
        std::fs::read_link(&link).unwrap(),
        Path::new("/nonexistent/first-connection")
    );
    // 固定入口指向常驻进程这一版，终端里直接打得到
    let entry = home.dir.join(".kuai/bin/kuai");
    let target = std::fs::canonicalize(std::fs::read_link(&entry).unwrap()).unwrap();
    assert_eq!(target, std::fs::canonicalize(&exe).unwrap());
    // 自己开的终端（新登录的 shell）经 ~/.local/bin 找得到
    let local = home.dir.join(".local/bin/kuai");
    assert_eq!(std::fs::read_link(&local).unwrap(), entry);
    first.input(&opened.term, "command -v kuai; echo found-$((2+5))\n");
    let seen = first.output_until(stream, "found-7");
    assert!(seen.contains(&entry.display().to_string()), "{seen}");
    let shell_pid = pid_of_shell(&mut first, stream, &opened.term);
    // 起一个一直跑着的程序（测完收掉：shell 正常退出时不挂断后台作业，它会一直留着）
    first.input(&opened.term, "sleep 600 & echo bg=$! ok-$((3+3))\n");
    let seen = first.output_until(stream, "ok-6");
    let at = seen.rfind("bg=").unwrap();
    let background: String = seen[at + 3..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();

    // 改大小
    first.send(
        "term.resize",
        json!({ "term": opened.term, "cols": 100, "rows": 30 }),
        &[],
    );
    first.input(&opened.term, "stty size\n");
    first.output_until(stream, "30 100");

    // 客户端走了
    first.leave();
    let mut second = home.connect(&exe);
    assert_eq!(second.info().pid, daemon_pid, "常驻进程不该换");
    // 这台电脑的标识：存在状态文件旁边（~/.config/kuai/），每次握手都是它
    let store = home.dir.join(".config/kuai/workspaces.json");
    assert_eq!(hello.machine, fr_core::store::machine_id(&store).unwrap());
    assert_eq!(second.hello().machine, hello.machine);
    let terms = second.terms();
    assert_eq!(terms.len(), 1);
    assert!(terms[0].alive);
    assert_eq!(terms[0].attached, 0);
    assert_eq!(terms[0].key, "repo");
    assert!(process_exists(&shell_pid), "shell 被带走了");
    assert!(process_exists(&background), "终端里的程序被带走了");

    // 同一个名字再开：接上原来的，屏幕还原出来
    let (stream, again) = second.open("repo", &home.dir);
    assert_eq!(
        (again.term.as_str(), again.created),
        (opened.term.as_str(), false)
    );
    let seen = second.restored(stream, &again);
    assert!(seen.contains("KUAID-42"), "{seen}");
    assert_eq!(pid_of_shell(&mut second, stream, &again.term), shell_pid);

    // 命令行看得到它
    let (ok, listed) = home.run(&exe, &["session", "list", "-q"]);
    assert!(ok, "{listed}");
    assert!(listed.lines().any(|id| id == again.term), "{listed}");

    // 这条连接没带 ssh-agent 转发：它新开的终端里没有，常驻进程没记着拉起它的那条连接的
    let (plain_stream, plain) = second.open("plain", &home.dir);
    second.input(&plain.term, "echo auth=[$SSH_AUTH_SOCK] done-$((1+1))\n");
    let seen = second.output_until(plain_stream, "done-2");
    assert!(seen.contains("auth=[]"), "{seen}");
    assert_eq!(
        second.call("session.close", json!({ "id": plain.term }))["closed"],
        true
    );
    second.exit_of(plain_stream);

    // shell 退出：收到退出码，会话没了
    second.input(&again.term, "exit 7\n");
    assert_eq!(second.exit_of(stream), Some(7));
    wait_until("会话被忘掉", || second.terms().is_empty());
    let _ = Command::new("kill").args(["-9", &background]).status();
}

#[test]
fn 结束终端会把里面的程序都带走() {
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    let mut client = home.connect(&exe);
    client.hello();
    let (stream, opened) = client.open("repo", &home.dir);
    let shell_pid = pid_of_shell(&mut client, stream, &opened.term);
    let programs = |client: &mut Client| {
        client.call("term.programs", json!({ "term": opened.term }))["items"].clone()
    };
    assert_eq!(programs(&mut client), json!([]), "shell 闲着时没有别的程序");
    // 前台跑着一个不会自己结束的程序
    client.input(&opened.term, "sleep 600\n");
    wait_until("看到前台的 sleep", || {
        programs(&mut client) == json!(["sleep"])
    });
    // 终端列表里也带着
    let listed = client.terms();
    assert_eq!(listed[0].programs, Some(vec!["sleep".to_string()]));
    let closed = client.call("session.close", json!({ "id": opened.term }));
    assert_eq!(closed["closed"], true);
    client.exit_of(stream);
    wait_until("shell 退出", || !process_exists(&shell_pid));
    assert!(client.terms().is_empty());
    // 开在不存在的目录里：回错误，连接照常
    let id = client.send(
        "term.open",
        json!({ "key": "x", "cwd": "/nonexistent/dir", "cols": 80, "rows": 24 }),
        &[],
    );
    let (response, _) = client.reply(id, "开不了终端的报错");
    assert!(response.error.is_some());
    client.call("ping", json!({}));
}

/// AI 程序跑命令：另起一个会话，命令的环境里带着自己的变量；`&` 起的留在后台，那个 shell 马上退出。
#[test]
fn 关闭会话时_ai_留在后台的命令一起结束_人敲的和自己脱离了的服务留下() {
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    let mut client = home.connect(&exe);
    client.hello();
    let script = "CLAUDECODE=1 setsid sh -c 'nohup sleep 600 >/dev/null 2>&1 & echo $! > nohup.tmp; \
                  sh -c \"trap : TERM; while :; do sleep 1; done\" >/dev/null 2>&1 & echo $! > stubborn.tmp; \
                  setsid sleep 601 >/dev/null 2>&1 & echo $! > service.tmp'\n\
                  for one in nohup stubborn service; do mv $one.tmp $one; done\n";
    std::fs::write(home.dir.join("agent.sh"), script).unwrap();
    let (stream, opened) = client.open("repo", &home.dir);
    client.input(
        &opened.term,
        "sh agent.sh; nohup sleep 602 >/dev/null 2>&1 &\n",
    );
    client.input(&opened.term, "echo $! > typed.tmp; mv typed.tmp typed\n");
    let pid = |name: &str| {
        let file = home.dir.join(name);
        wait_until(name, || file.exists());
        std::fs::read_to_string(&file).unwrap().trim().to_string()
    };
    let (nohup, stubborn) = (pid("nohup"), pid("stubborn"));
    let (service, typed) = (pid("service"), pid("typed"));
    for pid in [&nohup, &stubborn, &service, &typed] {
        assert!(process_exists(pid));
    }
    client.call("session.close", json!({ "id": opened.term }));
    client.exit_of(stream);
    wait_until("后台命令结束", || !process_exists(&nohup));
    // 叫停不理的，过一会儿强杀
    wait_until("不理叫停的也结束", || !process_exists(&stubborn));
    for pid in [&service, &typed] {
        assert!(process_exists(pid));
        // SAFETY: 只结束这条测试起的
        unsafe { libc::kill(pid.parse().unwrap(), libc::SIGKILL) };
    }
}

#[test]
fn 没人看着时结束的终端_归档里看得到() {
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    let mut first = home.connect(&exe);
    first.hello();
    let (stream, opened) = first.open("repo", &home.dir);
    // 两秒后自己退出（回车和客户端一样发 \r）
    first.input(&opened.term, "(sleep 2; echo LAST-$((40+2))) ; exit 3\r");
    first.output_until(stream, "sleep 2");
    first.leave();

    // 程序结束就归档：列表里没有了，画面在归档里
    let mut second = home.connect(&exe);
    second.hello();
    wait_until("程序结束", || second.terms().is_empty());
    let archived = second.archives();
    assert_eq!(archived.len(), 1, "{archived:?}");
    assert_eq!(
        (archived[0].reason, archived[0].exit),
        (ArchiveReason::Exited, Some(3))
    );
    let seen = second.archive_screen(&archived[0].id);
    assert!(seen.contains("LAST-42"), "{seen}");
}

#[test]
fn 归档_手动归档_结束不留_叫停时归档() {
    let home = Home::new();
    let exe = home.install("1.0.0-archive");
    let mut client = home.connect(&exe);
    client.hello();
    let (stream, opened) = client.open("repo", &home.dir);
    client.input(&opened.term, "echo ONE-$((1+1))\r");
    client.output_until(stream, "ONE-2");
    let saved: Archived = serde_json::from_value(client.call(
        "session.archive",
        json!({ "id": opened.term, "name": "评审" }),
    ))
    .unwrap();
    assert_eq!(
        (saved.reason, saved.name.as_str()),
        (ArchiveReason::Manual, "评审")
    );
    client.exit_of(stream);
    assert!(client.archive_screen(&saved.id).contains("ONE-2"));

    let (stream, opened) = client.open("repo#2", &home.dir);
    client.input(&opened.term, "echo TWO-$((1+1))\r");
    client.output_until(stream, "TWO-2");
    client.call("session.close", json!({ "id": opened.term }));
    client.exit_of(stream);
    assert_eq!(client.archives().len(), 1);

    let (stream, opened) = client.open("repo#3", &home.dir);
    client.input(&opened.term, "echo THREE-$((1+1))\r");
    client.output_until(stream, "THREE-2");
    let (ok, text) = home.run(&exe, &["--stop"]);
    assert!(ok, "{text}");
    client.wait_closed();
    let mut client = home.connect(&exe);
    client.hello();
    let list = client.archives();
    assert_eq!(list.len(), 2, "{list:?}");
    let stopped = list.iter().find(|a| a.key == "repo#3").unwrap();
    assert_eq!(stopped.reason, ArchiveReason::Stopped);
    assert!(client.archive_screen(&stopped.id).contains("THREE-2"));
}

/// 人关闭的（`stay`）留着关：重连的、别的命令都不把它拉起来，明确说启动才起；`--stop` 停下的谁连谁拉起。
#[test]
fn 关闭了的不自己拉起来_明确启动才起() {
    let home = Home::new();
    let exe = home.install("1.0.0-closed");
    let mut client = home.connect(&exe);
    client.hello();
    let (stream, opened) = client.open("repo#1", &home.dir);
    client.input(&opened.term, "echo ONE-$((1+1))\r");
    client.output_until(stream, "ONE-2");
    client.call("daemon.shutdown", json!({ "stay": true }));
    client.wait_closed();
    let mark = home.dir.join(".kuai").join("run").join("closed");
    assert!(mark.is_file());

    // 再连：转接程序替它回答「已关闭」，不拉起来
    let refused = |home: &Home| {
        let mut client = home.connect(&exe);
        let id = client.send("hello", json!({ "api": 1 }), &[]);
        let (response, _) = client.take("握手的回答", |r| r.id == id || r.id == 0);
        response.error.expect("应该接不上")
    };
    let error = refused(&home);
    assert!(error.is_closed(), "{error:?}");
    let (code, _, err) = cli(&home, &exe, &["session", "list"]);
    assert_eq!(code, 1);
    assert!(err.contains("kuai daemon start"), "{err}");
    assert_eq!(cli(&home, &exe, &["status"]).0, 1);
    assert!(mark.is_file(), "问了几回还是关着");

    // 明确启动：记号去掉了，关闭时开着的终端在归档里
    let (code, out, err) = cli(&home, &exe, &["daemon", "start"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("已启动"), "{out}");
    assert!(!mark.exists());
    let mut client = home.connect(&exe);
    client.hello();
    assert_eq!(client.archives().len(), 1);

    // 命令行关闭的一样留着关；Kuai 打开时连它（`--start`）就起
    assert_eq!(cli(&home, &exe, &["daemon", "stop", "--yes"]).0, 0);
    client.wait_closed();
    assert!(refused(&home).is_closed());
    let mut client = home.connect_by(&exe, &["--connect", "--start"], None);
    client.hello();
    assert!(!mark.exists());

    // 停下的（卸载、升级时用）不算关闭
    let (ok, text) = home.run(&exe, &["--stop"]);
    assert!(ok, "{text}");
    client.wait_closed();
    assert!(!mark.exists());
    home.connect(&exe).hello();
}

/// 界面启动时几条连接一起到：头一条请旧的换成新的，后面的也要接到新的上，不能接回还没换掉的旧的。
#[test]
fn 新版本几条连接一起来_都接到新的() {
    let home = Home::new();
    let old = home.install("1.0.0-aaaaaaaaaaaa");
    let new = home.install("1.0.1-bbbbbbbbbbbb");
    let mut first = home.connect(&old);
    first.hello();
    for name in ["one", "two", "three"] {
        first.open(name, &home.dir);
    }
    let mut all: Vec<_> = (0..4).map(|_| home.connect(&new)).collect();
    for one in &mut all {
        assert_eq!(one.hello().build, "1.0.1-bbbbbbbbbbbb", "{}", home.log());
    }
    for one in &mut all {
        assert_eq!(one.terms().len(), 3, "{}", home.log());
    }
}

#[test]
fn 新版本连上来_常驻进程原地换掉_终端留着() {
    let home = Home::new();
    let old = home.install("1.0.0-aaaaaaaaaaaa");
    let new = home.install("1.0.1-bbbbbbbbbbbb");
    let mut first = home.connect(&old);
    assert_eq!(first.hello().build, "1.0.0-aaaaaaaaaaaa");
    let daemon_pid = first.info().pid;
    let (stream, opened) = first.open("repo", &home.dir);
    first.input(&opened.term, "MARK=kept; echo READY-$((6*7))\n");
    first.output_until(stream, "READY-42");
    let shell_pid = pid_of_shell(&mut first, stream, &opened.term);
    // 一个开着但没人看的终端，和一个已经结束、没人看过的
    let (_, idle) = first.open("idle", &home.dir);
    let (ended_stream, ended) = first.open("ended", &home.dir);
    first.send("cancel", json!({ "id": ended_stream }), &[]);
    wait_until("从终端上断开", || {
        first
            .terms()
            .iter()
            .any(|t| t.term == ended.term && t.attached == 0)
    });
    first.input(&ended.term, "echo GONE-$((1+1)); exit 5\n");
    wait_until("那个终端结束", || {
        first
            .terms()
            .iter()
            .any(|t| t.term == ended.term && !t.alive)
    });
    // 升级的那一刻程序正在不停地输出
    first.input(&opened.term, "while :; do echo tick; sleep 0.05; done &\n");
    first.output_until(stream, "tick");

    // 新版本的客户端连上来
    let mut second = home.connect(&new);
    let hello = second.hello();
    assert_eq!(hello.build, "1.0.1-bbbbbbbbbbbb", "日志：\n{}", home.log());
    assert_eq!(second.info().pid, daemon_pid, "换程序不换进程号");
    // 原来连着的客户端被断开
    first.wait_closed();

    let terms = second.terms();
    assert_eq!(terms.len(), 3, "{terms:?}");
    assert!(terms.iter().any(|t| t.term == idle.term && t.alive));
    assert!(terms.iter().any(|t| t.term == ended.term && !t.alive));
    assert!(process_exists(&shell_pid));
    // 持有进程不受换程序影响，接着替新程序拿着
    let card = home.dir.join(format!(".kuai/run/pty/{shell_pid}.json"));
    assert!(card.is_file(), "升级以后持有进程没了");

    // 接上原来的终端：屏幕还在，shell 还是那个，变量还在，后台的输出还在来
    let (stream, again) = second.open("repo", &home.dir);
    assert_eq!(
        (again.term.as_str(), again.created),
        (opened.term.as_str(), false)
    );
    // 先收完还原出来的屏幕（往回翻的记录多时分两段）：上面有那几行 tick
    let seen = second.restored(stream, &again);
    assert!(seen.contains("tick"), "{seen}");
    second.input(&again.term, "kill %1; echo mark=$MARK=\n");
    second.output_until(stream, "mark=kept=");
    assert_eq!(pid_of_shell(&mut second, stream, &again.term), shell_pid);
    // 结束了的那个：最后的画面和退出码带过来了
    let (stream, seen_ended) = second.open("ended", &home.dir);
    assert!(!seen_ended.created);
    let seen = second.restored(stream, &seen_ended);
    assert!(seen.contains("GONE-2"), "{seen}");
    assert_eq!(second.exit_of(stream), Some(5));
    // 新开的终端编号不和带过来的重
    let (_, fresh) = second.open("fresh", &home.dir);
    assert!(fresh.created);
    assert!(![&opened.term, &idle.term, &ended.term].contains(&&fresh.term));

    // 旧版本的客户端再连：不把常驻进程换回去，照样能用
    let mut third = home.connect(&old);
    assert_eq!(third.hello().build, "1.0.1-bbbbbbbbbbbb");
    assert_eq!(third.info().pid, daemon_pid);
    third.call("ping", json!({}));
    // 新版本那个客户端没被断开
    second.call("ping", json!({}));
    // 上传新版本时不能删的那个目录
    let current = std::fs::read_to_string(home.dir.join(".kuai/run/current")).unwrap();
    assert_eq!(current, "1.0.1-bbbbbbbbbbbb");
}

#[test]
fn 两个客户端同时连_只拉起一个常驻进程() {
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    let mut clients: Vec<Client> = (0..4).map(|_| home.connect(&exe)).collect();
    let pids: Vec<u32> = clients.iter_mut().map(|client| client.info().pid).collect();
    assert!(pids.iter().all(|pid| *pid == pids[0]), "{pids:?}");
    // 拉起时试探用的那几条连接断开要一会儿
    wait_until("在线的只有这四个", || {
        clients[0].info().clients == 4
    });
    // 各自执行 git，互不相干
    for client in &mut clients {
        let id = client.send(
            "git.exec",
            json!({ "repo": ".", "args": ["--version"] }),
            &[],
        );
        let (_, payload) = client.reply(id, "git 的结果");
        assert!(String::from_utf8_lossy(&payload).starts_with("git version"));
    }
}

#[test]
fn 两个客户端的_git_要密码_各问各的() {
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    let mut alice = home.connect(&exe);
    let mut bob = home.connect(&exe);
    alice.hello();
    bob.hello();
    // 不联网就能让 git 来要用户名和密码：没有凭据助手时 `git credential fill` 会经 askpass 问
    let args = json!({ "repo": ".", "args": ["-c", "credential.helper=", "credential", "fill"] });
    let a = alice.send(
        "git.exec",
        args.clone(),
        b"protocol=https\nhost=a.example\n\n",
    );
    let b = bob.send("git.exec", args, b"protocol=https\nhost=b.example\n\n");
    // 两个 git 同时在等；各自的客户端被问到的是自己那个地址的
    for (client, host, name) in [
        (&mut bob, "b.example", "bob"),
        (&mut alice, "a.example", "alice"),
    ] {
        let (ask, prompt) = client.next_ask();
        assert!(
            prompt.contains("Username") && prompt.contains(host),
            "{prompt}"
        );
        client.send("answer", json!({ "id": ask, "answer": name }), &[]);
        let (ask, prompt) = client.next_ask();
        assert!(
            prompt.contains("Password") && prompt.contains(host),
            "{prompt}"
        );
        client.send(
            "answer",
            json!({ "id": ask, "answer": format!("pw-{name}") }),
            &[],
        );
    }
    for (client, id, name) in [(&mut alice, a, "alice"), (&mut bob, b, "bob")] {
        let (_, payload) = client.reply(id, "git 的结果");
        let out = String::from_utf8_lossy(&payload);
        assert!(out.contains(&format!("username={name}\n")), "{out}");
        assert!(out.contains(&format!("password=pw-{name}\n")), "{out}");
    }
}

#[test]
fn 叫停以后终端里的程序也结束_套接字删掉() {
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    // 没在跑的时候：状态命令报错，不会顺手拉起来
    let (ok, _) = home.run(&exe, &["status"]);
    assert!(!ok);
    assert!(!home.dir.join(".kuai/run/kuaid.sock").exists());

    let mut client = home.connect(&exe);
    client.hello();
    let (stream, opened) = client.open("repo", &home.dir);
    let shell_pid = pid_of_shell(&mut client, stream, &opened.term);
    let (ok, text) = home.run(&exe, &["--stop"]);
    assert!(ok, "{text}");
    client.wait_closed();
    wait_until("shell 退出", || !process_exists(&shell_pid));
    // 套接字文件（常驻进程听的、密码转发用的）都删了，只留下锁文件和日志
    let mut left: Vec<String> = std::fs::read_dir(home.dir.join(".kuai/run"))
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, ["kuaid.lock", "kuaid.log"]);
    // 再连：拉起一个新的
    let mut again = home.connect(&exe);
    assert!(again.hello().daemon);
    assert!(again.terms().is_empty());
}

/// 叫停时，前台一个不理挂断的程序也被强杀，常驻进程等到它没了才退出。shell 收到挂断马上就退了，
/// 读线程原来跟着结束、不再强杀，常驻进程一退它就一直留着。
#[test]
fn 叫停时不理挂断的前台程序也被强杀() {
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    let mut client = home.connect(&exe);
    client.hello();
    let (stream, opened) = client.open("repo", &home.dir);
    // 忽略了的信号 exec 以后还是忽略：这个 sleep 不理挂断。先打出它的进程号（exec 不换进程号）
    client.input(
        &opened.term,
        "sh -c 'trap \"\" HUP; echo stubborn=$$ ok-$((2+2)); exec sleep 600'\n",
    );
    let seen = client.output_until(stream, "ok-4");
    let at = seen.rfind("stubborn=").unwrap();
    let pid: String = seen[at + 9..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    assert!(process_exists(&pid), "{seen}");
    let (ok, text) = home.run(&exe, &["--stop"]);
    assert!(ok, "{text}");
    client.wait_closed();
    wait_until("不理挂断的程序被强杀", || !process_exists(&pid));
}

/// 常驻进程意外退出（这里用 `kill -9`，崩溃、被系统因为内存杀掉也一样）：终端不丢。每个终端有一个
/// 持有进程拿着伪终端，shell 照常跑；下一个常驻进程起来时从持有进程那里接回来，编号、名字不变，
/// 这段时间的输出不丢，之前的画面没了（屏幕上有一行说明）。
#[test]
fn 常驻进程被强杀_终端还在_新的常驻进程接回来() {
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    let mut first = home.connect(&exe);
    first.hello();
    let daemon_pid = first.info().pid;
    let (stream, opened) = first.open("repo", &home.dir);
    first.input(&opened.term, "MARK=kept; echo READY-$((6*7))\n");
    first.output_until(stream, "READY-42");
    let shell_pid = pid_of_shell(&mut first, stream, &opened.term);
    let kept = home.dir.join(".kuai/run/pty");
    let card = kept.join(format!("{shell_pid}.json"));
    wait_until("持有进程的说明", || card.is_file());
    assert!(kept.join(format!("{shell_pid}.sock")).exists());
    // 常驻进程不在的时候终端里还在输出
    first.input(
        &opened.term,
        "(sleep 2; echo LATE-$((4+4))) & echo bg-$((3+3))\n",
    );
    first.output_until(stream, "bg-6");

    let killed = Command::new("kill")
        .args(["-9", &daemon_pid.to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    wait_until("常驻进程没了", || {
        !process_exists(&daemon_pid.to_string())
    });
    first.wait_closed();
    assert!(process_exists(&shell_pid), "shell 跟着常驻进程没了");

    // 再连：拉起新的常驻进程，原来的终端接回来了
    let mut second = home.connect(&exe);
    assert!(second.hello().daemon);
    assert_ne!(second.info().pid, daemon_pid);
    let terms = second.terms();
    assert_eq!(terms.len(), 1, "{terms:?}\n日志：\n{}", home.log());
    assert_eq!(
        (
            terms[0].term.as_str(),
            terms[0].key.as_str(),
            terms[0].alive
        ),
        (opened.term.as_str(), "repo", true)
    );
    let (stream, again) = second.open("repo", &home.dir);
    assert_eq!(
        (again.term.as_str(), again.created),
        (opened.term.as_str(), false)
    );
    let restored = second.restored(stream, &again);
    assert!(restored.contains("意外退出过"), "{restored}");
    // 常驻进程不在时打出来的那行：在还原的画面里，或者之后才到
    if !restored.contains("LATE-8") {
        second.output_until(stream, "LATE-8");
    }
    // 还是那个 shell，变量还在
    second.input(&again.term, "echo mark=$MARK=\n");
    second.output_until(stream, "mark=kept=");
    assert_eq!(pid_of_shell(&mut second, stream, &again.term), shell_pid);
    assert!(
        home.log().contains("Reattached to terminal"),
        "{}",
        home.log()
    );
    // 新开的终端编号不和接回来的重
    let (_, fresh) = second.open("fresh", &home.dir);
    assert!(fresh.created);
    assert_ne!(fresh.term, opened.term);

    // shell 退出：会话结束（接回来的 shell 不是新常驻进程的子进程，拿不到退出码），持有进程跟着走
    second.input(&again.term, "exit 3\n");
    second.exit_of(stream);
    wait_until("持有进程删掉自己的文件", || !card.exists());
    wait_until("shell 退出", || !process_exists(&shell_pid));
}

/// 固定的 ssh-agent 地址（~/.kuai/run/auth.sock）跟着连接改指：新连上一条转发了 agent 的就指过去
/// （按编号接回的旧终端也用上新的），它断开了改指回别的还连着、也转发了的。
#[test]
fn ssh_agent_的固定地址跟着连接改指() {
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    let link = home.dir.join(".kuai/run/auth.sock");
    let target = || std::fs::read_link(&link).ok();
    let mut first = home.connect_with(&exe, Some("/nonexistent/first"));
    first.hello();
    wait_until("指向第一条连接的", || {
        target().as_deref() == Some(Path::new("/nonexistent/first"))
    });
    let mut second = home.connect_with(&exe, Some("/nonexistent/second"));
    second.hello();
    wait_until("改指到第二条连接的", || {
        target().as_deref() == Some(Path::new("/nonexistent/second"))
    });
    // 没转发 agent 的连接来来去去，不动它
    let mut plain = home.connect(&exe);
    plain.hello();
    plain.leave();
    assert_eq!(target().as_deref(), Some(Path::new("/nonexistent/second")));
    // 第二条断开：改指回还连着的第一条
    second.leave();
    wait_until("改指回第一条连接的", || {
        target().as_deref() == Some(Path::new("/nonexistent/first"))
    });
    first.leave();
}

/// 传一块文件上去，返回 kuaid 的回答。
fn put(client: &mut Client, params: Value, bytes: &[u8]) -> FilePutReply {
    let id = client.send("fs.upload", params, bytes);
    let (response, _) = client.reply(id, "file_put 的回答");
    assert_eq!(response.error, None, "file_put 失败");
    serde_json::from_value(response.result.unwrap()).unwrap()
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn 传上来的文件_终端里的程序读得到_没传完的客户端走了就删() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    let mut client = home.connect(&exe);
    client.hello();
    // 分三块传：开头、中间、最后一块带上「传完了」
    let content: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    let chunks: Vec<&[u8]> = content.chunks(120_000).collect();
    let first = put(&mut client, json!({ "name": "截 图 1.png" }), chunks[0]);
    assert_eq!((first.received, &first.path), (120_000, &None));
    let second = put(&mut client, json!({ "upload": first.upload }), chunks[1]);
    assert_eq!((second.received, &second.path), (240_000, &None));
    let last = put(
        &mut client,
        json!({ "upload": first.upload, "done": true }),
        chunks[2],
    );
    assert_eq!(last.received, 300_000);
    // 放在主目录的 .kuai/drop 下，名字里的空格换掉了：贴进终端不用加引号
    let drop_dir = home.dir.join(".kuai/drop");
    let path = PathBuf::from(last.path.unwrap());
    assert_eq!(path, drop_dir.join("截_图_1.png"));
    assert_eq!(std::fs::read(&path).unwrap(), content);
    // 只有本人能读
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(&drop_dir), 0o700);
    // 传完的那次上传不在了，不能接着往里写
    let id = client.send("fs.upload", json!({ "upload": first.upload }), b"more");
    let (response, _) = client.reply(id, "传完以后再传的回答");
    assert!(response.error.is_some());

    // 终端里的程序拿这个路径读得到
    let (stream, opened) = client.open("repo", &home.dir);
    let command = format!("wc -c < {}; echo read-$?\n", path.display());
    client.input(&opened.term, &command);
    let out = client.output_until(stream, "read-0");
    assert!(out.contains("300000"), "{out}");

    // 另一个客户端传到一半走了：没传完的不留
    let mut other = home.connect(&exe);
    other.hello();
    let begun = put(&mut other, json!({ "name": "big.bin" }), &content[..1000]);
    assert_eq!(begun.path, None);
    let partial = || names(&drop_dir).iter().any(|name| name.ends_with(".part"));
    assert!(partial(), "{:?}", names(&drop_dir));
    other.leave();
    wait_until("没传完的被删掉", || !partial());
    assert_eq!(names(&drop_dir), ["截_图_1.png"]);
}

/// 假的 `crontab` 命令：内容存在临时主目录里的一个文件，装到常驻进程的 PATH 最前面。测试不碰跑测试
/// 的人自己的 crontab。返回存内容的文件。
fn fake_crontab(home: &mut Home) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = home.dir.join("fakebin");
    std::fs::create_dir_all(&bin).unwrap();
    let store = home.dir.join("fake-crontab.txt");
    let script = format!(
        "#!/bin/sh\nstore='{}'\ncase \"$1\" in\n  -l) if [ -f \"$store\" ]; then cat \"$store\"; else echo \"no crontab for test\" >&2; exit 1; fi ;;\n  -r) rm -f \"$store\" ;;\n  -) cat > \"$store\" ;;\n  *) exit 2 ;;\nesac\n",
        store.display()
    );
    let exe = bin.join("crontab");
    std::fs::write(&exe, script).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    home.env.push(("PATH".into(), path));
    store
}

/// 假的 crontab 现在的内容；还没有是空的。
fn crontab(store: &Path) -> Vec<u8> {
    std::fs::read(store).unwrap_or_default()
}

#[test]
fn 开机时启动_写进_crontab_脚本拉起常驻进程() {
    let mut home = Home::new();
    let store = fake_crontab(&mut home);
    let script = home.dir.join(".kuai/boot.sh");
    // 用户原来的内容：非 UTF-8 的字节、引用了 boot.sh 的别的作业（开关自启不能动它们）
    let mut seed = b"# \xff\xfe gbk\n0 3 * * * cp '".to_vec();
    seed.extend_from_slice(script.as_os_str().as_encoded_bytes());
    seed.extend_from_slice(b"' /backup/\n");
    std::fs::write(&store, &seed).unwrap();
    let exe = home.install("1.0.0-boot");
    let mut client = home.connect(&exe);
    client.hello();
    let status = client.call("daemon.status", json!({}));
    assert_eq!(status["autostart"], false, "{status}");
    assert!(status["clock"]["now"]["year"].as_u64().unwrap() >= 2026);
    let before = crontab(&store);

    let status = client.call("autostart.set", json!({ "enabled": true }));
    assert_eq!(status["autostart"], true, "{status}");
    let listed_bytes = crontab(&store);
    let listed = String::from_utf8_lossy(&listed_bytes).into_owned();
    assert!(
        listed.contains(&format!("@reboot '{}'", script.display())),
        "{listed}"
    );
    // 原来的内容逐字节留着
    assert!(listed_bytes.starts_with(&before), "{listed}");
    let text = std::fs::read_to_string(&script).unwrap();
    assert!(text.contains(&*exe.to_string_lossy()), "{text}");

    // 常驻进程停了；像开机时那样跑脚本（cron 给的 SHELL 是 /bin/sh）：拉起来了
    let (ok, text) = home.run(&exe, &["--stop"]);
    assert!(ok, "{text}");
    client.wait_closed();
    wait_until("常驻进程退出", || !home.run(&exe, &["status"]).0);
    // PATH 带上假的 crontab：脚本拉起的常驻进程后面要关开机时启动，不能碰真的 crontab
    let path = home.env.iter().find(|(name, _)| name == "PATH").unwrap();
    let out = Command::new("/bin/sh")
        .arg(&script)
        .env("FR_PROFILE", "release")
        .env("HOME", &home.dir)
        .env("PATH", &path.1)
        .env("SHELL", "/bin/sh")
        .env_remove("SSH_AUTH_SOCK")
        .current_dir("/")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let (ok, text) = home.run(&exe, &["status"]);
    assert!(ok, "{text}");

    let mut client = home.connect(&exe);
    client.hello();
    // 终端开的是账号登记的登录 shell，不是 cron 给的 sh：~/.bashrc 里加的 PATH（nvm 装的 claude）才有
    let passwd = Command::new("sh")
        .args(["-c", "getent passwd \"$(id -u)\" | cut -d: -f7"])
        .output()
        .unwrap();
    let passwd = String::from_utf8_lossy(&passwd.stdout).trim().to_string();
    if let Some(name) = passwd
        .rsplit('/')
        .next()
        .filter(|_| passwd.starts_with('/'))
    {
        let (stream, opened) = client.open("boot-shell", &home.dir);
        client.input(&opened.term, "echo shell=$0 ok-$((1+1))\n");
        let seen = client.output_until(stream, "ok-2");
        assert!(seen.contains(&format!("shell=-{name}")), "{passwd}：{seen}");
        client.call("session.close", json!({ "id": opened.term }));
    }

    // 关掉：那一行和脚本都删掉，别的行逐字节不动
    let status = client.call("autostart.set", json!({ "enabled": false }));
    assert_eq!(status["autostart"], false);
    assert_eq!(crontab(&store), before);
    assert!(!script.exists());
}

/// 在 `dir` 里建一个有一个提交的仓库。
fn make_repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}：{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q"]);
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    git(&["add", "a.txt"]);
    git(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "commit",
        "-q",
        "-m",
        "一",
    ]);
}

#[test]
fn 定时任务_sh_里提示词原样传进去_工作树用完删掉() {
    let home = Home::new();
    let exe = home.install("1.0.0-tasks");
    let repo = home.dir.join("code").join("app");
    make_repo(&repo);
    let mut client = home.connect(&exe);
    client.hello();
    // 提示词里有引号、$、中文：放在环境变量里传，shell 不展开、不拆开
    let prompt = "kuai-task-hello \"引号\" $HOME 'x' `id`";
    let task = json!({
        "id": "t1",
        "name": "夜间 测试",
        "prompt": prompt,
        "repo": repo,
        "preset": { "name": "echo", "command": "printf '%s\\n'" },
        "launch": { "command": "printf '%s\\n'", "prompt": "arg" },
        "schedule": { "kind": "manual" },
        "worktree": "head",
    });
    client.call(
        "task.apply",
        json!({ "ops": [{ "op": "set", "task": task }] }),
    );
    let run = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(run["outcome"], "started", "{run}");
    let term = run["term"].as_str().unwrap().to_string();
    let worktree = PathBuf::from(run["worktree"].as_str().unwrap());
    assert!(worktree.is_dir(), "工作树没建：{worktree:?}");
    assert_eq!(
        worktree.parent().unwrap(),
        repo.with_file_name("app.worktrees")
    );
    let name = worktree.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with("夜间-测试-"), "{name}");
    let info = client.terms().into_iter().find(|t| t.term == term).unwrap();
    assert_eq!(PathBuf::from(&info.cwd), worktree);
    let stream = client.send(
        "term.attach",
        json!({ "term": term, "cols": 120, "rows": 36, "watch": true }),
        &[],
    );
    // 命令行里只有变量名，原样的提示词只会出现在输出里
    let seen = client.output_until(stream, "$HOME 'x' `id`");
    assert!(seen.contains("KUAI_TASK_PROMPT"), "{seen:?}");
    client.send("cancel", json!({ "id": stream }), &[]);

    client.call("session.close", json!({ "id": term }));
    let ended = client.call("task.get", json!({}))["runs"][0].clone();
    assert!(ended["ended"].is_u64(), "{ended}");
    assert_eq!(ended["screen"], true, "{ended}");
    assert_eq!(ended["changes"], 0, "{ended}");
    wait_until("没改动的工作树删掉", || !worktree.exists());
    wait_until("空着的 app.worktrees 一起删掉", || {
        !worktree.parent().unwrap().exists()
    });
    let branches = Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["branch", "--list"])
        .output()
        .unwrap();
    assert!(
        !String::from_utf8_lossy(&branches.stdout).contains("夜间"),
        "分支没删"
    );
    let id = client.send("task.screen", json!({ "run": ended["id"] }), &[]);
    let (response, screen) = client.reply(id, "task.screen 的回答");
    assert_eq!(response.error, None);
    let screen = String::from_utf8_lossy(&screen);
    assert!(screen.contains("$HOME 'x' `id`"), "{screen:?}");
}

/// 定时任务：每天 9 点用 `printf` 把提示词打出来。`extra` 盖在上面。
fn printf_task(extra: Value) -> Value {
    let mut task = json!({
        "id": "t1",
        "name": "夜间 测试",
        "prompt": "kuai-task-hello",
        "repo": "",
        "preset": { "name": "echo", "command": "printf '%s\\n'" },
        "launch": { "command": "printf '%s\\n'", "prompt": "arg" },
        "schedule": { "kind": "manual" },
    });
    for (key, value) in extra.as_object().unwrap() {
        task[key] = value.clone();
    }
    json!({ "ops": [{ "op": "set", "task": task }] })
}

#[test]
fn 定时任务_没选仓库的在任务目录里运行_不能转为普通会话() {
    let home = Home::new();
    let exe = home.install("1.0.0-taskdir");
    let mut client = home.connect(&exe);
    client.hello();
    client.call("task.apply", printf_task(json!({ "dir": "夜间-测试" })));
    let run = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(run["outcome"], "started", "{run}");
    // 第一次运行时新建 `~/.kuai/tasks/夜间-测试`，终端开在里面
    let dir = home.dir.join(".kuai").join("tasks").join("夜间-测试");
    assert!(dir.is_dir(), "任务目录没建：{dir:?}");
    let term = run["term"].as_str().unwrap().to_string();
    let info = client.terms().into_iter().find(|t| t.term == term).unwrap();
    assert_eq!(PathBuf::from(&info.cwd), dir);
    let stream = client.send(
        "term.attach",
        json!({ "term": term, "cols": 120, "rows": 36, "watch": true }),
        &[],
    );
    client.output_until(stream, "kuai-task-hello");
    client.send("cancel", json!({ "id": stream }), &[]);
    // 会话页按仓库分组，放不进去：不能转为普通会话
    let id = client.send(
        "task.apply",
        json!({ "ops": [{ "op": "detach", "run": run["id"] }] }),
        &[],
    );
    let (response, _) = client.reply(id, "转为普通会话的回答");
    assert!(response.error.is_some(), "{response:?}");
    client.call("session.close", json!({ "id": term }));
    // 名字不对的任务目录存不进去
    let id = client.send("task.apply", printf_task(json!({ "dir": "../x" })), &[]);
    let (response, _) = client.reply(id, "任务目录名字不对的回答");
    assert!(response.error.is_some(), "{response:?}");
}

#[test]
fn 替程序信任目录_写进它自己的配置_删工作树时一起删掉() {
    let mut home = Home::new();
    // 程序的配置放在测试自己的目录里
    let codex = home.dir.join("codex-home");
    let claude = home.dir.join("claude-home");
    std::fs::create_dir_all(&codex).unwrap();
    std::fs::create_dir_all(&claude).unwrap();
    std::fs::write(claude.join(".claude.json"), "{\n  \"numStartups\": 1\n}").unwrap();
    home.env = vec![
        ("CODEX_HOME".into(), codex.to_string_lossy().into_owned()),
        (
            "CLAUDE_CONFIG_DIR".into(),
            claude.to_string_lossy().into_owned(),
        ),
    ];
    let exe = home.install("1.0.0-trust");
    let repo = home.dir.join("code").join("app");
    make_repo(&repo);
    let mut client = home.connect(&exe);
    client.hello();
    let ask = |style: &str, grant: bool| json!({ "command": style, "repo": repo, "grant": grant });
    // Claude Code：记在 `.claude.json` 的 projects 里，原来的设置留着
    let trusted = |client: &mut Client, style: &str, grant: bool| {
        client.call(
            if grant { "trust.grant" } else { "trust.get" },
            ask(style, grant),
        )["trusted"]
            .clone()
    };
    assert_eq!(trusted(&mut client, "claude", false), false);
    assert_eq!(trusted(&mut client, "claude", true), true);
    assert_eq!(trusted(&mut client, "claude", false), true);
    let projects = || -> Value {
        let text = std::fs::read_to_string(claude.join(".claude.json")).unwrap();
        let saved: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(saved["numStartups"], 1, "{saved}");
        saved["projects"].clone()
    };
    let key = repo.to_string_lossy().into_owned();
    assert_eq!(projects()[&key]["hasTrustDialogAccepted"], true);
    // Codex：配置目录在、config.toml 还没有：看不出来，信任时新建
    assert_eq!(trusted(&mut client, "codex", false), Value::Null);
    assert_eq!(trusted(&mut client, "codex", true), true);
    let toml = std::fs::read_to_string(codex.join("config.toml")).unwrap();
    assert!(toml.contains(&format!("[projects.\"{key}\"]")), "{toml}");
    assert!(toml.contains("trust_level = \"trusted\""), "{toml}");
    // OpenCode 不问
    assert_eq!(trusted(&mut client, "opencode", true), Value::Null);

    // 运行时：新建的工作树先信任，删工作树时那条一起删掉（命令只是打出提示词，不真的运行程序）。
    // Claude Code 在工作树里不看主仓库，要写一条
    let task = |style: &str| {
        printf_task(json!({
            "repo": repo,
            "worktree": "head",
            "trust": true,
            "preset": { "name": style, "command": style },
        }))
    };
    client.call("task.apply", task("claude"));
    let run = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(run["outcome"], "started", "{run}");
    assert_eq!(run["trusted"], true, "{run}");
    let worktree = run["worktree"].as_str().unwrap().to_string();
    assert_eq!(projects()[&worktree]["hasTrustDialogAccepted"], true);
    client.call("session.close", json!({ "id": run["term"] }));
    wait_until("工作树删掉、信任记录一起删掉", || {
        !Path::new(&worktree).exists() && projects().get(&worktree).is_none()
    });
    // 仓库自己那条留着
    assert_eq!(projects()[&key]["hasTrustDialogAccepted"], true);
    // Codex 在工作树里看主仓库：仓库信任了，就不再写
    client.call("task.apply", task("codex"));
    let run = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(run["outcome"], "started", "{run}");
    assert!(run.get("trusted").is_none(), "{run}");
    client.call("session.close", json!({ "id": run["term"] }));
}

/// 写一个可执行的 sh 脚本。
fn script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn 主机上的模型列表_照终端里的登录_shell_找程序和配置() {
    let home = Home::new();
    // 程序装在只有 `~/.profile` 加进 PATH 的目录里（nvm 装的 opencode 就是这样）：常驻进程自己的
    // PATH 里没有，要像终端那样在登录 shell 里运行才找得到
    std::fs::write(
        home.dir.join(".profile"),
        "PATH=\"$HOME/kbin:$PATH\"\nexport PATH\n",
    )
    .unwrap();
    script(
        &home.dir.join("kbin").join("opencode"),
        "[ \"$1\" = models ] || exit 2\necho 'Some notice line'\nprintf 'openai/gpt-x\\nopencode/big-pickle\\n'",
    );
    // 照程序表不写日志：`agy --log-file /dev/null models`
    script(
        &home.dir.join("kbin").join("agy"),
        "[ \"$1\" = --log-file ] && shift 2\n[ \"$1\" = models ] || exit 2\necho 'Fetching available models...'\nprintf 'gem-x-high\\tGem X (High)\\n'",
    );
    // Codex 读它记下的，按 priority 排，hide 的不列
    let cache = json!({ "models": [
        { "slug": "b", "display_name": "B", "visibility": "list", "priority": 2 },
        { "slug": "a", "display_name": "A", "visibility": "list", "priority": 1 },
        { "slug": "h", "display_name": "H", "visibility": "hide", "priority": 0 },
    ] });
    std::fs::create_dir_all(home.dir.join(".codex")).unwrap();
    std::fs::write(
        home.dir.join(".codex").join("models_cache.json"),
        cache.to_string(),
    )
    .unwrap();
    // 预设命令前面写的 `CODEX_HOME=…` 盖过去
    let other = home.dir.join("codex-other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(
        other.join("models_cache.json"),
        json!({ "models": [{ "slug": "z", "display_name": "Z" }] }).to_string(),
    )
    .unwrap();
    let exe = home.install("1.0.0-models");
    let mut client = home.connect(&exe);
    client.hello();
    let ids = |list: &Value| -> Vec<String> {
        list["models"]
            .as_array()
            .unwrap()
            .iter()
            .map(|model| model["id"].as_str().unwrap().to_string())
            .collect()
    };
    let models = |client: &mut Client, command: &str| {
        client.call(
            "models.list",
            json!({ "command": command, "refresh": true }),
        )
    };
    let list = models(&mut client, "opencode");
    assert_eq!(
        ids(&list),
        ["openai/gpt-x", "opencode/big-pickle"],
        "{list}"
    );
    assert!(list["fetched"].as_u64().unwrap() > 0, "{list}");
    let list = models(&mut client, "agy");
    assert_eq!(ids(&list), ["gem-x-high"], "{list}");
    assert_eq!(list["models"][0]["name"], "Gem X (High)", "{list}");
    let list = models(&mut client, "codex");
    assert_eq!(ids(&list), ["a", "b"], "{list}");
    let list = models(
        &mut client,
        &format!("CODEX_HOME={} codex", other.display()),
    );
    assert_eq!(ids(&list), ["z"], "{list}");
    // 没装的程序：说找不到它
    let missing = home.dir.join("none").join("opencode");
    let id = client.send(
        "models.list",
        json!({ "command": missing.display().to_string(), "refresh": true }),
        &[],
    );
    let (response, _) = client.reply(id, "没装的程序的回答");
    let error = response.error.expect("没装的程序该报错").message;
    assert!(error.contains("opencode"), "{error}");
}

#[test]
fn 代理没就绪时_命令等它就绪再输入一次_大小写的变量都设() {
    let home = Home::new();
    let exe = home.install("1.0.0-proxy");
    let mut client = home.connect(&exe);
    client.hello();
    // 一个空着的端口当还没起来的代理
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr = format!("127.0.0.1:{port}");
    let ops = json!({ "ops": [{ "op": "set_proxy", "proxy": addr }] });
    client.call("state.apply", ops);
    let command =
        r#"echo "PROXY=$HTTPS_PROXY|$https_proxy|$HTTP_PROXY|$http_proxy|NO=$NO_PROXY|$no_proxy""#;
    let launch = json!({ "launch": { "command": command, "prompt": "paste" } });
    let start = json!({ "name": "测试程序", "command": command });
    let id = client.send(
        "term.open",
        json!({
            "key": "/repo", "cwd": home.dir, "cols": 200, "rows": 24,
            "launch": launch, "start": start,
        }),
        &[],
    );
    let (response, _) = client.take("term.open 的回答", |r| r.id == id && r.ask.is_none());
    assert_eq!(response.error, None, "开不了终端");
    let term = serde_json::from_value::<TermOpened>(response.result.unwrap())
        .unwrap()
        .term;
    let mut wait = None;
    wait_until("列表里写着在等代理", || {
        let terms = client.terms();
        wait = (terms.into_iter())
            .find(|info| info.term == term)
            .and_then(|info| info.wait);
        wait.is_some()
    });
    // 界面上写「就绪后运行」开它的预设
    assert_eq!(wait.unwrap().run, "测试程序");
    // 画面上命令输出的那几行（输入的那一行以提示符开头，不算）
    let outputs = |client: &mut Client| {
        let capture = client.call("term.capture", json!({ "term": term }));
        let text = capture["text"].as_str().unwrap().to_string();
        let lines: Vec<String> = (text.lines())
            .filter(|line| line.starts_with("PROXY=http"))
            .map(str::to_string)
            .collect();
        (lines, text)
    };
    std::thread::sleep(Duration::from_secs(2));
    let (lines, text) = outputs(&mut client);
    assert!(lines.is_empty(), "代理没就绪就输入了：{text}");

    // 代理起来了：输入一次；大写、小写的都设了，本机地址不走代理
    let listener = std::net::TcpListener::bind(&addr).unwrap();
    wait_until("代理就绪后输入的命令的输出", || {
        !outputs(&mut client).0.is_empty()
    });
    std::thread::sleep(Duration::from_secs(2));
    let (lines, text) = outputs(&mut client);
    assert_eq!(lines.len(), 1, "只输入一次：{text}");
    let url = format!("http://{addr}");
    assert!(
        lines[0].starts_with(&format!("PROXY={url}|{url}|{url}|{url}|NO=")),
        "{text}"
    );
    assert!(lines[0].contains("127.0.0.1,::1|"), "{text}");
    assert!(lines[0].ends_with("127.0.0.1,::1"), "{text}");
    let terms = client.terms();
    assert!(terms.iter().all(|info| info.wait.is_none()));
    drop(listener);
}

/// 跑一条命令行：退出码、标准输出、标准错误。不在终端里（标准输入是空的）。
fn cli(home: &Home, exe: &Path, args: &[&str]) -> (i32, String, String) {
    let out = home
        .command(exe)
        .args(args)
        .env("KUAI_LANG", "zh-CN")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).trim().to_string(),
        String::from_utf8_lossy(&out.stderr).trim().to_string(),
    )
}

/// 跑一条应该成功的命令，返回标准输出。
fn ok(home: &Home, exe: &Path, args: &[&str]) -> String {
    let (code, out, err) = cli(home, exe, args);
    assert_eq!(code, 0, "{args:?}：{out}\n{err}");
    out
}

/// 把 Claude Code 的那一家当另装的插件：清单照抄、换个名字，`run` 是 kuaid 自己的 `agent-impl`。
fn alt_plugin(home: &Home, exe: &Path) -> PathBuf {
    let dir = home.dir.join("alt-src");
    std::fs::create_dir_all(&dir).unwrap();
    let run = format!(
        "name = \"claude-alt\"\nrun = ['{}', \"agent-impl\", \"claude-official\"]",
        exe.display()
    );
    let manifest = include_str!("../../../plugins/builtin/claude/plugin.toml")
        .replace("name = \"claude-official\"", &run);
    std::fs::write(dir.join("plugin.toml"), manifest).unwrap();
    std::fs::write(dir.join("notes.txt"), "1").unwrap();
    dir
}

#[test]
fn 插件带来的程序_握手时报给客户端_按它的编号找得到插件() {
    let home = Home::new();
    let exe = home.install("1.0.0-program");
    // 程序表里没有的一家：清单里带着它的定义，实现借 Claude Code 的那一份
    let source = home.dir.join("pix-src");
    std::fs::create_dir_all(&source).unwrap();
    let head = format!(
        "name = \"pix-agent\"\nrun = ['{}', \"agent-impl\", \"claude-official\"]",
        exe.display()
    );
    let manifest = include_str!("../../../plugins/builtin/claude/plugin.toml")
        .replace("name = \"claude-official\"", &head)
        .replace("for = \"claude\"", "for = \"pix\"")
        + "\n[program]\nid = \"pix\"\nname = \"Pix\"\nbins = [\"pix\"]\n";
    std::fs::write(source.join("plugin.toml"), manifest).unwrap();
    let source = source.to_string_lossy().into_owned();
    ok(&home, &exe, &["plugin", "add", &source]);
    {
        let mut client = home.connect(&exe);
        let hello = client.hello();
        assert!(hello.programs.extra.is_empty(), "没启用的不报");
        assert!(hello.programs.chats.contains(&"claude".to_string()));
        client.leave();
    }
    ok(&home, &exe, &["plugin", "enable", "pix-agent", "--yes"]);
    let mut client = home.connect(&exe);
    let hello = client.hello();
    let extra = &hello.programs.extra;
    assert_eq!(extra.len(), 1, "{extra:?}");
    assert_eq!(
        (extra[0].id.as_str(), extra[0].name.as_str()),
        ("pix-agent/pix", "Pix")
    );
    assert!(hello.programs.chats.contains(&"pix-agent/pix".to_string()));
    let shown = ok(&home, &exe, &["plugin", "programs"]);
    assert!(
        shown.contains("Pix") && shown.contains("pix-agent"),
        "{shown}"
    );
    // 按它的编号问：答的是这个插件
    let ask = json!({ "program": "pix-agent/pix", "cwd": home.dir });
    let sessions = client.call("conversations.list", ask);
    assert!(sessions["sessions"].is_array(), "{sessions}");
    wait_until("插件起来了", || {
        home.log().contains("pix-agent@0.1.0 started")
    });

    // 连着的时候插件变了：随会话列表推来，不用重连
    let feed = client.send("events.subscribe", json!({ "topics": ["sessions"] }), &[]);
    let hosted = |result: &Value| -> Option<Value> {
        ["snapshot", "changes"].iter().find_map(|part| {
            (result[part].as_array()?.iter())
                .find(|item| item["kind"] == "programs")
                .map(|item| item["data"].clone())
        })
    };
    let (first, _) = client.take("会话列表的快照", |r| r.id == feed && r.chunk);
    let now = hosted(&first.result.unwrap()).expect("快照里带着");
    assert_eq!(now["machine"], hello.machine.as_str());
    assert_eq!(now["extra"][0]["id"], "pix-agent/pix");
    ok(&home, &exe, &["plugin", "disable", "pix-agent"]);
    let (pushed, _) = client.take("停用以后推来的", |r| {
        r.id == feed
            && r.chunk
            && r.result
                .as_ref()
                .is_some_and(|result| hosted(result).is_some())
    });
    let now = hosted(&pushed.result.unwrap()).unwrap();
    assert!(now.get("extra").is_none(), "{now}");
    assert!(!now["chats"].to_string().contains("pix"), "{now}");
}

#[test]
fn 另装的插件_确认后由它做_文件变了不再运行() {
    let mut home = Home::new();
    let claude_dir = home.dir.join("claude");
    std::fs::create_dir_all(&claude_dir).unwrap();
    home.env = vec![(
        "CLAUDE_CONFIG_DIR".into(),
        claude_dir.to_string_lossy().into_owned(),
    )];
    let exe = home.install("1.0.0-plugin");
    let source = alt_plugin(&home, &exe);
    let source = source.to_string_lossy().into_owned();
    let run = |args: &[&str]| ok(&home, &exe, args);
    let listed = || -> Value { serde_json::from_str(&run(&["plugin", "list", "--json"])).unwrap() };
    let state = |list: &Value| -> String {
        (list["plugins"].as_array().unwrap().iter())
            .find(|one| one["name"] == "claude-alt")
            .map_or(String::new(), |one| {
                one["state"].as_str().unwrap().to_string()
            })
    };
    let by = |list: &Value, group: &str| -> String {
        let claude = (list["programs"].as_array().unwrap().iter())
            .find(|one| one["program"] == "claude")
            .unwrap();
        (claude["groups"].as_array().unwrap().iter())
            .find(|one| one["group"] == group)
            .map_or(String::new(), |one| {
                one["by"].as_str().unwrap_or("").to_string()
            })
    };

    // 不经常驻进程检查：清单、起得来、握手
    let checked = run(&["plugin", "check", &source]);
    assert!(checked.contains("claude-alt 0.1.0"), "{checked}");
    assert!(checked.contains("握手：通过"), "{checked}");

    // 装上是未确认的；没带 --yes 又不在终端里的不启用
    let added = run(&["plugin", "add", &source]);
    assert!(added.contains("尚未启用"), "{added}");
    assert_eq!(state(&listed()), "unconfirmed");
    let (code, _, err) = cli(&home, &exe, &["plugin", "enable", "claude-alt"]);
    assert_ne!(code, 0);
    assert!(err.contains("--yes"), "{err}");
    assert_eq!(state(&listed()), "unconfirmed");
    let (code, _, err) = cli(&home, &exe, &["plugin", "use", "claude", "claude-alt"]);
    assert_ne!(code, 0, "未启用的指定不了");
    assert!(err.contains("claude-alt"), "{err}");

    // 确认以后：随 Kuai 提供的在前，指定了才由它做
    run(&["plugin", "enable", "claude-alt", "--yes"]);
    let list = listed();
    assert_eq!(state(&list), "enabled");
    assert_eq!(by(&list, "session"), "claude-official");
    let shown = run(&["plugin", "use", "claude", "claude-alt"]);
    assert!(shown.contains("claude-alt"), "{shown}");
    let list = listed();
    assert_eq!(by(&list, "session"), "claude-alt");
    assert_eq!(by(&list, "screen"), "claude-alt");

    // 真的由它做：问这个目录下的对话，答的是另起的那个进程
    let mut client = home.connect(&exe);
    client.hello();
    let ask = json!({ "program": "claude", "cwd": home.dir });
    let sessions = client.call("conversations.list", ask.clone());
    assert!(sessions["sessions"].is_array(), "{sessions}");
    wait_until("另装的插件起来了", || {
        home.log().contains("claude-alt@0.1.0 started")
    });

    // 目录里的文件变了：不再运行，要重新确认；指定着它的组没人做
    let installed = home.dir.join(".kuai/plugins/claude-alt");
    std::fs::write(installed.join("notes.txt"), "changed").unwrap();
    let list = listed();
    assert_eq!(state(&list), "changed");
    assert_eq!(by(&list, "session"), "");
    let id = client.send("conversations.list", ask.clone(), &[]);
    let (response, _) = client.reply(id, "文件变了以后的回答");
    assert!(response.error.is_some(), "{response:?}");
    run(&["plugin", "enable", "claude-alt", "--yes"]);
    assert_eq!(by(&listed(), "session"), "claude-alt");
    client.call("conversations.list", ask.clone());

    // 停用：回到随 Kuai 提供的；卸载：目录没了
    run(&["plugin", "disable", "claude-alt"]);
    let list = listed();
    assert_eq!(state(&list), "disabled");
    assert_eq!(by(&list, "session"), "claude-official");
    client.call("conversations.list", ask);
    run(&["plugin", "remove", "claude-alt", "--yes"]);
    assert_eq!(state(&listed()), "");
    assert!(!installed.exists());
}
