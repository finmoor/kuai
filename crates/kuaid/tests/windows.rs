//! 在 Windows 上拿真的 kuaid 程序测常驻这一套：拉起、终端断开后还在、升级不断终端、结束。
//! 和 `linux.rs` 测的是同一批事，系统不一样的地方（终端托管进程、端口加口令、升级时换进程）在这里。
//!
//! 每个测试用一个自己的临时目录当 kuaid 的主目录（环境变量 `FR_KUAID_HOME`），所以各有各的
//! 常驻进程，互不相干，也不碰真的 `~/.kuai`。测的是经转接程序（`kuaid --connect`）说协议，
//! 和客户端经 ssh、本机的 Kuai 用它的方式一样。终端里开的是系统自带的 Windows PowerShell。
#![cfg(windows)]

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

const TIMEOUT: Duration = Duration::from_secs(60);

fn kuaid_bin() -> PathBuf {
    std::env::var_os("KUAID_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_kuaid")))
}

/// 一个临时的主目录，里面按客户端上传的样子装着 kuaid。丢弃时让常驻进程退出、删掉目录。
struct Home {
    dir: PathBuf,
    /// 常驻进程多带的环境变量（假钟这些）
    env: Vec<(String, String)>,
}

impl Home {
    fn new() -> Home {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        // 放在 cargo 的 target/tmp 下，不放系统的临时目录：Defender 把复制到临时目录里再启动的
        // 没签名的程序当成木马拦下来（实测报 Trojan:Win32/Bearfoos.A!ml）。CARGO_TARGET_DIR 写成
        // target/xxx 时这里是正反斜杠混着的，和终端里的 $PWD 对不上，逐段重拼成反斜杠
        let tmp: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .components()
            .collect();
        let dir = tmp.join(format!(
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

    /// 装一个版本：`~/.kuai/<build>/kuaid.exe`，旁边是随带的新版 ConPTY（和 Kuai 装的一样）。
    fn install(&self, build: &str) -> PathBuf {
        let dir = self.dir.join(".kuai").join(build);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("kuaid.exe");
        let conpty = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/conpty/x64");
        for (from, to) in [
            (kuaid_bin(), exe.clone()),
            (conpty.join("conpty.dll"), dir.join("conpty.dll")),
            (conpty.join("OpenConsole.exe"), dir.join("OpenConsole.exe")),
        ] {
            if std::fs::hard_link(&from, &to).is_err() {
                std::fs::copy(&from, &to).unwrap();
            }
        }
        exe
    }

    fn command(&self, exe: &Path) -> Command {
        let mut cmd = Command::new(exe);
        cmd.env("KUAI_LANG", "zh-CN");
        cmd.env("FR_KUAID_HOME", &self.dir)
            .env("GIT_CONFIG_GLOBAL", self.dir.join("gitconfig"))
            // 它会列这台电脑真的 WSL 发行版
            .env("FR_TEST_NO_BUILTIN", "wsl-reach")
            .env_remove("SSH_AUTH_SOCK")
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .current_dir(&self.dir);
        cmd
    }

    /// 像客户端那样连上来：启动转接程序。
    fn connect(&self, exe: &Path) -> Client {
        self.connect_by(exe, "--connect")
    }

    fn connect_by(&self, exe: &Path, how: &str) -> Client {
        let mut child = self
            .command(exe)
            .args(how.split(' '))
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

    fn run_dir(&self) -> PathBuf {
        self.dir.join(".kuai").join("run")
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.run_dir().join("kuaid.log")).unwrap_or_default()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        // 用哪个版本的程序去叫停都行
        if let Ok(entries) = std::fs::read_dir(self.dir.join(".kuai")) {
            for entry in entries.flatten() {
                let exe = entry.path().join("kuaid.exe");
                if exe.is_file() {
                    let _ = self.command(&exe).arg("--stop").output();
                    break;
                }
            }
        }
        if std::thread::panicking() {
            eprintln!("---- 常驻进程的日志 ----\n{}", self.log());
        }
        // 程序文件要等进程真的退出才删得掉
        for _ in 0..50 {
            if std::fs::remove_dir_all(&self.dir).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

struct Client {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: Receiver<(Response, Vec<u8>)>,
    /// 收到了、还没人要的消息：等某一条时别的先留在这里
    kept: VecDeque<(Response, Vec<u8>)>,
    next: u64,
}

/// 终端里开的 shell：不读用户的配置，免得各台电脑不一样；不存输入历史，测试敲的命令不进用户的 PowerShell 历史。
fn shell() -> Value {
    json!([
        "powershell.exe",
        "-NoLogo",
        "-NoProfile",
        "-NoExit",
        "-Command",
        "Set-PSReadLineOption -HistorySaveStyle SaveNothing"
    ])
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
        protocol::write_message(stdin, &request, payload).unwrap();
        stdin.flush().unwrap();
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

    /// 请求 `id` 最后的那条响应（不是中间的一块，也不是要密码的询问）。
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
        assert_eq!(opened.term, format!("archive:{id}"));
        let seen = self.restored(stream, &opened);
        self.exit_of(stream);
        seen
    }

    /// 开（或者接上）名字是 `key` 的终端。返回流的编号和开头那条消息。
    /// 开得宽一些：一行放得下测试里打的那些长路径，不折行。
    fn open(&mut self, key: &str, cwd: &Path) -> (u64, TermOpened) {
        let id = self.send(
            "term.open",
            json!({ "key": key, "cwd": cwd, "cols": 220, "rows": 30, "shell": shell() }),
            &[],
        );
        let (response, _) = self.take("term.open 的回答", |r| r.id == id && r.ask.is_none());
        assert_eq!(response.error, None, "开不了终端");
        (
            id,
            serde_json::from_value(response.result.unwrap()).unwrap(),
        )
    }

    /// 敲一行命令（终端里的回车是 `\r`）。
    fn line(&mut self, term: &str, text: &str) {
        self.send(
            "term.input",
            json!({ "term": term }),
            format!("{text}\r").as_bytes(),
        );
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
    /// 才是接上以后的输出：等提示符时不会把还原出来的旧提示符当成新的。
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
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn process_exists(pid: &str) -> bool {
    let out = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
}

/// 终端里问一句、答一句：敲 `echo "…$(1+1)"` 这类命令，回显里没有算出来的结果，
/// 等到结果出现才算程序真的执行了。
fn pid_of_shell(client: &mut Client, stream: u64, term: &str) -> String {
    client.line(term, r#"echo "pid=$PID ok-$(1+1)""#);
    let seen = client.output_until(stream, "ok-2");
    let at = seen.rfind("pid=").unwrap();
    seen[at + 4..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect()
}

#[test]
fn 画面上的字_送字_按键_日志_路径() {
    let home = Home::new();
    let exe = home.install("1.0.0-capture");
    let mut client = home.connect(&exe);
    client.hello();
    let (stream, opened) = client.open(r"C:\Repo", &home.dir);
    let term = opened.term.as_str();
    client.output_until(stream, "PS ");

    // 送一行字再按回车，像粘贴的一样
    let send = json!({ "term": term, "text": r#"echo "SENT-$(6*7)""#, "enter": true });
    client.call("term.send", send);
    client.output_until(stream, "SENT-42");
    let mut text = String::new();
    wait_until("画面上有命令的输出", || {
        let capture = client.call("term.capture", json!({ "term": term }));
        text = capture["text"].as_str().unwrap().to_string();
        text.lines().any(|line| line.trim() == "SENT-42")
    });
    // 按键：一个个键名敲出一行命令
    let mut keys: Vec<String> = ("echo KEY$(1+1)".chars())
        .map(|c| match c {
            ' ' => "Space".to_string(),
            c => c.to_string(),
        })
        .collect();
    keys.push("Enter".into());
    client.call("term.keys", json!({ "term": term, "keys": keys }));
    client.output_until(stream, "KEY2");

    // 路径：日志在运行目录里
    let paths = client.call("daemon.paths", json!({}));
    let item = |name: &str| {
        (paths["items"].as_array().unwrap().iter())
            .find(|item| item["name"] == name)
            .unwrap_or_else(|| panic!("没有 {name}：{paths}"))
            .clone()
    };
    assert!(
        item("log")["path"]
            .as_str()
            .unwrap()
            .ends_with("run/kuaid.log")
    );
    assert_eq!(item("root")["dir"], true);
    // 日志：不跟着回一次；跟着先来已有的，取消以后连接照常
    assert!(client.call("daemon.log", json!({ "tail": 5 }))["lines"].is_array());
    let follow = client.send("daemon.log", json!({ "follow": true, "tail": 1 }), &[]);
    let (first, _) = client.take("日志的第一块", |r| r.id == follow && r.chunk);
    assert!(first.result.unwrap()["lines"].is_array());
    client.send("cancel", json!({ "id": follow }), &[]);
    client.call("ping", json!({}));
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

#[test]
fn 命令行_逐条() {
    let home = Home::new();
    let exe = home.install("1.0.0-cli");
    let run = |args: &[&str]| cli(&home, &exe, args);
    let ok = |args: &[&str]| ok(&home, &exe, args);

    // 没在跑：看状态的不拉起
    let (code, _, err) = run(&["status"]);
    assert_eq!(code, 1);
    assert!(err.contains("常驻进程未运行"), "{err}");
    assert!(ok(&["version"]).contains("常驻进程：未运行"));
    assert!(ok(&["daemon", "start"]).contains("常驻进程已启动"));
    let status: Value = serde_json::from_str(&ok(&["status", "--json"])).unwrap();
    assert_eq!(status["running"], true);

    // 仓库、工作区（要是 Git 仓库：不是的话按它所在的仓库登记）
    let repo = home.dir.join("repo");
    make_repo(&repo);
    let repo = repo.to_str().unwrap();
    ok(&["repo", "add", repo]);
    assert_eq!(ok(&["repo", "list", "-q"]), repo);
    let ws = ok(&["workspace", "add", "前端", "-q"]);
    ok(&["workspace", "add-repo", "前端", repo]);
    let shown: Value = serde_json::from_str(&ok(&["workspace", "show", &ws, "--json"])).unwrap();
    assert_eq!(shown["repos"][0]["path"], repo);
    // 不存在的目录、不存在的工作区
    let (code, _, err) = run(&["repo", "add", r"C:\no\such\dir"]);
    assert_eq!(code, 1, "{err}");
    let (code, _, err) = run(&["workspace", "show", "后端"]);
    assert_eq!(code, 1);
    assert!(err.contains("未找到工作区"), "{err}");

    // 预设：加一个，设成默认运行
    let preset = ok(&[
        "preset",
        "add",
        "--name",
        "构建",
        "--command",
        // 带 token 的行 PSReadLine 不写进用户的历史
        "echo built # token",
        "-q",
    ]);
    assert!(preset.starts_with("custom-"), "{preset}");
    ok(&["preset", "default", "构建"]);
    assert_eq!(ok(&["preset", "default"]), "构建");

    // kuai 技能：装到测试目录里（不碰真的技能目录），列出、卸载
    let skills = home.dir.join("tool").join("skills");
    let skills = skills.to_str().unwrap();
    assert!(ok(&["skill", "install", skills]).contains("已安装到"));
    let marker = home.dir.join(r"tool\skills\kuai\.kuai-skill");
    assert!(marker.is_file(), "带标记");
    let listed: Value = serde_json::from_str(&ok(&["skill", "list", "--json"])).unwrap();
    let mine = (listed["dirs"].as_array().unwrap().iter())
        .find(|item| item["dir"].as_str() == Some(&skills.replace('\\', "/")))
        .unwrap_or_else(|| panic!("列出装过的目录：{listed}"));
    assert_eq!(mine["state"], "installed");
    assert_eq!(mine["presets"].as_array().unwrap().len(), 0);
    assert!(ok(&["skill", "show"]).starts_with("---\nname: kuai\n"));
    ok(&["skill", "uninstall", skills]);
    assert!(!marker.exists());
    let (code, _, err) = run(&["skill", "uninstall", skills]);
    assert_eq!(code, 1, "没装过：{err}");

    // 测试敲的命令不进用户的 PowerShell 历史（带 token 的这一句本身也不进）
    let no_history = |term: &str| {
        let line = "Set-PSReadLineOption -HistorySaveStyle SaveNothing # token";
        ok(&["session", "send", term, line, "--enter"]);
    };

    // 终端：新建、送字、画面上的字、按键、列表
    let term = ok(&["session", "new", "--cwd", repo, "-q"]);
    assert!(term.starts_with('t'), "{term}");
    no_history(&term);
    ok(&["session", "send", &term, r#"echo "CLI-$(6*7)""#, "--enter"]);
    wait_until("画面上有送进去的命令的输出", || {
        ok(&["session", "capture", &term])
            .lines()
            .any(|line| line.trim() == "CLI-42")
    });
    // 要样式的带着颜色，不要的一个转义也没有
    let paint = r#"Write-Host "PAINT-$(6*7)" -ForegroundColor Red"#;
    ok(&["session", "send", &term, paint, "--enter"]);
    wait_until("带样式的有颜色", || {
        ok(&["session", "capture", &term, "--ansi"]).contains("mPAINT-42\u{1b}[0m")
    });
    assert!(!ok(&["session", "capture", &term]).contains('\u{1b}'));
    ok(&[
        "session", "keys", &term, "e", "c", "h", "o", "Space", "K", "E", "Y", "S", "Enter",
    ]);
    wait_until("画面上有按键敲出的输出", || {
        ok(&["session", "capture", &term])
            .lines()
            .any(|line| line.trim() == "KEYS")
    });
    let (code, _, err) = run(&["session", "keys", &term, "Hyper+x"]);
    assert_eq!(code, 2, "不认识的键名是用法错：{err}");
    // 终端的 --wait：等命令跑完，只输出这期间新增的
    let waited = ok(&[
        "session",
        "send",
        &term,
        r#"echo "WAIT-$(6*7)""#,
        "--enter",
        "--wait",
    ]);
    assert!(
        waited.lines().any(|line| line.trim() == "WAIT-42"),
        "{waited}"
    );
    assert!(!waited.contains("CLI-42"), "之前的不算：{waited}");
    // 起了程序、一阵没有输出的：等程序结束
    let waited = ok(&[
        "session",
        "send",
        &term,
        r#"cmd /c "ping -n 3 127.0.0.1 >nul && echo SLOW-DONE""#,
        "--enter",
        "--wait",
    ]);
    assert!(
        waited.lines().any(|line| line.trim() == "SLOW-DONE"),
        "{waited}"
    );
    // 超时：输出已有的，退出码 1
    let (code, _, err) = run(&[
        "session",
        "send",
        &term,
        "ping -n 30 127.0.0.1",
        "--enter",
        "--wait",
        "--timeout",
        "3s",
    ]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("等待超时"), "{err}");
    ok(&["session", "keys", &term, "Ctrl+C"]);
    // 只对对话会话有用的动作，用在终端上是用法错
    let (code, _, err) = run(&["session", "cancel", &term]);
    assert_eq!(code, 2, "{err}");
    assert!(
        err.contains(&format!("kuai session keys {term} Ctrl+C")),
        "{err}"
    );
    let listed: Value = serde_json::from_str(&ok(&["session", "list", "--json"])).unwrap();
    let item = &listed["items"].as_array().unwrap()[0];
    assert_eq!(item["term"], term.as_str());
    assert!(item["started_at"].as_str().unwrap().ends_with('Z'));
    assert_eq!(ok(&["session", "list", "--repo", repo, "-q"]), term);
    // 结束会话：不在终端里要带 --yes
    let (code, _, err) = run(&["session", "close", &term]);
    assert_eq!(code, 2);
    assert!(err.contains("--yes"), "{err}");
    ok(&["session", "close", &term, "--yes"]);
    assert_eq!(ok(&["session", "list", "-q"]), "");

    // 接入：在一个终端里运行 `kuai session attach 另一个`（真的控制台、原始模式），按键经它送过去，
    // Ctrl+] 断开
    let outer = ok(&["session", "new", "--cwd", repo, "-q"]);
    let inner = ok(&["session", "new", "--cwd", repo, "-q"]);
    no_history(&outer);
    no_history(&inner);
    let prompt = |term: &str| ok(&["session", "capture", term]).contains("PS ");
    wait_until("两个终端都出了提示符", || {
        prompt(&outer) && prompt(&inner)
    });
    // 终端的 PATH 里最前面是固定入口：直接打 kuai
    let attach = format!("kuai session attach {inner}");
    ok(&["session", "send", &outer, &attach, "--enter"]);
    wait_until(
        "接入了：外面的终端里看到的是里面那个",
        || {
            let (_, listed, _) = run(&["session", "show", &inner, "--json"]);
            serde_json::from_str::<Value>(&listed).is_ok_and(|info| info["attached"] == 1)
        },
    );
    ok(&[
        "session", "keys", &outer, "e", "c", "h", "o", "Space", "V", "I", "A", "Enter",
    ]);
    wait_until("按键经接入的终端送到了里面", || {
        ok(&["session", "capture", &inner])
            .lines()
            .any(|line| line.trim() == "VIA")
    });
    ok(&["session", "keys", &outer, "Ctrl+]"]);
    wait_until("断开了，回到外面的终端", || {
        ok(&["session", "capture", &outer]).contains(&format!("已断开与 {inner} 的连接"))
    });
    let (_, listed, _) = run(&["session", "show", &inner, "--json"]);
    let info: Value = serde_json::from_str(&listed).unwrap();
    assert_eq!(info["attached"], 0, "断开以后里面的终端没人接着");
    assert!(info["alive"].as_bool().unwrap(), "断开不结束里面的终端");
    ok(&["session", "close", &outer, &inner, "--yes"]);

    // 带着命令新建：预设的命令替用户输入
    let built = ok(&["session", "new", "--cwd", repo, "--preset", "构建", "-q"]);
    wait_until("预设的命令运行了", || {
        ok(&["session", "capture", &built])
            .lines()
            .any(|line| line.trim() == "built")
    });
    // 归档：存下再结束，列出、查看、删除
    let archived = ok(&[
        "session",
        "archive",
        &built,
        "--name",
        "构建记录",
        "-q",
        "--yes",
    ]);
    assert_eq!(ok(&["archive", "list", "-q"]), archived);
    let shown: Value =
        serde_json::from_str(&ok(&["archive", "show", "构建记录", "--json"])).unwrap();
    assert_eq!(shown["id"], archived.as_str());
    assert!(shown["ended"].as_str().unwrap().ends_with('Z'), "{shown}");
    ok(&["archive", "delete", &archived, "--yes"]);
    assert_eq!(ok(&["archive", "list", "-q"]), "");

    // 名字：预设开的叫预设的名字，重名的第二个起加序号；起名、按名字找、改回默认；归档带着起的名字
    let first = ok(&["session", "new", "--cwd", repo, "--preset", "构建", "-q"]);
    let second = ok(&["session", "new", "--cwd", repo, "--preset", "构建", "-q"]);
    let shown = |term: &str| -> Value {
        serde_json::from_str(&ok(&["session", "show", term, "--json"])).unwrap()
    };
    assert_eq!(shown(&first)["label"], "构建");
    assert_eq!(shown(&second)["label"], "构建 #2");
    assert_eq!(shown(&second)["start"]["name"], "构建");
    ok(&["session", "rename", &second, "部署"]);
    let info = shown("部署");
    assert_eq!(
        (&info["term"], &info["label"]),
        (&json!(second), &json!("部署"))
    );
    ok(&["session", "rename", &second]);
    assert_eq!(shown(&second)["label"], "构建 #2");
    let named = ok(&["session", "new", "--cwd", repo, "--name", "后端", "-q"]);
    assert_eq!(shown(&named)["name"], "后端");
    let archived = ok(&["session", "archive", "后端", "-q", "--yes"]);
    let info: Value = serde_json::from_str(&ok(&["archive", "show", &archived, "--json"])).unwrap();
    assert_eq!(info["name"], "后端");
    ok(&["archive", "delete", &archived, "--yes"]);
    ok(&["session", "close", &first, &second, "--yes"]);

    // 远程页：分组、主机（经标准输入批量删）
    let group = ok(&["ssh", "group", "add", "生产", "-q"]);
    let host = ok(&[
        "ssh",
        "host",
        "add",
        "web",
        "user@198.51.100.7",
        "--group",
        "生产",
        "-q",
    ]);
    assert_eq!(ok(&["ssh", "host", "list", "--group", &group, "-q"]), host);
    ok(&["ssh", "host", "set", "web", "--note", "前台"]);
    let shown: Value =
        serde_json::from_str(&ok(&["ssh", "host", "show", &host, "--json"])).unwrap();
    assert_eq!(shown["note"], "前台");
    let mut delete = home
        .command(&exe)
        .args(["ssh", "host", "delete", "-", "--yes"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(delete.stdin.take().unwrap(), "{host}").unwrap();
    assert!(delete.wait_with_output().unwrap().status.success());
    assert_eq!(ok(&["ssh", "host", "list", "-q"]), "");

    // 主机名单：加、改、看、存密码、删（都不用连得上）
    let jump = ok(&["host", "add", "跳板", "user@198.51.100.8", "-q"]);
    assert!(jump.starts_with('s'), "{jump}");
    let web = ok(&[
        "host",
        "add",
        "web",
        "user@198.51.100.9",
        "--jump",
        "跳板",
        "--start-dir",
        "/srv",
        "--auto-connect",
        "no",
        "-q",
    ]);
    let shown = |host: &str| -> Value {
        serde_json::from_str(&ok(&["host", "show", host, "--json"])).unwrap()
    };
    let info = shown("web");
    assert_eq!((&info["id"], &info["jump"]), (&json!(web), &json!(jump)));
    assert_eq!(
        (&info["start_dir"], &info["manual_connect"], &info["secret"]),
        (&json!("/srv"), &json!(true), &json!("absent"))
    );
    ok(&[
        "host",
        "set",
        "web",
        "--password-auth",
        "yes",
        "--enabled",
        "no",
    ]);
    let listed = ok(&["host", "list"]);
    let row = listed.lines().find(|line| line.contains("web")).unwrap();
    assert!(row.contains("已停用") && row.contains("跳板"), "{listed}");
    // 密码从标准输入读（不在终端里）；登录方式改了，存着的不再作数、一起清掉
    let mut set = home
        .command(&exe)
        .args(["host", "secret", "set", "web"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(set.stdin.take().unwrap(), "pw-1").unwrap();
    assert!(set.wait_with_output().unwrap().status.success());
    assert_eq!(shown("web")["secret"], "usable");
    ok(&["host", "set", "web", "--password-auth", "no"]);
    assert_eq!(shown("web")["secret"], "absent");
    ok(&["host", "secret", "delete", "web", "--yes"]);
    // 找不到的主机；移除要确认；跳板机移除后，经它连的改成直接连
    let (code, _, err) = run(&["host", "show", "没有"]);
    assert_eq!(code, 1);
    assert!(err.contains("未找到主机"), "{err}");
    let (code, _, err) = run(&["host", "delete", "跳板"]);
    assert_eq!(code, 2);
    assert!(err.contains("--yes"), "{err}");
    ok(&["host", "delete", "跳板", "--yes"]);
    assert!(shown("web").get("jump").is_none());

    // --host：经本机的常驻进程办在名单里的主机上。名单里没有、和 --current 同用、换程序的不用连就
    // 报错；连不上的（本机没人在听的端口）把原因报出来，测试连接也是
    let (code, _, err) = run(&["--host", "没有", "status"]);
    assert_eq!(code, 1);
    assert!(err.contains("未找到主机"), "{err}");
    let (code, _, err) = run(&["--host", "web", "session", "show", "--current"]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("--current") && err.contains("--host"), "{err}");
    let (code, _, err) = run(&["--host", "web", "daemon", "upgrade"]);
    assert_eq!(code, 2, "{err}");
    ok(&[
        "host",
        "set",
        "web",
        "--destination",
        "ssh://user@127.0.0.1:1",
        "--enabled",
        "yes",
    ]);
    let (code, out, err) = run(&["--host", "web", "session", "list"]);
    assert_eq!((code, out.as_str()), (1, ""), "{err}");
    assert!(!err.is_empty() && !err.contains("未找到主机"), "{err}");
    // 名下的主机（A>B）：前一段照本机的名单找；找不到、连不上，到这一段就报了
    let (code, _, err) = run(&["--host", "没有>x", "status"]);
    assert_eq!(code, 1);
    assert!(err.contains("未找到主机"), "{err}");
    let (code, out, err) = run(&["--host", "web>x", "session", "list"]);
    assert_eq!((code, out.as_str()), (1, ""), "{err}");
    assert!(!err.is_empty() && !err.contains("未找到主机"), "{err}");
    let (code, _, err) = run(&["host", "test", "web"]);
    assert_eq!(code, 1, "{err}");
    // 转发端口：连不上的也把原因报出来；点名要的这边的端口被占着，不用连就报
    let (code, out, err) = run(&["host", "forward", "web", "3000"]);
    assert_eq!((code, out.as_str()), (1, ""), "{err}");
    assert!(!err.is_empty(), "{err}");
    let held = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let taken = held.local_addr().unwrap().port().to_string();
    let (code, _, err) = run(&["host", "forward", "web", "3000", "--listen", &taken]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("已被占用"), "{err}");
    drop(held);
    // 名下的主机：前一段照本机的名单找，找不到、连不上各报各的
    let (code, _, err) = run(&["host", "forward", "没有>x", "3000"]);
    assert_eq!(code, 1);
    assert!(err.contains("未找到主机"), "{err}");
    let (code, out, err) = run(&["host", "forward", "web>x", "3000"]);
    assert_eq!((code, out.as_str()), (1, ""), "{err}");
    assert!(!err.is_empty() && !err.contains("未找到主机"), "{err}");
    ok(&["host", "delete", &web, "--yes"]);
    assert_eq!(ok(&["host", "list", "-q"]), "");

    // 定时任务
    let task = ok(&[
        "task",
        "add",
        "--name",
        "巡检",
        "--prompt",
        "看看",
        "--preset",
        "构建",
        "--schedule",
        "daily 09:00",
        "-q",
    ]);
    let listed: Value = serde_json::from_str(&ok(&["task", "list", "--json"])).unwrap();
    assert_eq!(listed["items"][0]["id"], task.as_str());
    ok(&["task", "disable", "巡检"]);
    let shown: Value = serde_json::from_str(&ok(&["task", "show", &task, "--json"])).unwrap();
    assert_eq!(shown["enabled"], false);
    let (code, _, _) = run(&[
        "task",
        "add",
        "--name",
        "x",
        "--prompt",
        "y",
        "--schedule",
        "每天",
    ]);
    assert_eq!(code, 2, "时间写错是用法错");
    ok(&["task", "delete", &task, "--yes"]);

    // 路径（固定入口、本机通道）、日志、接口
    let paths: Value = serde_json::from_str(&ok(&["paths", "--json"])).unwrap();
    let item = |name: &str| {
        let items = paths["items"].as_array().unwrap();
        items
            .iter()
            .find(|item| item["name"] == name)
            .unwrap()
            .clone()
    };
    assert!(item("log")["path"].is_string());
    let entry = home.dir.join(r".kuai\bin\kuai.exe");
    assert_eq!(
        item("entry")["path"],
        entry.to_string_lossy().replace('\\', "/")
    );
    assert!(entry.is_file(), "常驻进程起来以后入口就在");
    let channel = item("channel")["path"].as_str().unwrap().to_string();
    assert!(channel.starts_with("//./pipe/kuaid-"), "{channel}");
    ok(&["log", "-n", "5"]);
    let pong: Value = serde_json::from_str(&ok(&["api", "ping"])).unwrap();
    assert_eq!(pong, json!({}));
    // 用法错
    let (code, _, err) = run(&["sesion", "list"]);
    assert_eq!(code, 2);
    assert!(err.contains("未知命令"), "{err}");

    // 停止：要确认
    assert_eq!(run(&["daemon", "stop"]).0, 2);
    assert!(ok(&["daemon", "stop", "--yes"]).contains("常驻进程已关闭"));
    assert_eq!(run(&["status"]).0, 1);
}

/// 人关闭的（`stay`）留着关：重连的、别的命令都不把它拉起来，明确说启动才起；`--stop` 停下的谁连谁拉起。
#[test]
fn 关闭了的不自己拉起来_明确启动才起() {
    let home = Home::new();
    let exe = home.install("1.0.0-closed");
    let mut client = home.connect(&exe);
    client.hello();
    let (stream, opened) = client.open("repo#1", &home.dir);
    client.line(&opened.term, r#"echo "ONE-$(1+1)""#);
    client.output_until(stream, "ONE-2");
    client.call("daemon.shutdown", json!({ "stay": true }));
    client.wait_closed();
    let mark = home.run_dir().join("closed");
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
    let mut client = home.connect_by(&exe, "--connect --start");
    client.hello();
    assert!(!mark.exists());

    // 停下的（卸载、升级时用）不算关闭
    let (ok, text) = home.run(&exe, &["--stop"]);
    assert!(ok, "{text}");
    client.wait_closed();
    assert!(!mark.exists());
    home.connect(&exe).hello();
}

/// 刚开、shell 起得慢的终端（这里晚 2 秒才有提示符）：`send --wait` 等它起来再送，等得到输出。
/// 预设指定了程序和配置目录（[`fr_core::preset::Preset::program`]、`home`）：包装脚本拿到配置目录的
/// 环境变量，指定程序的标记不输入终端、也不到它手里；内置预设只能开关「显示」。
#[test]
fn 预设指定程序和配置目录_终端里带着配置目录运行_内置的只能开关() {
    let home = Home::new();
    let exe = home.install("1.0.0-presetprog");
    let run = |args: &[&str]| cli(&home, &exe, args);
    let ok = |args: &[&str]| ok(&home, &exe, args);
    let config = home.dir.join("claude-two");
    let config = config.to_str().unwrap();
    // 名字里带 token：这一行 PSReadLine 不写进用户的历史
    let bin = home.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let wrapper = bin.join("claude-token.cmd");
    let script = [
        "@echo off".to_string(),
        format!(
            "if \"%CLAUDE_CONFIG_DIR%\"==\"{config}\" (echo HOME-GIVEN) else (echo HOME-WRONG)"
        ),
        "if defined KUAI_PROGRAM (echo MARK-LEAKED) else (echo MARK-NONE)".to_string(),
    ];
    std::fs::write(&wrapper, script.join("\r\n") + "\r\n").unwrap();
    let wrapper = wrapper.to_str().unwrap();

    let added = [
        "preset",
        "add",
        "--name",
        "Claude Two",
        "--command",
        wrapper,
        "--program",
        "claude",
        "--home",
        config,
        "-q",
    ];
    let id = ok(&added);
    assert!(id.starts_with("custom-"), "{id}");
    let shown: Value = serde_json::from_str(&ok(&["preset", "show", &id, "--json"])).unwrap();
    assert_eq!(shown["program"], "claude");
    assert_eq!(shown["home"], config);
    // 写法不对的配置目录、不认识的程序不存
    let (code, _, err) = run(&["preset", "set", &id, "--home", "relative/dir"]);
    assert_ne!(code, 0);
    assert!(err.contains("配置目录须为绝对路径"), "{err}");
    let (code, _, err) = run(&["preset", "set", &id, "--program", "nosuch"]);
    assert_ne!(code, 0);
    assert!(err.contains("未知的程序"), "{err}");

    // 从它开终端：输入的是包装脚本那一条，配置目录在环境里
    let cwd = home.dir.to_str().unwrap();
    let term = ok(&[
        "session",
        "new",
        "--cwd",
        cwd,
        "--preset",
        "Claude Two",
        "-q",
    ]);
    let mut seen = String::new();
    wait_until("包装脚本运行了", || {
        seen = ok(&["session", "capture", &term]);
        seen.lines().any(|line| line.trim() == "MARK-NONE")
    });
    assert!(
        seen.lines().any(|line| line.trim() == "HOME-GIVEN"),
        "配置目录没到包装脚本手里：{seen}"
    );
    assert!(!seen.contains("KUAI_PROGRAM"), "标记输入了终端：{seen}");
    assert!(
        !seen.contains("CLAUDE_CONFIG_DIR"),
        "变量输入了终端：{seen}"
    );
    // 记着是从哪个预设开的：命令带着指定的程序和配置目录，重启、继续时照它来
    let info: Value = serde_json::from_str(&ok(&["session", "show", &term, "--json"])).unwrap();
    let started = info["start"]["command"].as_str().unwrap_or_default();
    assert!(
        started.starts_with("KUAI_PROGRAM=claude CLAUDE_CONFIG_DIR="),
        "{info}"
    );
    ok(&["session", "close", &term, "--yes"]);

    // 内置的预设：都在；只能选用在哪几台，不能改、不能删
    let listed: Value = serde_json::from_str(&ok(&["preset", "list", "--json"])).unwrap();
    let ids: Vec<&str> = (listed["items"].as_array().unwrap().iter())
        .filter_map(|item| item["id"].as_str())
        .collect();
    for builtin in ["claude", "codex", "opencode"] {
        assert!(ids.contains(&builtin), "{ids:?}");
    }
    assert_eq!(ids.last(), Some(&id.as_str()));
    let (code, _, err) = run(&["preset", "set", "claude", "--command", "claude --verbose"]);
    assert_ne!(code, 0);
    assert!(err.contains("内置预设无法修改"), "{err}");
    let (code, _, err) = run(&["preset", "delete", "claude", "--yes"]);
    assert_ne!(code, 0);
    assert!(err.contains("无法删除"), "{err}");
    ok(&["preset", "set", "claude", "--hosts", "none"]);
    let claude: Value = serde_json::from_str(&ok(&["preset", "show", "claude", "--json"])).unwrap();
    assert_eq!(claude["shown"], false);
    assert_eq!(claude["command"], "claude", "内容照程序表：{claude}");
    // 自己加的照样能删
    ok(&["preset", "delete", &id, "--yes"]);
    assert_eq!(ok(&["preset", "list", "-q"]).lines().count(), ids.len() - 1);
}

#[test]
fn 命令行_刚开的终端等_shell_起来再送() {
    let home = Home::new();
    let exe = home.install("1.0.0-slowshell");
    let mut client = home.connect(&exe);
    client.hello();
    let slow = "Set-PSReadLineOption -HistorySaveStyle SaveNothing; Start-Sleep 2";
    let shell = json!([
        "powershell.exe",
        "-NoLogo",
        "-NoProfile",
        "-NoExit",
        "-Command",
        slow
    ]);
    let params = json!({ "key": "x", "cwd": home.dir, "cols": 120, "rows": 30, "shell": shell });
    let id = client.send("term.open", params, &[]);
    let (response, _) = client.take("term.open 的回答", |r| r.id == id && r.ask.is_none());
    assert_eq!(response.error, None, "开不了终端");
    let opened: TermOpened = serde_json::from_value(response.result.unwrap()).unwrap();
    let line = r#"echo "FRESH-$(6*7)""#;
    let term = opened.term.as_str();
    let send = [
        "session",
        "send",
        term,
        line,
        "--enter",
        "--wait",
        "--timeout",
        "30s",
    ];
    let waited = ok(&home, &exe, &send);
    assert!(
        waited.lines().any(|line| line.trim() == "FRESH-42"),
        "{waited}"
    );
}

#[test]
fn 拉起常驻进程_终端在客户端走了以后还在() {
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    let mut first = home.connect(&exe);
    let hello = first.hello();
    assert!(hello.daemon);
    assert_eq!(hello.os, "windows");
    assert_eq!(hello.build, "1.0.0-aaaaaaaaaaaa");
    assert_eq!(hello.api, protocol::API);
    // 给客户端的路径用正斜杠
    assert!(!hello.home.contains('\\'), "{}", hello.home);
    let daemon_pid = first.info().pid;

    let (stream, opened) = first.open(r"C:\Repo", &home.dir);
    assert!(opened.created);
    first.line(&opened.term, r#"echo "KUAID-$(6*7)""#);
    first.output_until(stream, "KUAID-42");
    // 在指定的目录里、环境变量对
    first.line(
        &opened.term,
        r#"echo "cwd=$PWD term=$env:TERM in=$env:KUAI_TERM done-$(1+1)""#,
    );
    let seen = first.output_until(stream, "done-2");
    assert!(
        seen.contains(&format!("cwd={}", home.dir.display())),
        "{seen}"
    );
    assert!(seen.contains("term=xterm-256color"), "{seen}");
    assert!(seen.contains(&format!("in={} ", opened.term)), "{seen}");
    let shell_pid = pid_of_shell(&mut first, stream, &opened.term);

    // 改大小
    first.send(
        "term.resize",
        json!({ "term": opened.term, "cols": 180, "rows": 40 }),
        &[],
    );
    first.line(
        &opened.term,
        r#"echo "w=$($Host.UI.RawUI.WindowSize.Width)x$($Host.UI.RawUI.WindowSize.Height)!""#,
    );
    first.output_until(stream, "w=180x40!");

    // 客户端走了
    first.leave();
    let mut second = home.connect(&exe);
    assert_eq!(second.info().pid, daemon_pid, "常驻进程不该换");
    // 这台电脑的标识：存在状态文件旁边（主目录下的 kuai\），每次握手都是它
    let store = home.dir.join("kuai").join("workspaces.json");
    assert_eq!(hello.machine, fr_core::store::machine_id(&store).unwrap());
    assert_eq!(second.hello().machine, hello.machine);
    let terms = second.terms();
    assert_eq!(terms.len(), 1);
    assert!(terms[0].alive);
    assert_eq!(terms[0].attached, 0);
    // 名字统一成正斜杠、小写
    assert_eq!(terms[0].key, "c:/repo");
    assert!(process_exists(&shell_pid), "shell 被带走了");

    // 同一个目录换一种写法再开：接上原来的，屏幕还原出来
    let (stream, again) = second.open("c:/repo", &home.dir);
    assert_eq!(
        (again.term.as_str(), again.created),
        (opened.term.as_str(), false)
    );
    second.output_until(stream, "KUAID-42");
    assert_eq!(pid_of_shell(&mut second, stream, &again.term), shell_pid);

    // 命令行看得到它
    let (ok, listed) = home.run(&exe, &["session", "list", "-q"]);
    assert!(ok, "{listed}");
    assert!(listed.lines().any(|id| id == again.term), "{listed}");

    // shell 退出：收到退出码，会话没了
    second.line(&again.term, "exit 7");
    assert_eq!(second.exit_of(stream), Some(7));
    wait_until("会话被忘掉", || second.terms().is_empty());
    wait_until("shell 退出", || !process_exists(&shell_pid));
}

#[test]
fn 程序要鼠标的请求转给客户端() {
    // 随带的新版 ConPTY 照转，系统自带的吞掉：Claude Code 这类程序要了鼠标，客户端才把滚轮报给它
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    let mut client = home.connect(&exe);
    client.hello();
    assert!(
        home.log().contains("using bundled ConPTY"),
        "{}",
        home.log()
    );
    let (stream, opened) = client.open(r"C:\Mouse", &home.dir);
    // 回显里是 `$([char]27)` 这几个字，真的 ESC 只能是程序写出来的
    client.line(
        &opened.term,
        r#"[Console]::Write("$([char]27)[?1000h$([char]27)[?1006hmouse-$(1+1)")"#,
    );
    let seen = client.output_until(stream, "mouse-2");
    assert!(
        seen.contains("\x1b[?1000h") && seen.contains("\x1b[?1006h"),
        "{seen:?}"
    );
    assert_eq!(
        client.call("session.close", json!({ "id": opened.term }))["closed"],
        true
    );
    client.exit_of(stream);
}

#[test]
fn 不点名时开系统的默认_shell() {
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    let mut client = home.connect(&exe);
    client.hello();
    let id = client.send(
        "term.open",
        json!({ "key": "x", "cwd": home.dir, "cols": 120, "rows": 30 }),
        &[],
    );
    let (response, _) = client.take("term.open 的回答", |r| r.id == id && r.ask.is_none());
    assert_eq!(response.error, None, "开不了终端");
    let opened: TermOpened = serde_json::from_value(response.result.unwrap()).unwrap();
    // PowerShell 和命令提示符都认这一句；带 token 的行 PSReadLine（2.2 起）不写进历史文件
    client.line(&opened.term, "echo shell-is-up # token");
    client.output_until(id, "shell-is-up");
    assert!(client.terms().iter().any(|term| term.alive));
    assert_eq!(
        client.call("session.close", json!({ "id": opened.term }))["closed"],
        true
    );
    client.exit_of(id);
}

/// 经 Windows 版 sshd 拉起时，环境里有它写给 ssh.exe 那套程序的标准句柄说明。常驻进程起的程序不能
/// 带着：ssh.exe 读到会把给它的管道当成异步的读，没有输入时卡住。
#[test]
fn 经_sshd_拉起时_它写的句柄说明不传给起的程序() {
    const FD_STATE: &str = "c28fc6f98a2c44abbbd89d6a3037d0d9_POSIX_FD_STATE";
    let mut home = Home::new();
    home.env = vec![(FD_STATE.into(), "AQAAAAEAAAA=".into())];
    let exe = home.install("1.0.0-sshdstate");
    let mut client = home.connect(&exe);
    client.hello();
    let (stream, opened) = client.open(r"C:\Repo", &home.dir);
    client.output_until(stream, "PS ");
    client.line(&opened.term, &format!("echo \"S<$env:{FD_STATE}>E\""));
    client.output_until(stream, "S<>E");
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
    // 前台跑着一个不会自己结束的程序，记下它的进程号
    client.line(
        &opened.term,
        r#"$p = Start-Process ping.exe -ArgumentList '-n','600','127.0.0.1' -NoNewWindow -PassThru; echo "child=$($p.Id) up-$(1+1)"; $p.WaitForExit()"#,
    );
    let seen = client.output_until(stream, "up-2");
    let at = seen.rfind("child=").unwrap();
    let child_pid: String = seen[at + 6..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    assert!(process_exists(&child_pid));
    assert_eq!(programs(&mut client), json!(["ping"]));
    // 终端列表里也带着
    let listed = client.terms();
    assert_eq!(listed[0].programs, Some(vec!["ping".to_string()]));
    let closed = client.call("session.close", json!({ "id": opened.term }));
    assert_eq!(closed["closed"], true);
    client.exit_of(stream);
    wait_until("shell 退出", || !process_exists(&shell_pid));
    wait_until("shell 起的程序退出", || !process_exists(&child_pid));
    assert!(client.terms().is_empty());
    // 开在不存在的目录里：回错误，连接照常
    let id = client.send(
        "term.open",
        json!({ "key": "x", "cwd": "C:/nonexistent/dir", "cols": 80, "rows": 24, "shell": shell() }),
        &[],
    );
    let (response, _) = client.reply(id, "开不了终端的报错");
    assert!(response.error.is_some());
    client.call("ping", json!({}));
}

/// 终端里跑的替身：把这个测试程序再起一遍，只跑这一条，按环境变量当不同的角色。平时什么也不做。
#[test]
#[ignore = "替身，由「结束终端时放过别处正连着的后台服务」起"]
fn stand_in_service() {
    use std::os::windows::process::CommandExt as _;
    let Some(file) = std::env::var_os("KUAI_TEST_FILE").map(PathBuf::from) else {
        return;
    };
    // 照这几个标记起一个，自己马上退出（Node.js 的 `detached` 就是这样起）
    if let Ok(flags) = std::env::var("KUAI_TEST_DETACH") {
        Command::new(std::env::current_exe().unwrap())
            .args(std::env::args_os().skip(1))
            .env_remove("KUAI_TEST_DETACH")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(flags.parse().unwrap())
            .spawn()
            .unwrap();
        return;
    }
    // 服务：把进程号、口写进文件，连上来的都留着；文件没了、过了一分钟就退出
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let temp = file.with_extension("tmp");
    std::fs::write(&temp, format!("{} {port}", std::process::id())).unwrap();
    std::fs::rename(&temp, &file).unwrap();
    let (mut held, started) = (Vec::new(), Instant::now());
    while file.exists() && started.elapsed() < Duration::from_secs(60) {
        held.extend(listener.accept().map(|(stream, _)| stream));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// 谁先用到共用的后台服务（MCP 拉起的、OpenCode 的），它就在谁的终端里：关了这个终端，别处正用着的
/// 不能跟着没了。
#[test]
fn 结束终端时放过别处正连着的后台服务() {
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    let mut client = home.connect(&exe);
    client.hello();
    const DETACHED: &str = "8"; // DETACHED_PROCESS
    const HIDDEN: &str = "134217728"; // CREATE_NO_WINDOW
    let me = std::env::current_exe().unwrap();
    // Antigravity CLI 的后台服务：`agy server run`，带一个看不见的控制台
    let agy = home.dir.join("agy.exe");
    std::fs::copy(&me, &agy).unwrap();
    // 在终端里起一个，返回它的进程号、口
    let start = |client: &mut Client, term: &str, name: &str, detach: &str| {
        let file = home.dir.join(name);
        let me = if name.starts_with("agy") { &agy } else { &me };
        let set = |name: &str, value: &str| format!("$env:{name}='{value}'; ");
        let args = "'--ignored','--exact','stand_in_service','server','run'";
        let line = format!(
            "{}{}$null = Start-Process '{}' -ArgumentList {args} -NoNewWindow -PassThru",
            set("KUAI_TEST_FILE", &file.display().to_string()),
            set("KUAI_TEST_DETACH", detach),
            me.display(),
        );
        client.line(term, &line);
        wait_until(name, || file.exists());
        let text = std::fs::read_to_string(&file).unwrap();
        let (pid, port) = text.split_once(' ').unwrap();
        (pid.to_string(), port.parse::<u16>().unwrap())
    };
    let connect = |port: u16| std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();

    let (stream, opened) = client.open("a", &home.dir);
    client.output_until(stream, "PS ");
    let (shared, port) = start(&mut client, &opened.term, "shared", DETACHED);
    let (idle, _) = start(&mut client, &opened.term, "idle", DETACHED);
    let (dev, dev_port) = start(&mut client, &opened.term, "dev", "");
    let (hidden, hidden_port) = start(&mut client, &opened.term, "hidden", HIDDEN);
    let (named, named_port) = start(&mut client, &opened.term, "agy-shared", HIDDEN);
    let (named_idle, _) = start(&mut client, &opened.term, "agy-idle", HIDDEN);
    let (typed, typed_port) = start(&mut client, &opened.term, "agy-typed", "");
    // 等都接上：接了才在连接表里
    let _held = [port, dev_port, hidden_port, named_port, typed_port].map(connect);
    std::thread::sleep(Duration::from_millis(200));
    client.call("session.close", json!({ "id": opened.term }));
    client.exit_of(stream);
    wait_until("没人连着的后台服务结束", || {
        !process_exists(&idle) && !process_exists(&named_idle)
    });
    wait_until("没脱离终端的结束，有人连着也一样", || {
        [&dev, &hidden, &typed]
            .iter()
            .all(|pid| !process_exists(pid))
    });
    assert!(process_exists(&shared), "别处正连着的后台服务留下");
    assert!(process_exists(&named), "AI 程序自己的后台服务也留下");

    // 自己退出的终端也一样
    let (stream, opened) = client.open("b", &home.dir);
    client.output_until(stream, "PS ");
    let (other, port) = start(&mut client, &opened.term, "other", DETACHED);
    let _held_too = connect(port);
    std::thread::sleep(Duration::from_millis(200));
    client.line(&opened.term, "exit");
    client.exit_of(stream);
    std::thread::sleep(Duration::from_millis(500));
    assert!(process_exists(&other), "别处正连着的后台服务留下");
    for (name, pid) in [
        ("shared", &shared),
        ("agy-shared", &named),
        ("other", &other),
    ] {
        std::fs::remove_file(home.dir.join(name)).unwrap();
        wait_until("替身退出", || !process_exists(pid));
    }
}

/// 照 AI 程序的样子经 Git Bash 起后台命令：起它们的 bash 马上退出，它们都在终端的作业外面。
#[test]
fn 结束终端时连_git_bash_起的后台命令一起结束_自己脱离终端的服务留下() {
    let bash = std::env::var("ProgramFiles").unwrap_or_default() + r"\Git\bin\bash.exe";
    if !Path::new(&bash).is_file() {
        eprintln!("没有 Git Bash，跳过");
        return;
    }
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    let mut client = home.connect(&exe);
    client.hello();
    let me = std::env::current_exe().unwrap().display().to_string();
    let me = me.replace('\\', "/");
    let service = |set: &str| {
        format!("{set} nohup '{me}' --ignored --exact stand_in_service >/dev/null 2>&1 &\n")
    };
    let script = [
        // Windows 的程序、MSYS 的程序各一个
        &service("KUAI_TEST_FILE=command")[..],
        "nohup sh -c 'cat /proc/$$/winpid > loop.tmp; mv loop.tmp loop; while :; do sleep 1; done' \
         >/dev/null 2>&1 &\n",
        // 自己脱离了终端的（DETACHED_PROCESS）
        &service("KUAI_TEST_FILE=service KUAI_TEST_DETACH=8"),
    ];
    std::fs::write(home.dir.join("background.sh"), script.concat()).unwrap();
    let (stream, opened) = client.open("a", &home.dir);
    client.output_until(stream, "PS ");
    // AI 程序给命令开的是看不见的控制台，不是终端的那个
    let line = format!("Start-Process '{bash}' background.sh -WindowStyle Hidden");
    client.line(&opened.term, &line);
    let pid = |name: &str| {
        let file = home.dir.join(name);
        wait_until(name, || file.exists());
        let text = std::fs::read_to_string(&file).unwrap();
        text.split_whitespace().next().unwrap().to_string()
    };
    let (command, repeat, service) = (pid("command"), pid("loop"), pid("service"));
    for pid in [&command, &repeat, &service] {
        assert!(process_exists(pid));
    }
    client.call("session.close", json!({ "id": opened.term }));
    client.exit_of(stream);
    wait_until("后台命令结束", || {
        !process_exists(&command) && !process_exists(&repeat)
    });
    // 托管进程收拾完才退出
    wait_until("托管进程退出", || pty_hosts(&home).is_empty());
    assert!(process_exists(&service), "自己脱离终端的服务留下");
    std::fs::remove_file(home.dir.join("service")).unwrap();
    wait_until("替身退出", || !process_exists(&service));
}

#[test]
fn 没人看着时结束的终端_归档里看得到() {
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    let mut first = home.connect(&exe);
    first.hello();
    let (stream, opened) = first.open("repo", &home.dir);
    pid_of_shell(&mut first, stream, &opened.term);
    // 两秒后自己退出
    first.line(
        &opened.term,
        r#"Start-Sleep 2; echo "LAST-$(40+2)"; exit 3"#,
    );
    first.output_until(stream, "Start-Sleep");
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
    assert!(second.archive_screen(&archived[0].id).contains("LAST-42"));
}

#[test]
fn 归档_手动归档_结束不留_叫停时归档_删除改名() {
    let home = Home::new();
    let exe = home.install("1.0.0-archive");
    let mut client = home.connect(&exe);
    client.hello();
    assert!(client.archives().is_empty());

    // 手动归档：存下画面、起的名字，再结束
    let (stream, opened) = client.open("repo", &home.dir);
    client.line(&opened.term, r#"echo "ONE-$(1+1)""#);
    client.output_until(stream, "ONE-2");
    let saved: Archived = serde_json::from_value(client.call(
        "session.archive",
        json!({ "id": opened.term, "name": "评审" }),
    ))
    .unwrap();
    assert_eq!(
        (saved.reason, saved.name.as_str(), saved.term.as_str()),
        (ArchiveReason::Manual, "评审", opened.term.as_str())
    );
    client.exit_of(stream);
    assert!(client.terms().is_empty());
    assert!(client.archive_screen(&saved.id).contains("ONE-2"));

    // 结束（term_close）的不留；什么都没输入过、自己结束的也不留
    let (stream, opened) = client.open("repo#2", &home.dir);
    client.line(&opened.term, r#"echo "TWO-$(1+1)""#);
    client.output_until(stream, "TWO-2");
    client.call("session.close", json!({ "id": opened.term }));
    client.exit_of(stream);
    assert_eq!(client.archives().len(), 1);

    // 叫停：还开着的归档
    let (stream, opened) = client.open("repo#3", &home.dir);
    client.line(&opened.term, r#"echo "THREE-$(1+1)""#);
    client.output_until(stream, "THREE-2");
    let (ok, text) = home.run(&exe, &["--stop"]);
    assert!(ok, "{text}");
    client.wait_closed();
    wait_until("常驻进程退出", || !home.run(&exe, &["status"]).0);

    let mut client = home.connect(&exe);
    client.hello();
    let list = client.archives();
    assert_eq!(list.len(), 2, "{list:?}");
    let stopped = list.iter().find(|a| a.key == "repo#3").unwrap();
    assert_eq!(stopped.reason, ArchiveReason::Stopped);
    assert!(client.archive_screen(&stopped.id).contains("THREE-2"));

    client.call(
        "archive.rename",
        json!({ "id": stopped.id, "name": "第三个" }),
    );
    client.call("archive.delete", json!({ "id": saved.id }));
    let list = client.archives();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "第三个");
}

/// 界面启动时几条连接一起到：头一条请旧的换成新的，后面的也要接到新的上，不能接回还没退出的旧的。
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
fn 新版本连上来_常驻进程换成新的_终端留着() {
    let home = Home::new();
    let old = home.install("1.0.0-aaaaaaaaaaaa");
    let new = home.install("1.0.1-bbbbbbbbbbbb");
    let mut first = home.connect(&old);
    assert_eq!(first.hello().build, "1.0.0-aaaaaaaaaaaa");
    let daemon_pid = first.info().pid;
    let (stream, opened) = first.open("repo", &home.dir);
    first.line(&opened.term, r#"$MARK='kept'; echo "READY-$(6*7)""#);
    first.output_until(stream, "READY-42");
    let shell_pid = pid_of_shell(&mut first, stream, &opened.term);
    // 一个开着但没人看的终端，和一个已经结束、归档了的
    let (_, idle) = first.open("idle", &home.dir);
    let (ended_stream, ended) = first.open("ended", &home.dir);
    pid_of_shell(&mut first, ended_stream, &ended.term);
    first.send("cancel", json!({ "id": ended_stream }), &[]);
    wait_until("从终端上断开", || {
        first
            .terms()
            .iter()
            .any(|t| t.term == ended.term && t.attached == 0)
    });
    first.line(&ended.term, r#"echo "GONE-$(1+1)"; exit 5"#);
    wait_until("那个终端结束、归档", || {
        !first.terms().iter().any(|t| t.term == ended.term)
    });
    // 升级的那一刻程序正在不停地输出，每行一个编号
    first.line(
        &opened.term,
        r#"$n=0; while($true){ $n++; echo "tick-$n."; Start-Sleep -Milliseconds 40 }"#,
    );
    first.output_until(stream, "tick-3.");

    // 新版本的客户端连上来
    let mut second = home.connect(&new);
    let hello = second.hello();
    assert_eq!(hello.build, "1.0.1-bbbbbbbbbbbb", "日志：\n{}", home.log());
    let new_pid = second.info().pid;
    assert_ne!(new_pid, daemon_pid, "Windows 上升级是换一个进程");
    // 原来连着的客户端被断开，旧的常驻进程退出
    first.wait_closed();
    wait_until("旧的常驻进程退出", || {
        !process_exists(&daemon_pid.to_string())
    });

    let terms = second.terms();
    assert_eq!(terms.len(), 2, "{terms:?}");
    assert!(terms.iter().any(|t| t.term == idle.term && t.alive));
    assert!(process_exists(&shell_pid));

    // 接上原来的终端：屏幕还在，后台的输出还在来，编号不重不漏
    let (stream, again) = second.open("repo", &home.dir);
    assert_eq!(
        (again.term.as_str(), again.created),
        (opened.term.as_str(), false)
    );
    // 先收完还原出来的屏幕（往回翻的记录多时分两段）：上面有那几行编号
    let mut seen = second.restored(stream, &again);
    assert!(seen.contains("tick-"), "{seen}");
    // 停下那个循环（Ctrl+C），看 shell 还是那个、变量还在
    second.send("term.input", json!({ "term": again.term }), b"\x03");
    // 等提示符出来再敲：打断的那一刻敲进去的字会被 shell 丢掉
    seen.push_str(&second.output_until(stream, ">"));
    second.line(&again.term, r#"echo "mark=$MARK=""#);
    seen.push_str(&second.output_until(stream, "mark=kept="));
    assert_eq!(pid_of_shell(&mut second, stream, &again.term), shell_pid);
    // 还原出来的屏幕加上之后的输出里，最后那一段编号是连着的
    let ticks: Vec<u32> = seen
        .split("tick-")
        .skip(1)
        .filter_map(|rest| rest.split('.').next()?.parse().ok())
        .collect();
    assert!(ticks.len() > 3, "{seen}");
    // 屏幕是从上往下还原的，之后的输出接在后面：从最大的编号往回数，一个都不缺
    let last = *ticks.iter().max().unwrap();
    let tail: Vec<u32> = ticks.iter().copied().filter(|n| *n + 20 > last).collect();
    for n in last.saturating_sub(19).max(1)..=last {
        assert!(tail.contains(&n), "少了 tick-{n}：{ticks:?}");
    }

    // 结束了的那个：归档还在
    let archived = second.archives();
    let gone = archived.iter().find(|a| a.term == ended.term).unwrap();
    assert_eq!(gone.exit, Some(5));
    assert!(second.archive_screen(&gone.id).contains("GONE-2"));
    // 新开的终端编号不和带过来的重
    let (_, fresh) = second.open("fresh", &home.dir);
    assert!(fresh.created);
    assert!(![&opened.term, &idle.term, &ended.term].contains(&&fresh.term));

    // 旧版本的客户端再连：不把常驻进程换回去，照样能用
    let mut third = home.connect(&old);
    assert_eq!(third.hello().build, "1.0.1-bbbbbbbbbbbb");
    assert_eq!(third.info().pid, new_pid);
    third.call("ping", json!({}));
    // 新版本那个客户端没被断开
    second.call("ping", json!({}));
    // 清理旧版本时不能删的那个目录
    let current = std::fs::read_to_string(home.run_dir().join("current")).unwrap();
    assert_eq!(current, "1.0.1-bbbbbbbbbbbb");
    assert!(
        home.dir.join(r".kuai\bin\kuai.exe").is_file(),
        "换过来的也建好入口"
    );
    // 交接文件读完就删
    assert!(!home.run_dir().join("handoff").exists());
}

#[test]
fn 几个客户端同时连_只拉起一个常驻进程() {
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
fn 叫停以后终端里的程序也结束_运行时的文件删掉() {
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    // 没在跑的时候：状态命令报错，不会顺手拉起来
    let (ok, _) = home.run(&exe, &["status"]);
    assert!(!ok);

    let mut client = home.connect(&exe);
    client.hello();
    let (stream, opened) = client.open("repo", &home.dir);
    let shell_pid = pid_of_shell(&mut client, stream, &opened.term);
    let (ok, text) = home.run(&exe, &["--stop"]);
    assert!(ok, "{text}");
    client.wait_closed();
    wait_until("shell 退出", || !process_exists(&shell_pid));
    // 只留下锁文件和日志；放终端说明的目录空着留下
    let cards = home.run_dir().join("pty");
    wait_until("终端的说明删掉", || {
        std::fs::read_dir(&cards).is_ok_and(|mut dir| dir.next().is_none())
    });
    let mut left: Vec<String> = std::fs::read_dir(home.run_dir())
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, ["kuaid.lock", "kuaid.log", "pty"]);
    // 再连：拉起一个新的
    let mut again = home.connect(&exe);
    assert!(again.hello().daemon);
    assert!(again.terms().is_empty());
}

#[test]
fn 装好新版本后清掉旧版本_正在用的留着() {
    let home = Home::new();
    let old = home.install("1.0.0-aaaaaaaaaaaa");
    let stale = home.install("0.9.0-cccccccccccc");
    let mut client = home.connect(&old);
    client.hello();
    let new = home.install("1.0.1-bbbbbbbbbbbb");
    let (ok, text) = home.run(&new, &["--installed"]);
    assert!(ok, "{text}");
    assert!(new.is_file());
    assert!(old.is_file(), "常驻进程正在用的那一版不能删");
    assert!(!stale.exists(), "没人用的旧版本应该删掉");
    assert!(home.run_dir().is_dir());
}

/// 传一块文件上去，返回 kuaid 的回答。
/// 扮成正在运行的 Kuai：守一根管道，名字写在 `run/kuai.pipe` 里；转接程序（或者正在升级的常驻进程）
/// 来请它拉起常驻进程，它就照客户端 `instance.rs` 那样跑 `kuaid.exe --spawn-daemon`，回一个 `1`。
/// 收到的请求都记下来。
struct FakeKuai {
    asked: Receiver<Value>,
}

impl FakeKuai {
    fn start(home: &Home) -> FakeKuai {
        use std::os::windows::io::FromRawHandle as _;
        use windows_sys::Win32::Foundation::{GetLastError, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
        use windows_sys::Win32::System::Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
        };
        const ERROR_PIPE_CONNECTED: u32 = 535;

        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            r"\\.\pipe\Kuai-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let create = move || {
            // SAFETY: 名字以 0 结尾；返回的句柄下面交给 File 管
            let pipe = unsafe {
                CreateNamedPipeW(
                    wide.as_ptr(),
                    PIPE_ACCESS_DUPLEX,
                    PIPE_REJECT_REMOTE_CLIENTS,
                    PIPE_UNLIMITED_INSTANCES,
                    512,
                    4096,
                    0,
                    std::ptr::null(),
                )
            };
            assert_ne!(pipe, INVALID_HANDLE_VALUE, "建不了管道");
            pipe as usize
        };
        // 先建好再写名字：照着名字找过来的一定连得上
        let mut pipe = create();
        std::fs::create_dir_all(home.run_dir()).unwrap();
        std::fs::write(home.run_dir().join("kuai.pipe"), &name).unwrap();
        let (tx, asked) = mpsc::channel();
        let dir = home.dir.clone();
        std::thread::spawn(move || {
            loop {
                let handle = pipe as *mut core::ffi::c_void;
                // SAFETY: 句柄是上面建的；连上以后归 File 所有，丢弃时关掉
                let connected = unsafe {
                    ConnectNamedPipe(handle, std::ptr::null_mut()) != 0
                        || GetLastError() == ERROR_PIPE_CONNECTED
                };
                let mut file = unsafe { std::fs::File::from_raw_handle(handle) };
                pipe = create();
                if !connected {
                    continue;
                }
                let mut line = String::new();
                if std::io::BufRead::read_line(&mut BufReader::new(&file), &mut line).is_err() {
                    continue;
                }
                let Ok(request) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let mut cmd = Command::new(request["daemon"].as_str().unwrap_or_default());
                cmd.arg("--spawn-daemon")
                    .env("FR_KUAID_HOME", &dir)
                    .env("FR_TEST_NO_BUILTIN", "wsl-reach");
                if let Some(state) = request["resume"].as_str() {
                    cmd.args(["--resume", state]);
                }
                let started = cmd.status().is_ok_and(|status| status.success());
                if tx.send(request).is_err() {
                    return;
                }
                if started {
                    let _ = file.write_all(b"1");
                    let _ = file.sync_all();
                }
            }
        });
        FakeKuai { asked }
    }

    /// 下一条收到的请求。
    fn next(&self) -> Value {
        self.asked.recv_timeout(TIMEOUT).expect("没有来请 Kuai")
    }
}

#[test]
fn 运行着_kuai_时常驻进程由它拉起_升级换新也是() {
    let home = Home::new();
    let old = home.install("1.0.0-aaaaaaaaaaaa");
    let new = home.install("1.0.1-bbbbbbbbbbbb");
    let kuai = FakeKuai::start(&home);
    let mut first = home.connect(&old);
    assert_eq!(first.hello().build, "1.0.0-aaaaaaaaaaaa");
    let asked = kuai.next();
    assert_eq!(asked["daemon"].as_str().map(Path::new), Some(old.as_path()));
    assert!(asked["resume"].is_null(), "{asked}");
    // 只请了这一次：常驻进程是它拉起的那一个
    assert!(kuai.asked.try_recv().is_err());
    let old_pid = first.info().pid;
    let (stream, opened) = first.open("repo", &home.dir);
    let shell_pid = pid_of_shell(&mut first, stream, &opened.term);

    // 新版本连上来：旧的常驻进程把交接文件写好，请 Kuai 起新的
    let mut second = home.connect(&new);
    assert_eq!(second.hello().build, "1.0.1-bbbbbbbbbbbb");
    let asked = kuai.next();
    assert_eq!(asked["daemon"].as_str().map(Path::new), Some(new.as_path()));
    let handoff = home.run_dir().join("handoff");
    assert_eq!(
        asked["resume"].as_str().map(Path::new),
        Some(handoff.as_path())
    );
    first.wait_closed();
    assert_ne!(second.info().pid, old_pid);
    let terms = second.terms();
    assert!(
        terms.iter().any(|t| t.term == opened.term && t.alive),
        "{terms:?}"
    );
    assert!(process_exists(&shell_pid), "终端里的 shell 没了");
    assert!(
        home.log()
            .contains("Asked Kuai to launch the new executable"),
        "{}",
        home.log()
    );
}

/// 转接程序发现常驻进程在会话 0、自己在桌面上时发的就是 `move`（那种情形这里造不出来，
/// 直接发这个请求）：常驻进程用自己这一版重新起一遍，请 Kuai 来起，终端留着。
#[test]
fn 搬到桌面上_同一版重新起一遍_终端留着() {
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    let mut first = home.connect(&exe);
    let old_pid = first.info().pid;
    assert!(first.info().session.is_some());
    let (stream, opened) = first.open("repo", &home.dir);
    let shell_pid = pid_of_shell(&mut first, stream, &opened.term);
    // 常驻进程是转接程序自己拉起的；之后 Kuai 启动了
    let kuai = FakeKuai::start(&home);
    first.send("daemon.move", json!({}), &[]);
    let asked = kuai.next();
    assert_eq!(asked["daemon"].as_str().map(Path::new), Some(exe.as_path()));
    assert!(asked["resume"].is_string(), "{asked}");
    first.wait_closed();
    let mut second = home.connect(&exe);
    assert_ne!(second.info().pid, old_pid);
    let terms = second.terms();
    assert!(
        terms.iter().any(|t| t.term == opened.term && t.alive),
        "{terms:?}"
    );
    assert!(process_exists(&shell_pid), "终端里的 shell 没了");
    // 接上去还敲得动
    let (stream, again) = second.open("repo", &home.dir);
    assert_eq!(again.term, opened.term);
    assert_eq!(pid_of_shell(&mut second, stream, &again.term), shell_pid);
}

#[test]
fn kuai_的管道连不上时自己拉起常驻进程() {
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    // Kuai 退出时没来得及删的文件：里面写的管道已经没有了
    std::fs::create_dir_all(home.run_dir()).unwrap();
    std::fs::write(home.run_dir().join("kuai.pipe"), r"\\.\pipe\Kuai-test-gone").unwrap();
    let mut client = home.connect(&exe);
    assert!(client.hello().daemon);
    // 写的不是 Kuai 的管道：不去连
    std::fs::write(home.run_dir().join("kuai.pipe"), r"\\.\pipe\other").unwrap();
    assert!(home.connect(&exe).hello().daemon);
}

fn put(client: &mut Client, params: Value, bytes: &[u8]) -> FilePutReply {
    let id = client.send("fs.upload", params, bytes);
    let (response, _) = client.reply(id, "file_put 的回答");
    assert_eq!(response.error, None, "file_put 失败");
    serde_json::from_value(response.result.unwrap()).unwrap()
}

#[test]
fn 传上来的文件_终端里的程序读得到_列目录从盘符往下() {
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    let mut client = home.connect(&exe);
    client.hello();
    let content: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    let chunks: Vec<&[u8]> = content.chunks(120_000).collect();
    let first = put(&mut client, json!({ "name": "截 图 1.png" }), chunks[0]);
    put(&mut client, json!({ "upload": first.upload }), chunks[1]);
    let last = put(
        &mut client,
        json!({ "upload": first.upload, "done": true }),
        chunks[2],
    );
    assert_eq!(last.received, 300_000);
    // 放在 .kuai/drop 下，名字里的空格换掉了，路径用正斜杠：贴进终端不用加引号
    let path = last.path.unwrap();
    assert!(!path.contains('\\') && !path.contains(' '), "{path}");
    assert!(path.ends_with("/.kuai/drop/截_图_1.png"), "{path}");
    assert_eq!(std::fs::read(&path).unwrap(), content);

    // 终端里的程序拿这个路径读得到
    let (stream, opened) = client.open("repo", &home.dir);
    client.line(
        &opened.term,
        &format!(r#"echo "size=$((Get-Item {path}).Length)!""#),
    );
    client.output_until(stream, "size=300000!");

    // 列目录：虚拟的根下面是各个盘，点进去是盘的根目录
    let top = client.call("dir.list", json!({ "path": "/" }));
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    assert!(
        top["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["name"] == drive.as_str()),
        "{top}"
    );
    let root = client.call("dir.list", json!({ "path": format!("/{drive}") }));
    assert_eq!(root["path"], format!("{drive}/"));
    assert_eq!(root["parent"], "/");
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

/// 定时任务：`repo` 里每天 9 点，用 PowerShell 的 `Write-Output` 把提示词打出来。
/// `exits`：PowerShell 里只有运行完就退出的程序作为参数传提示词，别的起来以后粘贴（`Write-Output`
/// 不是子进程，粘贴会当成没送达）。
fn echo_task(repo: &Path, extra: Value) -> Value {
    let mut task = json!({
        "id": "t1",
        "name": "夜间 测试",
        "prompt": "kuai-task-hello",
        "repo": repo,
        "preset": { "name": "echo", "command": "Write-Output" },
        "launch": { "command": "Write-Output", "prompt": "arg", "exits": true },
        "shell": shell(),
        "schedule": { "kind": "daily", "time": "09:00" },
    });
    for (key, value) in extra.as_object().unwrap() {
        task[key] = value.clone();
    }
    json!({ "ops": [{ "op": "set", "task": task }] })
}

#[test]
fn 定时任务到点开终端输入命令_结束时存下画面_没改动的工作树删掉() {
    let mut home = Home::new();
    // 假钟：差几秒九点
    home.env = vec![
        ("FR_KUAID_CLOCK".into(), "2026-11-27 08:59:56".into()),
        ("FR_KUAID_TASK_TICK".into(), "300".into()),
    ];
    let exe = home.install("1.0.0-tasks");
    let repo = home.dir.join("code").join("app");
    make_repo(&repo);
    let mut client = home.connect(&exe);
    client.hello();
    let watch = client.send("events.subscribe", json!({ "topics": ["tasks"] }), &[]);
    let (first, _) = client.take("任务的快照", |r| r.id == watch && r.chunk);
    let snapshot = first.result.unwrap()["snapshot"].clone();
    let clock = &(snapshot.as_array().unwrap().iter())
        .find(|item| item["kind"] == "clock")
        .unwrap()["data"];
    assert_eq!(clock["zone"], "test");
    assert_eq!(clock["now"]["hour"], 8);

    let applied = client.call(
        "task.apply",
        echo_task(&repo, json!({ "worktree": "head" })),
    );
    assert_eq!(applied["tasks"][0]["id"], "t1");

    // 到九点：开了终端、记了一条运行记录
    let mut run = Value::Null;
    wait_until("九点的运行", || {
        run = client.call("task.get", json!({}))["runs"][0].clone();
        run["term"].is_string()
    });
    assert_eq!(run["outcome"], "started");
    assert_eq!(run["trigger"], "scheduled");
    assert_eq!(run["at"]["hour"], 9);
    let term = run["term"].as_str().unwrap().to_string();
    let worktree = PathBuf::from(run["worktree"].as_str().unwrap());
    assert!(worktree.is_dir(), "工作树没建：{worktree:?}");
    assert!(
        worktree
            .to_string_lossy()
            .ends_with(r"app.worktrees\夜间-测试-1127-0900"),
        "{worktree:?}"
    );
    // 终端开在工作树里，叫仓库的第 2 个终端；命令输入了，提示词打出来了（只看着接上，不改大小）
    let info = client.terms().into_iter().find(|t| t.term == term).unwrap();
    assert!(info.key.ends_with("\u{1f}2"), "{:?}", info.key);
    assert_eq!(PathBuf::from(&info.cwd), worktree);
    let stream = client.send(
        "term.attach",
        json!({ "term": term, "cols": 120, "rows": 36, "watch": true }),
        &[],
    );
    let seen = client.output_until(stream, "kuai-task-hello");
    // PowerShell 边打边上色，命令被转义序列拆开了，只看变量名在
    assert!(seen.contains("KUAI_TASK_PROMPT"), "{seen:?}");
    client.send("cancel", json!({ "id": stream }), &[]);

    // 上一次还在运行（刚开的）：立即运行跳过
    let skipped = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(skipped["outcome"], "skipped");
    assert_eq!(skipped["reason"], "上一次仍在运行");

    // 订阅的收到了这次运行（改动或快照里）
    let run_of = |event: &Value| {
        let items = event.get("changes").or_else(|| event.get("snapshot"))?;
        (items.as_array()?.iter())
            .find(|item| item["kind"] == "run" && item["data"]["term"].is_string())
            .map(|item| item["data"].clone())
    };
    let (pushed, _) = client.take("运行记录的推送", |r| {
        r.id == watch && r.chunk && r.result.as_ref().and_then(run_of).is_some()
    });
    assert_eq!(run_of(&pushed.result.unwrap()).unwrap()["task"], "t1");

    // 结束终端：存下画面，工作树里没改动，连同分支删掉
    client.call("session.close", json!({ "id": term }));
    let file = client.call("task.get", json!({}));
    let ended = file["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["term"] == term.as_str())
        .unwrap()
        .clone();
    assert!(ended["ended"].is_u64());
    assert_eq!(ended["screen"], true);
    assert_eq!(ended["changes"], 0);
    wait_until("没改动的工作树删掉", || !worktree.exists());
    wait_until("空着的 app.worktrees 一起删掉", || {
        !worktree.parent().unwrap().exists()
    });
    wait_until("分支一起删掉", || {
        let branches = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["branch", "--list"])
            .output()
            .unwrap();
        !String::from_utf8_lossy(&branches.stdout).contains("夜间")
    });
    let id = client.send("task.screen", json!({ "run": ended["id"] }), &[]);
    let (response, screen) = client.reply(id, "task.screen 的回答");
    assert_eq!(response.error, None);
    assert!(String::from_utf8_lossy(&screen).contains("kuai-task-hello"));

    // 有按时运行的任务：常驻进程不因为空闲退出（这里只看它报的终端数，空闲退出要十分钟）
    client.call(
        "task.apply",
        json!({ "ops": [{ "op": "remove", "id": "t1" }] }),
    );
    assert_eq!(client.call("task.get", json!({}))["runs"], json!([]));
}

#[test]
fn 定时任务_运行前检查不通过就跳过_不开终端() {
    let home = Home::new();
    let exe = home.install("1.0.0-task-check");
    let repo = home.dir.join("code").join("app");
    make_repo(&repo);
    let mut client = home.connect(&exe);
    client.hello();
    client.call("task.apply", echo_task(&repo, json!({ "check": "exit 3" })));
    let skipped = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(skipped["outcome"], "skipped", "{skipped}");
    assert_eq!(skipped["reason"], "检查退出码 3", "{skipped}");
    assert!(skipped["term"].is_null(), "{skipped}");
    assert!(client.terms().is_empty(), "不该开终端");
    // 通过的照常运行
    client.call("task.apply", echo_task(&repo, json!({ "check": "exit 0" })));
    let started = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(started["outcome"], "started", "{started}");
}

#[test]
fn 定时任务_工作树里有改动就留着() {
    let mut home = Home::new();
    home.env = vec![("FR_KUAID_TASK_TICK".into(), "300".into())];
    let exe = home.install("1.0.0-tasks2");
    let repo = home.dir.join("code").join("app");
    make_repo(&repo);
    let mut client = home.connect(&exe);
    client.hello();
    // 手动运行的任务：命令往工作树里写一个文件
    let task = echo_task(
        &repo,
        json!({
            "worktree": "head",
            "schedule": { "kind": "manual" },
            "launch": { "command": "Set-Content new.txt", "prompt": "arg", "exits": true },
        }),
    );
    client.call("task.apply", task);
    let run = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(run["outcome"], "started", "{run}");
    assert_eq!(run["trigger"], "manual");
    let worktree = PathBuf::from(run["worktree"].as_str().unwrap());
    wait_until("命令写出文件", || worktree.join("new.txt").is_file());
    let term = run["term"].as_str().unwrap();
    client.call("session.close", json!({ "id": term }));
    let ended = client.call("task.get", json!({}))["runs"][0].clone();
    assert_eq!(ended["changes"], 1);
    assert!(worktree.is_dir(), "有改动的工作树被删了");
}

#[test]
fn 仅一次的任务_到点时刚点的还在运行_跳过并停用() {
    let mut home = Home::new();
    home.env = vec![
        ("FR_KUAID_CLOCK".into(), "2026-11-27 08:59:54".into()),
        ("FR_KUAID_TASK_TICK".into(), "300".into()),
    ];
    let exe = home.install("1.0.0-tasks-once");
    let repo = home.dir.join("code").join("app");
    make_repo(&repo);
    let mut client = home.connect(&exe);
    client.hello();
    let task = echo_task(
        &repo,
        json!({ "schedule": { "kind": "once", "date": "2026-11-27", "time": "09:00" } }),
    );
    client.call("task.apply", task);
    // 九点前试运行：会话刚开，算「仍在运行」
    let manual = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(manual["outcome"], "started", "{manual}");
    assert_eq!(manual["at"]["hour"], 8, "试运行要在九点前：{manual}");

    let mut scheduled = Value::Null;
    wait_until("九点的运行", || {
        let runs = client.call("task.get", json!({}))["runs"].clone();
        scheduled = runs
            .as_array()
            .unwrap()
            .iter()
            .find(|run| run["trigger"] == "scheduled")
            .cloned()
            .unwrap_or(Value::Null);
        !scheduled.is_null()
    });
    assert_eq!(scheduled["outcome"], "skipped", "{scheduled}");
    assert_eq!(scheduled["reason"], "上一次仍在运行", "{scheduled}");
    wait_until("用掉了计划，停用", || {
        client.call("task.get", json!({}))["tasks"][0]["enabled"] == false
    });
}

/// 假的 Claude Code：粘进提示词以后干一阵活（ping 每秒一行），干完停在输入上，一直不退出。
fn fake_agent(home: &Home) -> PathBuf {
    let bin = home.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let path = bin.join("claude.cmd");
    let script = [
        "@echo off",
        "echo fake-agent-ready",
        "set /p line=",
        "echo fake-agent-working",
        "ping -n 26 127.0.0.1",
        "echo fake-agent-idle",
        ":wait",
        "set /p line=",
        "goto wait",
    ];
    std::fs::write(&path, script.join("\r\n") + "\r\n").unwrap();
    path
}

#[test]
fn 定时任务_ai_助手干完停在输入上_不算仍在运行() {
    let mut home = Home::new();
    home.env = vec![("FR_KUAID_TASK_TICK".into(), "300".into())];
    let exe = home.install("1.0.0-tasks-idle");
    let repo = home.dir.join("code").join("app");
    make_repo(&repo);
    let agent = fake_agent(&home);
    let mut client = home.connect(&exe);
    client.hello();
    // 自定义命令写假程序的完整路径：认作 Claude Code，启动后粘贴提示词
    let command = agent.to_string_lossy().into_owned();
    client.call(
        "task.apply",
        echo_task(
            &repo,
            json!({
                "schedule": { "kind": "manual" },
                "custom": true,
                "launch": { "command": command, "prompt": "arg" },
            }),
        ),
    );
    let first = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(first["outcome"], "started", "{first}");
    let started = Instant::now();
    let term = first["term"].as_str().unwrap().to_string();
    let stream = client.send(
        "term.attach",
        json!({ "term": term, "cols": 120, "rows": 36, "watch": true }),
        &[],
    );
    client.output_until(stream, "fake-agent-working");

    // 开出来 20 秒以后还在干活：仍在运行
    std::thread::sleep(Duration::from_secs(21).saturating_sub(started.elapsed()));
    let busy = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(busy["outcome"], "skipped", "{busy}");
    assert_eq!(busy["reason"], "上一次仍在运行");

    // 干完了、停在输入上（程序还在）：10 秒以后不再算仍在运行
    client.output_until(stream, "fake-agent-idle");
    client.send("cancel", json!({ "id": stream }), &[]);
    std::thread::sleep(Duration::from_secs(12));
    let info = client.terms().into_iter().find(|t| t.term == term).unwrap();
    assert!(
        info.programs
            .as_ref()
            .is_some_and(|names| !names.is_empty()),
        "假程序退出了：{info:?}"
    );
    let next = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(next["outcome"], "started", "{next}");
}

/// 假的 Claude Code（`claude.cmd` 运行 PowerShell 脚本）：画一个 `❯ ` 输入框，敲的字照样显示；第一下
/// 回车不算（像 Claude Code 画好界面以前收到的），第二下才发出去，写 `SUBMITTED <第几下回车>: <字>`。
fn fake_lost_enter(home: &Home) -> PathBuf {
    let bin = home.dir.join("lost-enter");
    std::fs::create_dir_all(&bin).unwrap();
    let script = bin.join("fake.ps1");
    let lines = [
        "[Console]::OutputEncoding = [Text.Encoding]::UTF8",
        "$marks = [regex]::Escape([string][char]27) + '\\[20[01]~'",
        "$prompt = [string][char]0x276F + ' '",
        "$buf = ''",
        "$enters = 0",
        "[Console]::Write($prompt)",
        "while ($true) {",
        "  $k = [Console]::ReadKey($true)",
        "  if ($k.Key -eq 'Enter') {",
        "    $enters++",
        "    if ($enters -eq 1) { continue }",
        "    [Console]::WriteLine()",
        "    [Console]::WriteLine('SUBMITTED ' + $enters + ': ' + ($buf -replace $marks, ''))",
        "    [Console]::Write($prompt)",
        "    $buf = ''",
        "    continue",
        "  }",
        "  $buf += $k.KeyChar",
        "  [Console]::Write(\"`r\" + $prompt + ($buf -replace $marks, ''))",
        "}",
    ];
    std::fs::write(&script, lines.join("\r\n") + "\r\n").unwrap();
    let path = bin.join("claude.cmd");
    let wrapper = format!(
        "@echo off\r\npowershell -NoLogo -NoProfile -ExecutionPolicy Bypass -File \"{}\"\r\n",
        script.display()
    );
    std::fs::write(&path, wrapper).unwrap();
    path
}

#[test]
fn 新开终端写的第一句话_回车没算数时补按一次() {
    let home = Home::new();
    let exe = home.install("1.0.0-lost-enter");
    let agent = fake_lost_enter(&home);
    let mut client = home.connect(&exe);
    client.hello();
    let command = agent.to_string_lossy().into_owned();
    let id = client.send(
        "term.open",
        json!({
            "key": home.dir, "cwd": home.dir, "cols": 160, "rows": 30, "shell": shell(),
            "launch": { "launch": { "command": command, "prompt": "arg" }, "prompt": "hello there" },
        }),
        &[],
    );
    let (response, _) = client.take("term.open 的回答", |r| r.id == id && r.ask.is_none());
    assert_eq!(response.error, None, "开不了终端");
    let term = serde_json::from_value::<TermOpened>(response.result.unwrap())
        .unwrap()
        .term;
    wait_until("补按回车发出去", || {
        screen_of(&mut client, &term).contains("SUBMITTED 2: hello there")
    });
    // 发出去以后输入框空了：不再按
    std::thread::sleep(Duration::from_secs(3));
    let screen = screen_of(&mut client, &term);
    assert!(!screen.contains("SUBMITTED 3"), "{screen}");
}

/// 假的 Codex：命令提示符拷成 `codex.exe`（进程名认作 Codex），干 5 秒活（ping 每秒一行），干完停在
/// 输入上，一直不退出。`background`：干完时起一个在后台睡这么多秒的 PowerShell（像 Claude Code 的后台
/// 任务）。返回任务里写的命令。
fn fake_codex(home: &Home, background: Option<u32>) -> String {
    let bin = home.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let system = std::env::var_os("SystemRoot").unwrap();
    let exe = bin.join("codex.exe");
    std::fs::copy(PathBuf::from(system).join("System32").join("cmd.exe"), &exe).unwrap();
    let script = bin.join("fake-codex.cmd");
    let sleep = background.map(|secs| {
        format!("start \"\" /b powershell -NoLogo -NoProfile -NonInteractive -Command Start-Sleep {secs}")
    });
    let lines = [
        "@echo off".to_string(),
        "echo fake-agent-working".into(),
        "ping -n 6 127.0.0.1".into(),
        sleep.unwrap_or_default(),
        "echo fake-agent-idle".into(),
        ":wait".into(),
        "set /p line=".into(),
        "goto wait".into(),
    ];
    std::fs::write(&script, lines.join("\r\n") + "\r\n").unwrap();
    format!("{} /d /c {}", exe.display(), script.display())
}

#[test]
fn ai_程序工作时挡住睡眠_停下以后放开_关掉开关马上放开() {
    let mut home = Home::new();
    home.env = vec![("FR_KUAID_AWAKE_FAST".into(), "1".into())];
    let exe = home.install("1.0.0-awake");
    let command = fake_codex(&home, None);
    let mut client = home.connect(&exe);
    client.hello();
    let awake = |client: &mut Client| client.call("daemon.status", json!({}))["awake"].clone();
    let now = awake(&mut client);
    assert_eq!(now["on"], true, "默认开：{now}");
    assert_ne!(now["held"], true, "没有会话在工作：{now}");

    // 终端里的假 Codex 干 5 秒活：挡住，干完停在输入上，过一会儿放开
    let (_, opened) = client.open("awake", &home.dir);
    client.line(&opened.term, &command);
    wait_until("挡住睡眠", || {
        let now = awake(&mut client);
        now["held"] == true && now["working"].as_u64() >= Some(1)
    });
    wait_until("干完以后放开", || awake(&mut client)["held"] != true);

    // 又在工作时关掉开关：马上放开
    client.line(&opened.term, &command);
    wait_until("又挡住", || awake(&mut client)["held"] == true);
    client.call(
        "state.apply",
        json!({ "ops": [{ "op": "set_awake", "on": false }] }),
    );
    wait_until("关掉以后放开", || {
        let now = awake(&mut client);
        now["on"] == false && now["held"] != true
    });
}

/// 运行记录里编号是 `id` 的那次。
fn run_of(client: &mut Client, id: &Value) -> Value {
    let runs = client.call("task.get", json!({}))["runs"].clone();
    (runs.as_array().unwrap().iter())
        .find(|run| run["id"] == *id)
        .cloned()
        .unwrap_or(Value::Null)
}

#[test]
fn 定时任务_ai_回答完没人看_闲置结束并记下会话号() {
    let mut home = Home::new();
    let codex_home = home.dir.join("codex-home");
    home.env = vec![
        ("FR_KUAID_TASK_TICK".into(), "300".into()),
        ("FR_KUAID_TASK_IDLE".into(), "10000".into()),
        (
            "CODEX_HOME".into(),
            codex_home.to_string_lossy().into_owned(),
        ),
    ];
    let exe = home.install("1.0.0-tasks-idle-close");
    let repo = home.dir.join("code").join("app");
    make_repo(&repo);
    // Codex 的会话记录：开在仓库里（归档那边按目录和时间认）
    let day = codex_home
        .join("sessions")
        .join("2026")
        .join("12")
        .join("09");
    std::fs::create_dir_all(&day).unwrap();
    let conversation = "019af0c2-5b1e-7d40-9a8e-3c2f4b6d8e10";
    let meta = json!({
        "type": "session_meta",
        "payload": { "id": conversation, "cwd": repo },
    });
    std::fs::write(day.join("rollout-test.jsonl"), format!("{meta}\n")).unwrap();
    let command = fake_codex(&home, None);
    let mut client = home.connect(&exe);
    client.hello();
    client.call(
        "task.apply",
        echo_task(
            &repo,
            json!({
                "schedule": { "kind": "manual" },
                "custom": true,
                "launch": { "command": command, "prompt": "arg" },
            }),
        ),
    );

    // 没人看：干完活闲置 10 秒，结束它，存下画面，记下会话号
    let first = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(first["outcome"], "started", "{first}");
    let term = first["term"].as_str().unwrap().to_string();
    let mut ended = Value::Null;
    wait_until("没人看的闲置结束", || {
        ended = run_of(&mut client, &first["id"]);
        !ended["ended"].is_null()
    });
    assert_eq!(ended["idle_closed"], true, "{ended}");
    assert_eq!(ended["program"], "codex", "{ended}");
    assert_eq!(ended["resume"], conversation, "{ended}");
    assert!(client.terms().iter().all(|t| t.term != term), "终端还在");
    let id = client.send("task.screen", json!({ "run": ended["id"] }), &[]);
    let (response, screen) = client.reply(id, "task.screen 的回答");
    assert_eq!(response.error, None);
    assert!(String::from_utf8_lossy(&screen).contains("fake-agent-idle"));

    // 有人看着（只看的也算）：闲置多久都不结束；看过、走开 10 秒后结束
    let second = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(second["outcome"], "started", "{second}");
    let term = second["term"].as_str().unwrap().to_string();
    let stream = client.send(
        "term.attach",
        json!({ "term": term, "cols": 120, "rows": 36, "watch": true }),
        &[],
    );
    client.output_until(stream, "fake-agent-idle");
    std::thread::sleep(Duration::from_secs(13));
    let watched = run_of(&mut client, &second["id"]);
    assert!(watched["ended"].is_null(), "有人看着也结束了：{watched}");
    client.send("cancel", json!({ "id": stream }), &[]);
    let left = Instant::now();
    wait_until("走开以后的闲置结束", || {
        ended = run_of(&mut client, &second["id"]);
        !ended["ended"].is_null()
    });
    assert!(left.elapsed() >= Duration::from_secs(9), "没等走开 10 秒");
    assert_eq!(ended["idle_closed"], true, "{ended}");
}

#[test]
fn 定时任务_ai_闲着时后台命令还在跑_跑完再闲够了才结束() {
    let mut home = Home::new();
    home.env = vec![
        ("FR_KUAID_TASK_TICK".into(), "300".into()),
        ("FR_KUAID_TASK_IDLE".into(), "8000".into()),
    ];
    let exe = home.install("1.0.0-tasks-idle-background");
    let repo = home.dir.join("code").join("app");
    make_repo(&repo);
    let command = fake_codex(&home, Some(20));
    let mut client = home.connect(&exe);
    client.hello();
    client.call(
        "task.apply",
        echo_task(
            &repo,
            json!({
                "schedule": { "kind": "manual" },
                "custom": true,
                "launch": { "command": command, "prompt": "arg" },
            }),
        ),
    );
    let run = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(run["outcome"], "started", "{run}");
    let started = Instant::now();
    // 干完活闲置 8 秒以后，后台命令还在跑：不结束
    std::thread::sleep(Duration::from_secs(20).saturating_sub(started.elapsed()));
    let now = run_of(&mut client, &run["id"]);
    assert!(now["ended"].is_null(), "后台命令还在跑就结束了：{now}");
    // 后台命令跑了 20 秒（从第 5 秒起），早过了闲置的 8 秒：跑完的那一下不结束（AI 这时该接着干了），再闲
    // 8 秒才结束
    let mut ended = Value::Null;
    wait_until("后台命令跑完以后的闲置结束", || {
        ended = run_of(&mut client, &run["id"]);
        !ended["ended"].is_null()
    });
    assert!(
        started.elapsed() >= Duration::from_secs(31),
        "后台命令刚跑完就结束了：{:?}",
        started.elapsed()
    );
    assert_eq!(ended["idle_closed"], true, "{ended}");
}

#[test]
fn 定时任务_叫停常驻进程时先存下还开着的运行的画面() {
    let mut home = Home::new();
    home.env = vec![("FR_KUAID_TASK_TICK".into(), "300".into())];
    let exe = home.install("1.0.0-tasks3");
    let repo = home.dir.join("code").join("app");
    make_repo(&repo);
    let mut client = home.connect(&exe);
    client.hello();
    let task = echo_task(
        &repo,
        json!({ "worktree": "head", "schedule": { "kind": "manual" } }),
    );
    client.call("task.apply", task);
    let run = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(run["outcome"], "started", "{run}");
    let term = run["term"].as_str().unwrap().to_string();
    let worktree = PathBuf::from(run["worktree"].as_str().unwrap());
    let stream = client.send(
        "term.attach",
        json!({ "term": term, "cols": 120, "rows": 36, "watch": true }),
        &[],
    );
    client.output_until(stream, "kuai-task-hello");
    client.send("cancel", json!({ "id": stream }), &[]);

    // 叫停（主机页的「重启…」也是这样）：那次运行还开着
    let (ok, text) = home.run(&exe, &["--stop"]);
    assert!(ok, "{text}");
    client.wait_closed();
    wait_until("常驻进程退出", || !home.run(&exe, &["status"]).0);

    // 再连上来：记成结束了、存下了画面，没改动的工作树删掉了
    let mut client = home.connect(&exe);
    client.hello();
    let ended = client.call("task.get", json!({}))["runs"][0].clone();
    assert!(ended["ended"].is_u64(), "{ended}");
    assert_eq!(ended["screen"], true, "{ended}");
    assert_eq!(ended["changes"], 0, "{ended}");
    assert!(!worktree.exists(), "没改动的工作树没删：{worktree:?}");
    let id = client.send("task.screen", json!({ "run": ended["id"] }), &[]);
    let (response, screen) = client.reply(id, "task.screen 的回答");
    assert_eq!(response.error, None);
    assert!(String::from_utf8_lossy(&screen).contains("kuai-task-hello"));
}

#[test]
fn 定时任务_有人接着看时程序结束_也存下画面() {
    let mut home = Home::new();
    home.env = vec![("FR_KUAID_TASK_TICK".into(), "300".into())];
    let exe = home.install("1.0.0-tasks4");
    let repo = home.dir.join("code").join("app");
    make_repo(&repo);
    let mut client = home.connect(&exe);
    client.hello();
    client.call(
        "task.apply",
        echo_task(&repo, json!({ "schedule": { "kind": "manual" } })),
    );
    let run = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(run["outcome"], "started", "{run}");
    let term = run["term"].as_str().unwrap().to_string();
    // 正经接上（不是只看），等提示词打出来再退出 shell：有人看到了结束，会话立刻从登记表里拿掉
    let stream = client.send(
        "term.attach",
        json!({ "term": term, "cols": 120, "rows": 36 }),
        &[],
    );
    client.output_until(stream, "kuai-task-hello");
    client.line(&term, "exit");
    client.exit_of(stream);
    wait_until("会话从登记表里拿掉", || {
        !client.terms().iter().any(|t| t.term == term)
    });

    let mut ended = Value::Null;
    wait_until("运行记成结束", || {
        ended = client.call("task.get", json!({}))["runs"][0].clone();
        ended["ended"].is_u64()
    });
    assert_eq!(ended["screen"], true, "{ended}");
    let id = client.send("task.screen", json!({ "run": ended["id"] }), &[]);
    let (response, screen) = client.reply(id, "task.screen 的回答");
    assert_eq!(response.error, None);
    assert!(String::from_utf8_lossy(&screen).contains("kuai-task-hello"));
}

#[test]
fn 定时任务_转为普通会话以后不算进保留会话_结束时不存画面() {
    let mut home = Home::new();
    home.env = vec![("FR_KUAID_TASK_TICK".into(), "300".into())];
    let exe = home.install("1.0.0-tasks5");
    let repo = home.dir.join("code").join("app");
    make_repo(&repo);
    let mut client = home.connect(&exe);
    client.hello();
    // 只保留一次的会话；上一次还在运行也照样运行
    client.call(
        "task.apply",
        echo_task(
            &repo,
            json!({ "schedule": { "kind": "manual" }, "keep": 1, "overlap": "run" }),
        ),
    );
    let run_of = |file: &Value, id: &Value| -> Value {
        (file["runs"].as_array().unwrap().iter())
            .find(|run| run["id"] == *id)
            .cloned()
            .unwrap()
    };
    let first = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(first["outcome"], "started", "{first}");
    let first_term = first["term"].as_str().unwrap().to_string();

    // 转为普通会话：运行记成结束，会话还开着
    let file = client.call(
        "task.apply",
        json!({ "ops": [{ "op": "detach", "run": first["id"] }] }),
    );
    let detached = run_of(&file, &first["id"]);
    assert_eq!(detached["detached"], true, "{detached}");
    assert!(detached["ended"].is_u64(), "{detached}");
    assert!(client.terms().iter().any(|t| t.term == first_term));

    // 再运行两次：超出「保留会话」的是第二次的会话，转过去的不动
    let second = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(second["outcome"], "started", "{second}");
    let second_term = second["term"].as_str().unwrap().to_string();
    let third = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(third["outcome"], "started", "{third}");
    wait_until("第二次的会话结束", || {
        !client.terms().iter().any(|t| t.term == second_term)
    });
    assert!(
        client.terms().iter().any(|t| t.term == first_term),
        "转为普通会话的被结束了"
    );
    let file = client.call("task.get", json!({}));
    assert_eq!(run_of(&file, &second["id"])["screen"], true);

    // 结束转过去的会话：当成普通会话结束，不存画面
    client.call("session.close", json!({ "id": first_term }));
    wait_until("转过去的会话结束", || {
        !client.terms().iter().any(|t| t.term == first_term)
    });
    let file = client.call("task.get", json!({}));
    let run = run_of(&file, &first["id"]);
    assert_eq!(run["screen"], Value::Null, "{run}");
    assert_eq!(run["ended"], detached["ended"], "{run}");
}

#[test]
fn 定时任务_没选仓库的在任务目录里运行_不能转为普通会话() {
    let mut home = Home::new();
    home.env = vec![("FR_KUAID_TASK_TICK".into(), "300".into())];
    let exe = home.install("1.0.0-taskdir");
    let mut client = home.connect(&exe);
    client.hello();
    let task = echo_task(
        Path::new(""),
        json!({ "repo": "", "dir": "夜间-测试", "schedule": { "kind": "manual" } }),
    );
    client.call("task.apply", task);
    let run = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(run["outcome"], "started", "{run}");
    // 第一次运行时新建 `~/.kuai/tasks/夜间-测试`，终端开在里面，叫它的第 2 个终端
    let dir = home.dir.join(".kuai").join("tasks").join("夜间-测试");
    assert!(dir.is_dir(), "任务目录没建：{dir:?}");
    let term = run["term"].as_str().unwrap().to_string();
    let info = client.terms().into_iter().find(|t| t.term == term).unwrap();
    assert_eq!(PathBuf::from(&info.cwd), dir);
    assert!(info.key.ends_with("夜间-测试\u{1f}2"), "{:?}", info.key);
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
    let id = client.send(
        "task.apply",
        echo_task(Path::new(""), json!({ "repo": "", "dir": "../x" })),
        &[],
    );
    let (response, _) = client.reply(id, "任务目录名字不对的回答");
    assert!(response.error.is_some(), "{response:?}");
}

#[test]
fn 替程序信任目录_写进它自己的配置_删工作树时一起删掉() {
    let mut home = Home::new();
    // 程序的配置放在测试自己的目录里，不碰真的
    let codex = home.dir.join("codex-home");
    let claude = home.dir.join("claude-home");
    std::fs::create_dir_all(&codex).unwrap();
    std::fs::create_dir_all(&claude).unwrap();
    std::fs::write(claude.join(".claude.json"), "{\n  \"numStartups\": 1\n}").unwrap();
    home.env = vec![
        ("FR_KUAID_TASK_TICK".into(), "300".into()),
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
    assert_eq!(
        client.call("trust.get", ask("claude", false))["trusted"],
        false
    );
    assert_eq!(
        client.call("trust.grant", ask("claude", true))["trusted"],
        true
    );
    assert_eq!(
        client.call("trust.get", ask("claude", false))["trusted"],
        true
    );
    let saved: Value =
        serde_json::from_str(&std::fs::read_to_string(claude.join(".claude.json")).unwrap())
            .unwrap();
    assert_eq!(saved["numStartups"], 1);
    let key = repo.to_string_lossy().replace('\\', "/");
    assert_eq!(
        saved["projects"][&key]["hasTrustDialogAccepted"], true,
        "{saved}"
    );
    // Codex：配置目录在、config.toml 还没有：看不出来，信任时新建
    assert_eq!(
        client.call("trust.get", ask("codex", false))["trusted"],
        Value::Null
    );
    assert_eq!(
        client.call("trust.grant", ask("codex", true))["trusted"],
        true
    );
    let toml = std::fs::read_to_string(codex.join("config.toml")).unwrap();
    assert!(toml.contains("trust_level = \"trusted\""), "{toml}");
    // OpenCode 不问
    assert_eq!(
        client.call("trust.grant", ask("opencode", true))["trusted"],
        Value::Null
    );

    // 运行时：新建的工作树先信任，删工作树时那条一起删掉（命令只是打出提示词，不真的运行程序）。
    // Claude Code 在工作树里不看主仓库，要写一条
    let task = |style: &str| {
        echo_task(
            &repo,
            json!({
                "worktree": "head",
                "trust": true,
                "schedule": { "kind": "manual" },
                "preset": { "name": style, "command": style },
            }),
        )
    };
    client.call("task.apply", task("claude"));
    let run = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(run["outcome"], "started", "{run}");
    assert_eq!(run["trusted"], true, "{run}");
    let worktree = run["worktree"].as_str().unwrap().to_string();
    let entry = worktree.replace('\\', "/");
    let projects = || -> Value {
        let text = std::fs::read_to_string(claude.join(".claude.json")).unwrap();
        serde_json::from_str::<Value>(&text).unwrap()["projects"].clone()
    };
    assert_eq!(projects()[&entry]["hasTrustDialogAccepted"], true);
    client.call("session.close", json!({ "id": run["term"] }));
    wait_until("工作树删掉、信任记录一起删掉", || {
        !Path::new(&worktree).exists() && projects().get(&entry).is_none()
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

/// 真的 Claude Code、Codex、Antigravity CLI：没信任的目录里启动会问，替它信任以后不再问（新目录、
/// git 工作树各一个）。要这台电脑上装着、登录过这几个程序；只启动、不发消息。会改真的配置
/// （`~/.claude.json` 这些），写进去的是临时目录下 `kuai-real-` 开头的几条，测完由人删掉。
/// `cargo test -p kuaid --test windows -- --ignored --nocapture 真程序`
#[test]
#[ignore]
fn 真程序_替它信任以后不再问() {
    let home = Home::new();
    let exe = home.install("1.0.0-real-trust");
    let mut client = home.connect(&exe);
    client.hello();
    // 放在系统的临时目录下：不在哪个 git 仓库里（`target` 在 Kuai 的仓库里）
    let base = std::env::temp_dir().join(format!("kuai-real-{}", std::process::id()));
    let repo = base.join("repo");
    make_repo(&repo);
    let worktree = base.join("repo.worktrees").join("wt");
    let added = Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["worktree", "add", "-q", "-b", "wt"])
        .arg(&worktree)
        .output()
        .unwrap();
    assert!(added.status.success());
    let mut report = Vec::new();
    for (style, command) in [
        ("claude", "claude"),
        ("codex", "codex --no-alt-screen"),
        ("antigravity", "agy"),
    ] {
        let plain = base.join(format!("plain-{style}"));
        std::fs::create_dir_all(&plain).unwrap();
        for (what, dir) in [("新目录", &plain), ("工作树", &worktree)] {
            let ask = |grant: bool| json!({ "command": command, "repo": dir, "grant": grant });
            let before = client.call("trust.get", ask(false))["trusted"].clone();
            let asked_before = screen_after(&mut client, dir, command);
            let granted = client.call("trust.grant", ask(true))["trusted"].clone();
            let asked_after = screen_after(&mut client, dir, command);
            let line = format!(
                "{style} {what}：信任前 {before}，{}；信任后 {granted}，{}",
                verdict(&asked_before),
                verdict(&asked_after)
            );
            eprintln!(
                "{line}\n----- 信任前 -----\n{}\n----- 信任后 -----\n{}\n-----",
                asked_before.trim_end(),
                asked_after.trim_end()
            );
            report.push((line, asks(&asked_before), asks(&asked_after)));
        }
        let _ = std::fs::remove_dir_all(&plain);
    }
    let _ = std::fs::remove_dir_all(&base);
    for (line, ..) in &report {
        eprintln!("{line}");
    }
    // Codex 不在 git 仓库里的目录不问
    assert!(
        report
            .iter()
            .all(|(line, before, _)| *before || line.starts_with("codex 新目录")),
        "没信任时没有问"
    );
    assert!(report.iter().all(|(.., after)| !after), "信任以后还在问");
}

/// 真的 OpenCode、Antigravity CLI：在终端里说一句话，归档时认出它们的会话号，用「继续」的命令
/// （`opencode --session`、`agy --conversation`）接得上这次的对话。要这台电脑上装着、登录过；会花一点
/// 额度，在临时目录下 `kuai-real-resume-` 开头的仓库里留下会话（还有对它的信任、输入记录），测完由人
/// 删掉（打出了会话号）。
/// `cargo test -p kuaid --test windows -- --ignored --nocapture 真程序_归档`
#[test]
#[ignore]
fn 真程序_归档认出_opencode_agy_的会话号_继续接得上() {
    let home = Home::new();
    let exe = home.install("1.0.0-real-resume");
    let mut client = home.connect(&exe);
    client.hello();
    let base = std::env::temp_dir().join(format!("kuai-real-resume-{}", std::process::id()));
    let mut failed = Vec::new();
    for (program, resume) in [("agy", "--conversation"), ("opencode", "--session")] {
        let repo = base.join(program);
        make_repo(&repo);
        if program == "agy" {
            let ask = json!({ "command": "agy", "repo": repo, "grant": true });
            client.call("trust.grant", ask);
        }
        let token = format!("kuai-resume-{program}-{}", std::process::id());
        let key = format!("{}\u{1f}9", repo.display());
        let (stream, opened) = client.open(&key, &repo);
        client.line(&opened.term, program);
        std::thread::sleep(Duration::from_secs(12));
        let text = format!("{token}. Reply with OK only.");
        client.send(
            "term.input",
            json!({ "term": opened.term }),
            text.as_bytes(),
        );
        std::thread::sleep(Duration::from_secs(1));
        client.send("term.input", json!({ "term": opened.term }), b"\r");
        // 等它回答完，归档那边看过几次（每 10 秒一次）
        std::thread::sleep(Duration::from_secs(45));
        client.send("cancel", json!({ "id": stream }), &[]);
        let saved: Archived =
            serde_json::from_value(client.call("session.archive", json!({ "id": opened.term })))
                .unwrap();
        eprintln!(
            "{program}：程序 {:?}，会话号 {:?}",
            saved.program, saved.resume
        );
        let Some(id) = saved.resume.clone() else {
            failed.push(format!("{program} 没认出会话号"));
            continue;
        };
        // 「继续」：新开终端用会话号接上，屏幕上有刚才那句话
        let key = format!("{}\u{1f}8", repo.display());
        let (stream, opened) = client.open(&key, &repo);
        client.line(&opened.term, &format!("{program} {resume} {id}"));
        std::thread::sleep(Duration::from_secs(15));
        client.send("cancel", json!({ "id": stream }), &[]);
        let (again, opened_again) = client.open(&key, &repo);
        let screen = strip_escapes(&client.restored(again, &opened_again));
        client.send("cancel", json!({ "id": again }), &[]);
        client.call("session.close", json!({ "id": opened.term }));
        eprintln!(
            "----- {program} 继续以后 -----\n{}\n-----",
            screen.trim_end()
        );
        if !screen.contains(&token) {
            failed.push(format!("{program} 继续以后没看到刚才的对话"));
        }
    }
    let _ = std::fs::remove_dir_all(&base);
    assert!(failed.is_empty(), "{failed:?}");
}

/// 在 `dir` 里开个终端运行 `command`，等 12 秒，返回那时屏幕上的字。
fn screen_after(client: &mut Client, dir: &Path, command: &str) -> String {
    let key = format!("{}\u{1f}9", dir.display());
    let (stream, opened) = client.open(&key, dir);
    client.line(&opened.term, command);
    std::thread::sleep(Duration::from_secs(12));
    client.send("cancel", json!({ "id": stream }), &[]);
    let (again, opened_again) = client.open(&key, dir);
    let screen = client.restored(again, &opened_again);
    client.send("cancel", json!({ "id": again }), &[]);
    client.call("session.close", json!({ "id": opened.term }));
    strip_escapes(&screen)
}

/// 屏幕上是不是程序问信任的那一页（三家的原话）。
fn asks(screen: &str) -> bool {
    let screen = screen.to_lowercase();
    [
        "quick safety check",
        "do you trust",
        "trust this folder",
        "trust the contents",
    ]
    .iter()
    .any(|words| screen.contains(words))
}

fn verdict(screen: &str) -> &'static str {
    match asks(screen) {
        true => "问了",
        false => "没问",
    }
}

/// 去掉控制序列，只留字。
fn strip_escapes(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    for c in chars.by_ref() {
                        if c == '\u{7}' {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\r' => {}
            c => out.push(c),
        }
    }
    out
}

#[test]
fn 开机时启动_写进启动项_启动项拉起常驻进程() {
    let mut home = Home::new();
    // 不往真的启动项里写
    let key = format!(r"Software\KuaiTest-kuaid-boot-{}", std::process::id());
    home.env = vec![("FR_KUAID_AUTOSTART_KEY".into(), key.clone())];
    let exe = home.install("1.0.0-boot");
    let mut client = home.connect(&exe);
    client.hello();
    let status = client.call("daemon.status", json!({}));
    assert_eq!(status["autostart"], false, "{status}");
    assert_eq!(status["tasks"], 0);
    assert!(status["pid"].as_u64().unwrap() > 0);
    assert!(status["clock"]["now"]["year"].as_u64().unwrap() >= 2026);

    let status = client.call("autostart.set", json!({ "enabled": true }));
    assert_eq!(status["autostart"], true, "{status}");
    // 启动项里写的是这一版的程序、--boot，测试实例还带着自己的主目录
    let out = Command::new("reg")
        .args(["query", &format!(r"HKCU\{key}")])
        .output()
        .unwrap();
    let listed = String::from_utf8_lossy(&out.stdout);
    assert!(listed.contains("1.0.0-boot"), "{listed}");
    assert!(listed.contains("--boot --home"), "{listed}");

    // 常驻进程停了；照着启动项运行（不带测试的环境变量，主目录在参数里）：拉起来了
    let (ok, text) = home.run(&exe, &["--stop"]);
    assert!(ok, "{text}");
    client.wait_closed();
    wait_until("常驻进程退出", || !home.run(&exe, &["status"]).0);
    let out = home
        .command(&exe)
        .env_remove("FR_KUAID_HOME")
        .args(["--boot", "--home"])
        .arg(&home.dir)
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
    let status = client.call("autostart.set", json!({ "enabled": false }));
    assert_eq!(status["autostart"], false);
    for path in [key.clone(), format!("{key}-approved")] {
        let _ = Command::new("reg")
            .args(["delete", &format!(r"HKCU\{path}"), "/f"])
            .output();
    }
}

// ---- 主机的代理 ----

/// 一个空着的端口（这时没人监听）：当还没起来的代理。
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// 开一个终端，新开时由 kuaid 输入 `command`（从叫 `name` 的预设开的）。返回流的编号和终端的编号。
fn open_running(
    client: &mut Client,
    key: &str,
    cwd: &Path,
    command: &str,
    name: &str,
) -> (u64, String) {
    let launch = json!({ "launch": { "command": command, "prompt": "paste" } });
    let start = json!({ "name": name, "command": command });
    let id = client.send(
        "term.open",
        json!({
            "key": key, "cwd": cwd, "cols": 220, "rows": 30, "shell": shell(),
            "launch": launch, "start": start,
        }),
        &[],
    );
    let (response, _) = client.take("term.open 的回答", |r| r.id == id && r.ask.is_none());
    assert_eq!(response.error, None, "开不了终端");
    let opened: TermOpened = serde_json::from_value(response.result.unwrap()).unwrap();
    (id, opened.term)
}

/// 终端画面上的字。
fn screen_of(client: &mut Client, term: &str) -> String {
    let capture = client.call("term.capture", json!({ "term": term }));
    capture["text"].as_str().unwrap().to_string()
}

/// 会话列表里这个终端在等代理没有。
fn proxy_wait(client: &mut Client, term: &str) -> Option<fr_core::proxy::Wait> {
    let info = client.terms().into_iter().find(|info| info.term == term);
    info.and_then(|info| info.wait)
}

/// 画面上命令输出的那几行（`PROXY=` 开头的；输入的那一行以提示符开头，不算）。
fn proxy_lines(screen: &str) -> Vec<String> {
    (screen.lines())
        .filter(|line| line.starts_with("PROXY=http"))
        .map(str::to_string)
        .collect()
}

#[test]
fn 代理没就绪时_命令等它就绪再输入一次_取消和敲了键的不输入() {
    let home = Home::new();
    let exe = home.install("1.0.0-proxy");
    let mut client = home.connect(&exe);
    client.hello();
    let addr = format!("127.0.0.1:{}", free_port());
    // 省掉 http://、末尾带 / 的存成规整的写法
    let ops = json!({ "ops": [{ "op": "set_proxy", "proxy": format!("{addr}/") }] });
    assert_eq!(
        client.call("state.apply", ops)["proxy"],
        format!("http://{addr}")
    );
    let status = client.call("daemon.status", json!({}));
    assert_eq!(status["proxy"]["ready"], false, "{status}");
    assert_eq!(status["proxy"]["url"], format!("http://{addr}"));

    let command = r#"Write-Output "PROXY=$env:HTTPS_PROXY|$env:HTTP_PROXY|NO=$env:NO_PROXY""#;
    let (stream, term) = open_running(&mut client, r"C:\Repo", &home.dir, command, "测试程序");
    client.output_until(stream, "PS ");
    let mut wait = None;
    wait_until("列表里写着在等代理", || {
        wait = proxy_wait(&mut client, &term);
        wait.is_some()
    });
    let wait = wait.unwrap();
    assert_eq!(wait.proxy, addr);
    assert_eq!(wait.run, "测试程序");
    let status = client.call("daemon.status", json!({}));
    assert_eq!(status["proxy"]["waiting"], 1, "{status}");
    std::thread::sleep(Duration::from_secs(2));
    let text = screen_of(&mut client, &term);
    assert!(!text.contains("PROXY="), "代理没就绪就输入了：{text}");

    // 代理起来了：输入一次，程序的环境里有代理，本机地址不走代理
    let listener = std::net::TcpListener::bind(&addr).unwrap();
    wait_until("代理就绪后输入的命令的输出", || {
        !proxy_lines(&screen_of(&mut client, &term)).is_empty()
    });
    assert_eq!(proxy_wait(&mut client, &term), None);
    std::thread::sleep(Duration::from_secs(3));
    let text = screen_of(&mut client, &term);
    let lines = proxy_lines(&text);
    assert_eq!(lines.len(), 1, "只输入一次：{text}");
    assert!(
        lines[0].starts_with(&format!("PROXY=http://{addr}|http://{addr}|NO=")),
        "{text}"
    );
    assert!(lines[0].contains("127.0.0.1,::1"), "{text}");
    let status = client.call("daemon.status", json!({}));
    assert_eq!(status["proxy"]["ready"], true, "{status}");
    assert_eq!(status["proxy"]["waiting"], 0, "{status}");
    client.send("cancel", json!({ "id": stream }), &[]);
    drop(listener);
    wait_until("代理停了", || {
        client.call("daemon.status", json!({}))["proxy"]["ready"] == false
    });

    // 点了取消：不再输入，之后代理起来了也不输入，不再记开它的预设；没在等的再取消报错
    let (second, term2) = open_running(&mut client, r"C:\Repo2", &home.dir, command, "测试程序");
    client.output_until(second, "PS ");
    wait_until("第二个在等代理", || {
        proxy_wait(&mut client, &term2).is_some()
    });
    let start_of = |client: &mut Client| {
        let info = client.terms().into_iter().find(|info| info.term == term2);
        info.and_then(|info| info.start)
    };
    assert_eq!(start_of(&mut client).unwrap().name, "测试程序");
    client.call("session.cancel_launch", json!({ "id": term2 }));
    wait_until("取消以后不再等", || {
        proxy_wait(&mut client, &term2).is_none()
    });
    assert_eq!(start_of(&mut client), None, "取消以后还记着开它的预设");
    let id = client.send("session.cancel_launch", json!({ "id": term2 }), &[]);
    let (response, _) = client.reply(id, "再取消一次的回答");
    assert!(response.error.is_some(), "没在等的取消应当报错");

    // 等的时候敲了键：不再替他输入
    let (third, term3) = open_running(&mut client, r"C:\Repo3", &home.dir, command, "测试程序");
    client.output_until(third, "PS ");
    wait_until("第三个在等代理", || {
        proxy_wait(&mut client, &term3).is_some()
    });
    client.line(&term3, "echo typed-$(1+1)");
    client.output_until(third, "typed-2");
    wait_until("敲了键以后不再等", || {
        proxy_wait(&mut client, &term3).is_none()
    });

    let listener = std::net::TcpListener::bind(&addr).unwrap();
    std::thread::sleep(Duration::from_secs(3));
    for term in [&term2, &term3] {
        let text = screen_of(&mut client, term);
        assert!(proxy_lines(&text).is_empty(), "不该输入：{text}");
    }
    drop(listener);

    // 清掉：不再报代理的状态
    let ops = json!({ "ops": [{ "op": "set_proxy", "proxy": "" }] });
    assert!(client.call("state.apply", ops)["proxy"].is_null());
    assert!(client.call("daemon.status", json!({}))["proxy"].is_null());
}

#[test]
fn 设了代理_勾了_opencode_以_standalone_启动_输入时加上() {
    let home = Home::new();
    let exe = home.install("1.0.0-proxy-opencode");
    let mut client = home.connect(&exe);
    client.hello();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let ops = json!({ "ops": [
        { "op": "set_proxy", "proxy": addr },
        { "op": "set_opencode_standalone", "on": true },
    ] });
    assert_eq!(client.call("state.apply", ops)["opencode_standalone"], true);
    // 假的 opencode：shell 里的同名函数，打出输入的那一行（不运行真的）
    let open = |client: &mut Client, key: &str| {
        let mut shell = shell();
        shell[5] = json!(
            "Set-PSReadLineOption -HistorySaveStyle SaveNothing; function opencode { Write-Output ('OPENCODE-LINE=' + $MyInvocation.Line) }"
        );
        let launch =
            json!({ "launch": { "command": "opencode", "prompt": "paste" }, "name": "OpenCode" });
        let id = client.send(
            "term.open",
            json!({ "key": key, "cwd": home.dir, "cols": 160, "rows": 30, "shell": shell, "launch": launch }),
            &[],
        );
        let (response, _) = client.take("term.open 的回答", |r| r.id == id && r.ask.is_none());
        assert_eq!(response.error, None, "开不了终端");
        let opened: TermOpened = serde_json::from_value(response.result.unwrap()).unwrap();
        (id, opened.term)
    };
    let ran = |client: &mut Client, term: &str| {
        let screen = screen_of(client, term);
        (screen.lines()).find_map(|line| {
            line.trim_end()
                .strip_prefix("OPENCODE-LINE=")
                .map(str::to_string)
        })
    };
    let (stream, term) = open(&mut client, r"C:\Repo");
    let mut line = None;
    wait_until("运行了 opencode", || {
        line = ran(&mut client, &term);
        line.is_some()
    });
    assert_eq!(line.as_deref(), Some("opencode --standalone"));
    client.send("cancel", json!({ "id": stream }), &[]);

    // 取消勾选：原样输入
    let ops = json!({ "ops": [{ "op": "set_opencode_standalone", "on": false }] });
    assert!(client.call("state.apply", ops)["opencode_standalone"].is_null());
    let (stream, term) = open(&mut client, r"C:\Repo2");
    wait_until("又运行了 opencode", || {
        line = ran(&mut client, &term);
        line.is_some()
    });
    assert_eq!(line.as_deref(), Some("opencode"));
    client.send("cancel", json!({ "id": stream }), &[]);
    drop(listener);
}

#[test]
fn 定时任务_代理没就绪时先等_取消记成跳过_等不到记成失败() {
    let mut home = Home::new();
    // 后台的最多等 4 秒（平时 10 分钟）
    home.env = vec![("FR_KUAID_PROXY_WAIT".into(), "4000".into())];
    let exe = home.install("1.0.0-proxy-task");
    let repo = home.dir.join("code").join("app");
    make_repo(&repo);
    let mut client = home.connect(&exe);
    client.hello();
    let addr = format!("127.0.0.1:{}", free_port());
    let ops = json!({ "ops": [{ "op": "set_proxy", "proxy": addr }] });
    client.call("state.apply", ops);
    client.call("task.apply", echo_task(&repo, json!({})));
    let newest = |client: &mut Client| client.call("task.get", json!({}))["runs"][0].clone();

    // 立即运行：马上回「在等代理」，运行记录最前面是它
    let run = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(run["outcome"], "waiting", "{run}");
    assert_eq!(run["wait"]["proxy"], addr);
    let mut waiting = Value::Null;
    wait_until("运行记录里有在等代理的", || {
        waiting = newest(&mut client);
        waiting["outcome"] == "waiting"
    });
    assert!(waiting["term"].is_null());
    // 取消：记成跳过，没开终端
    let id = waiting["id"].as_str().unwrap().to_string();
    client.call("task.cancel", json!({ "run": id }));
    let mut run = Value::Null;
    wait_until("取消的记成跳过", || {
        run = newest(&mut client);
        run["outcome"] == "skipped"
    });
    assert_eq!(run["reason"], "已取消等待代理");
    assert!(run["term"].is_null());

    // 等不到：记成启动失败，写着哪个代理
    client.call("task.run", json!({ "id": "t1" }));
    wait_until("等不到的记成启动失败", || {
        run = newest(&mut client);
        run["outcome"] == "failed"
    });
    assert!(run["reason"].as_str().unwrap().contains(&addr), "{run}");
    assert!(run["term"].is_null());

    // 代理就绪：照常开终端运行
    let listener = std::net::TcpListener::bind(&addr).unwrap();
    wait_until("代理就绪", || {
        client.call("daemon.status", json!({}))["proxy"]["ready"] == true
    });
    let started = client.call("task.run", json!({ "id": "t1" }));
    assert_eq!(started["outcome"], "started", "{started}");
    assert!(started["term"].is_string(), "{started}");
    drop(listener);
}

/// 命令行的 `repo status`、`repo pull`、`repo fetch`：不给仓库是列表里的全部；拉取只快进，分叉的
/// 列出来不算失败；不存在的仓库报错。
#[test]
fn 命令行_仓库状态_获取_拉取() {
    let home = Home::new();
    let exe = home.install("1.0.0-cli-repo");
    let run = |args: &[&str]| cli(&home, &exe, args);
    let ok = |args: &[&str]| ok(&home, &exe, args);
    let git = |dir: &Path, args: &[&str]| {
        fr_core::git::run(dir, args).unwrap();
    };
    let commit = |dir: &Path, file: &str, text: &str| {
        std::fs::write(dir.join(file), text).unwrap();
        git(dir, &["add", "-A"]);
        git(
            dir,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@e",
                "commit",
                "-q",
                "-m",
                text,
            ],
        );
    };
    let origin = home.dir.join("origin.git");
    std::fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "-q", "--bare", "-b", "main"]);
    let seed = home.dir.join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    git(&seed, &["init", "-q", "-b", "main"]);
    commit(&seed, "a.txt", "1");
    git(
        &seed,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git(&seed, &["push", "-q", "-u", "origin", "main"]);
    for name in ["behind", "diverged"] {
        git(&home.dir, &["clone", "-q", origin.to_str().unwrap(), name]);
    }
    let (behind, diverged) = (home.dir.join("behind"), home.dir.join("diverged"));
    commit(&seed, "a.txt", "2");
    git(&seed, &["push", "-q", "origin", "main"]);
    commit(&diverged, "b.txt", "local");
    ok(&[
        "repo",
        "add",
        behind.to_str().unwrap(),
        diverged.to_str().unwrap(),
    ]);

    let status: Value = serde_json::from_str(&ok(&["repo", "status", "--json"])).unwrap();
    let items = status["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{status}");
    assert_eq!(items[0]["head"]["branch"], "main");
    assert_eq!(items[1]["head"]["ahead"], 1);
    let table = ok(&["repo", "status", "diverged"]);
    assert!(
        table.contains("diverged") && table.contains("origin/main ↑1"),
        "{table}"
    );

    let pulled = ok(&["repo", "pull"]);
    assert!(pulled.contains("behind  已快进 1 个提交"), "{pulled}");
    assert!(pulled.contains("diverged  与上游分叉"), "{pulled}");
    assert_eq!(std::fs::read_to_string(behind.join("a.txt")).unwrap(), "2");

    let fetched: Value =
        serde_json::from_str(&ok(&["repo", "fetch", "diverged", "--prune", "--json"])).unwrap();
    assert_eq!(fetched["items"][0]["outcome"], "fetched", "{fetched}");
    assert_eq!(fetched["done"], true);

    let (code, _, err) = run(&["repo", "pull", r"C:\no\such\dir"]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("未找到仓库"), "{err}");

    // 全都跳过（分叉的不能快进）：一个都没拉取，退出码 1
    let (code, out, err) = run(&["repo", "pull", "diverged"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(out.contains("diverged  与上游分叉"), "{out}");
    assert!(err.contains("未拉取"), "{err}");
    // 读不了的仓库：照样列出来，退出码 1
    std::fs::remove_dir_all(behind.join(".git")).unwrap();
    let (code, out, err) = run(&["repo", "status"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(out.contains("diverged"), "{out}");
    assert!(err.contains("读取失败"), "{err}");
}

/// 假的 Claude Code（C# 写的 `claude.exe`：进程名就是 claude，kuaid 认得出）：在 `CLAUDE_CONFIG_DIR`
/// 的 `sessions/<进程号>.json` 登记会话号（`--resume` 给的照用），参数记进 `args.log`；每读一行记进
/// `got.log`，干一阵活（`esc to interrupt`），回 14 行，再停在输入上，底下写着 `auto mode on`。
/// 有 `fail-resume` 文件时 `--resume` 报接不上、退出。
const FAKE_CLAUDE: &str = r#"
using System;
using System.Diagnostics;
using System.IO;
using System.Text;
using System.Threading;

class FakeClaude {
    static void Main(string[] args) {
        Console.OutputEncoding = new UTF8Encoding(false);
        string dir = Environment.GetEnvironmentVariable("CLAUDE_CONFIG_DIR");
        string id = null;
        for (int i = 0; i + 1 < args.Length; i++) {
            if (args[i] == "--resume") id = args[i + 1];
        }
        File.AppendAllText(Path.Combine(dir, "args.log"), string.Join(" ", args) + "\n");
        if (id != null && File.Exists(Path.Combine(dir, "fail-resume"))) {
            Console.WriteLine("No conversation found with session ID: " + id);
            Environment.Exit(1);
        }
        bool resumed = id != null;
        if (id == null) id = Guid.NewGuid().ToString();
        int pid = Process.GetCurrentProcess().Id;
        string sessions = Path.Combine(dir, "sessions");
        Directory.CreateDirectory(sessions);
        string reg = Path.Combine(sessions, pid + ".json");
        string cwd = Directory.GetCurrentDirectory().Replace("\\", "\\\\");
        File.WriteAllText(reg, "{\"pid\":" + pid + ",\"sessionId\":\"" + id + "\",\"cwd\":\"" + cwd + "\",\"status\":\"idle\"}");
        Console.WriteLine((resumed ? "fake-claude resumed " : "fake-claude new ") + id);
        // 对话记录和真的一样，收到第一条消息才写
        string project = Path.Combine(dir, "projects", Sanitize(Directory.GetCurrentDirectory()));
        Prompt();
        string line;
        while ((line = Console.ReadLine()) != null) {
            if (line == "/exit") break;
            Directory.CreateDirectory(project);
            File.AppendAllText(Path.Combine(project, id + ".jsonl"), "{\"type\":\"user\"}\n");
            File.AppendAllText(Path.Combine(dir, "got.log"), id + ": " + line + "\n");
            Console.WriteLine("* esc to interrupt");
            Thread.Sleep(1500);
            for (int k = 0; k < 14; k++) Console.WriteLine("reply " + k + " to: " + line);
            Prompt();
        }
        File.Delete(reg);
    }

    // 和真的一样：横线框着的输入框，下面一行状态行（恢复时只认这里写的模式）；光标停在最后的「> 」后面
    static void Prompt() {
        Console.WriteLine("────────────────");
        Console.WriteLine("> ");
        Console.WriteLine("────────────────");
        Console.WriteLine("  auto mode on (shift+tab to cycle)");
        Console.Write("> ");
    }

    static string Sanitize(string path) {
        var name = new StringBuilder();
        foreach (char c in path) name.Append(c < 128 && char.IsLetterOrDigit(c) ? c : '-');
        return name.ToString();
    }
}
"#;

/// 编出 [`FAKE_CLAUDE`]：`<主目录>/bin/claude.exe`。这台电脑没有 .NET Framework 的 csc 是 None。
fn fake_claude(home: &Home) -> Option<PathBuf> {
    let csc = Path::new(r"C:\Windows\Microsoft.NET\Framework64\v4.0.30319\csc.exe");
    if !csc.is_file() {
        return None;
    }
    let bin = home.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let source = bin.join("claude.cs");
    std::fs::write(&source, FAKE_CLAUDE).unwrap();
    let exe = bin.join("claude.exe");
    let out = Command::new(csc)
        .arg("/nologo")
        .arg(format!("/out:{}", exe.display()))
        .arg(&source)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    Some(exe)
}

/// 等 `term` 的列表项满足 `check`，返回那一项。
fn term_until(
    client: &mut Client,
    term: &str,
    what: &str,
    check: impl Fn(&TermInfo) -> bool,
) -> TermInfo {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let found = client.terms().into_iter().find(|info| info.term == term);
        if let Some(info) = found.filter(|info| check(info)) {
            return info;
        }
        assert!(Instant::now() < deadline, "等不到：{what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
fn 终端休眠_闲置结束程序_输入即恢复_接不上留着重试_不自动休眠_重启后还在() {
    let mut home = Home::new();
    let claude_dir = home.dir.join("claude");
    std::fs::create_dir_all(&claude_dir).unwrap();
    // 测试里设置的一分钟算一秒；假程序的登记放在自己的目录里
    home.env = vec![
        ("FR_KUAID_SLEEP_FAST".into(), "1".into()),
        (
            "CLAUDE_CONFIG_DIR".into(),
            claude_dir.to_string_lossy().into_owned(),
        ),
    ];
    let Some(claude) = fake_claude(&home) else {
        eprintln!("没有 csc.exe，跳过");
        return;
    };
    let read = |name: &str| std::fs::read_to_string(claude_dir.join(name)).unwrap_or_default();
    let exe = home.install("1.0.0-sleep");
    let repo = home.dir.join("code");
    std::fs::create_dir_all(&repo).unwrap();
    let mut client = home.connect(&exe);
    client.hello();
    client.call(
        "state.apply",
        json!({ "ops": [{ "op": "set_sleep", "on": true, "after": 1 }] }),
    );
    let command = claude.to_string_lossy().into_owned();
    let stream = client.send(
        "term.open",
        json!({
            "key": repo, "cwd": repo, "cols": 160, "rows": 40, "shell": shell(),
            "launch": { "launch": { "command": command, "prompt": "paste" }, "prompt": "" },
            "start": { "name": "Fake", "command": command, "icon": "claude-code" },
        }),
        &[],
    );
    let (response, _) = client.take("term.open 的回答", |r| r.id == stream && r.ask.is_none());
    assert_eq!(response.error, None);
    let term = serde_json::from_value::<TermOpened>(response.result.unwrap())
        .unwrap()
        .term;
    let seen = client.output_until(stream, "fake-claude new ");
    let tail = client.output_until(stream, "> ");
    let all = seen + &tail;
    let at = all.find("fake-claude new ").unwrap() + "fake-claude new ".len();
    let session: String = all[at..].chars().take(36).collect();
    // 还没发过消息：没有对话记录，接不上，走开也不休眠（多等一轮认会话号）
    client.send("cancel", json!({ "id": stream }), &[]);
    std::thread::sleep(Duration::from_secs(14));
    let info = client.terms().into_iter().find(|t| t.term == term).unwrap();
    assert!(info.slept.is_none(), "没发过消息的不休眠");
    let stream = client.send(
        "term.attach",
        json!({ "term": term, "cols": 160, "rows": 40 }),
        &[],
    );
    let (response, _) = client.take("term.attach 的回答", |r| {
        r.id == stream && r.ask.is_none()
    });
    let attached: TermOpened = serde_json::from_value(response.result.unwrap()).unwrap();
    client.restored(stream, &attached);
    client.line(&term, "hello");
    client.output_until(stream, "reply 13 to: hello");

    // 开着的不休眠：多等一轮认会话号（10 秒一次）还醒着
    std::thread::sleep(Duration::from_secs(12));
    let info = client.terms().into_iter().find(|t| t.term == term).unwrap();
    assert!(info.slept.is_none(), "开着的不休眠");
    // 走开：闲置够了就休眠，画面、程序图标留着，释放了多少写着
    client.send("cancel", json!({ "id": stream }), &[]);
    let slept = term_until(&mut client, &term, "休眠", |info| info.slept.is_some());
    assert!(slept.alive, "照旧算活着：旧客户端当它是闲着的终端");
    assert_eq!(slept.programs.as_deref(), Some(&["claude".to_string()][..]));
    let note = slept.slept.unwrap();
    assert!(note.freed.is_some_and(|bytes| bytes > 0), "{note:?}");
    let registered: Vec<String> = std::fs::read_dir(claude_dir.join("sessions"))
        .unwrap()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            name.strip_suffix(".json").map(str::to_string)
        })
        .collect();
    assert!(
        registered.iter().all(|pid| !process_exists(pid)),
        "程序结束了：{registered:?}"
    );
    let log = home.log();
    assert!(
        log.contains(&format!(
            "Suspended terminal {term} after 1 min of inactivity"
        )),
        "{log}"
    );

    // 接上看：存下的画面
    let watch = client.send(
        "term.attach",
        json!({ "term": term, "cols": 160, "rows": 40, "watch": true }),
        &[],
    );
    let (response, _) = client.take("term.attach 的回答", |r| {
        r.id == watch && r.ask.is_none()
    });
    let attached: TermOpened = serde_json::from_value(response.result.unwrap()).unwrap();
    let restored = client.restored(watch, &attached);
    assert!(restored.contains("reply 13 to: hello"), "{restored}");

    // 打字：恢复，接回原来的会话（带上原来的权限模式），就绪后交出去
    client.line(&term, "again");
    wait_until("恢复后交出去的字", || {
        read("got.log").contains(&format!("{session}: again"))
    });
    let args = read("args.log");
    let last = args.lines().last().unwrap_or_default();
    assert!(last.contains(&format!("--resume {session}")), "{args}");
    assert!(last.contains("--permission-mode auto"), "{args}");
    let woke = term_until(&mut client, &term, "换上恢复的", |info| {
        info.slept.is_none()
    });
    assert_eq!(woke.programs.as_deref(), Some(&["claude".to_string()][..]));
    client.output_until(watch, "reply 13 to: again");

    // 标了不自动休眠：走开也不休眠；去掉以后照常
    client.send("cancel", json!({ "id": watch }), &[]);
    client.call("session.set", json!({ "id": term, "no_sleep": true }));
    std::thread::sleep(Duration::from_secs(14));
    let info = client.terms().into_iter().find(|t| t.term == term).unwrap();
    assert!(info.no_sleep && info.slept.is_none(), "{info:?}");
    client.call("session.set", json!({ "id": term, "no_sleep": false }));
    term_until(&mut client, &term, "再次休眠", |info| {
        info.slept.is_some()
    });

    // 「继续」（`term.wake`）：不带输入地恢复，接回原来的会话；没人接着，过一会儿照常休眠
    let got = read("got.log");
    client.call("term.wake", json!({ "id": term }));
    term_until(&mut client, &term, "继续后接上", |info| {
        info.slept.is_none()
    });
    let args = read("args.log");
    let last = args.lines().last().unwrap_or_default();
    assert!(last.contains(&format!("--resume {session}")), "{args}");
    assert_eq!(read("got.log"), got, "不带输入");
    term_until(&mut client, &term, "继续后再次休眠", |info| {
        info.slept.is_some()
    });

    // 接不上：留在休眠，写着原因，打的字留着；回车重试
    std::fs::write(claude_dir.join("fail-resume"), "").unwrap();
    client.line(&term, "x");
    let failed = term_until(&mut client, &term, "恢复失败", |info| {
        info.slept
            .as_ref()
            .is_some_and(|slept| slept.failed.is_some())
    });
    let note = failed.slept.unwrap();
    assert!(
        note.failed
            .as_deref()
            .unwrap()
            .contains("No conversation found"),
        "{note:?}"
    );
    assert_eq!((note.typed.as_str(), note.enter), ("x", true));
    std::fs::remove_file(claude_dir.join("fail-resume")).unwrap();
    client.send("term.input", json!({ "term": term }), b"\r");
    wait_until("重试后交出去的字", || {
        read("got.log").contains(&format!("{session}: x"))
    });
    term_until(&mut client, &term, "重试接上", |info| {
        info.slept.is_none()
    });

    // 常驻进程停了：跑着 AI 程序的终端按休眠存下，下次启动还在原处
    client.leave();
    let (stopped, text) = home.run(&exe, &["--stop"]);
    assert!(stopped, "{text}");
    let mut client = home.connect(&exe);
    client.hello();
    let back = term_until(&mut client, &term, "重启后读回", |info| {
        info.slept.is_some()
    });
    assert_eq!(back.slept.unwrap().reason, protocol::SleepReason::Restart);
    assert_eq!(back.label, woke.label, "名字照旧");
    client.line(&term, "after restart");
    wait_until("重启后恢复", || {
        read("got.log").contains(&format!("{session}: after restart"))
    });

    // 终端连同程序被结束（电脑重启、注销时托管进程没了）：按休眠留着，接着的客户端跟过去，不进归档
    let watch = client.send(
        "term.attach",
        json!({ "term": term, "cols": 160, "rows": 40, "watch": true }),
        &[],
    );
    client.output_until(watch, "reply 13 to: after restart");
    // 等认会话号的那一轮看到程序在跑（10 秒一次）
    std::thread::sleep(Duration::from_secs(11));
    let hosts = pty_hosts(&home);
    assert_eq!(hosts.len(), 1, "{hosts:?}");
    let killed = Command::new("taskkill")
        .args(["/F", "/PID", &hosts[0]])
        .output()
        .unwrap();
    assert!(killed.status.success());
    let kept = term_until(&mut client, &term, "被结束后按休眠留着", |info| {
        info.slept.is_some()
    });
    assert_eq!(kept.slept.unwrap().reason, protocol::SleepReason::Restart);
    assert!(
        client
            .archives()
            .iter()
            .all(|archived| archived.term != term),
        "不进归档"
    );
    client.line(&term, "after kill");
    client.output_until(watch, "reply 13 to: after kill");
}

/// 这个主目录下的常驻进程起的终端托管进程（`kuaid --pty-host`）的进程号。
fn pty_hosts(home: &Home) -> Vec<String> {
    let script = format!(
        "Get-CimInstance Win32_Process -Filter \"Name='kuaid.exe'\" | Where-Object {{ $_.CommandLine -like '*--pty-host*' -and $_.CommandLine -like '*{}*' }} | ForEach-Object {{ $_.ProcessId }}",
        home.dir.display()
    );
    let out = Command::new("powershell.exe")
        .args(["-NoLogo", "-NoProfile", "-Command", &script])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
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

/// 新程序要过几秒才认回终端里的对话。这几秒列表里没有它的话，各端会从对话换成终端再换回来。
#[test]
fn 换成新程序_连着的对话列表里一直有_订阅头一份就有内容() {
    let mut home = Home::new();
    let claude_dir = home.dir.join("claude");
    std::fs::create_dir_all(&claude_dir).unwrap();
    home.env = vec![(
        "CLAUDE_CONFIG_DIR".into(),
        claude_dir.to_string_lossy().into_owned(),
    )];
    let Some(claude) = fake_claude(&home) else {
        eprintln!("没有 csc.exe，跳过");
        return;
    };
    let old = home.install("1.0.0-aaaaaaaaaaaa");
    let new = home.install("1.0.1-bbbbbbbbbbbb");
    let repo = home.dir.join("code");
    std::fs::create_dir_all(&repo).unwrap();
    let mut client = home.connect(&old);
    client.hello();
    let stream = client.send(
        "term.open",
        json!({
            "key": repo, "cwd": repo, "cols": 160, "rows": 40, "shell": shell(),
            "launch": {
                "launch": { "command": claude.to_string_lossy(), "prompt": "paste" },
                "prompt": "",
            },
        }),
        &[],
    );
    let (response, _) = client.take("term.open 的回答", |r| r.id == stream && r.ask.is_none());
    assert_eq!(response.error, None);
    let term = serde_json::from_value::<TermOpened>(response.result.unwrap())
        .unwrap()
        .term;
    client.output_until(stream, "fake-claude new ");
    client.output_until(stream, "> ");
    client.line(&term, "hello");
    client.output_until(stream, "reply 13 to: hello");
    let listed = term_until(&mut client, &term, "连上对话", |info| {
        (info.talk.as_ref()).is_some_and(|talk| !talk.session.is_empty() && !talk.blank)
    });
    let before = listed.talk.unwrap();
    // 假程序写的记录是空壳：补一句正经的
    let records = (std::fs::read_dir(claude_dir.join("projects")).unwrap())
        .map(|dir| dir.unwrap().path())
        .map(|dir| dir.join(format!("{}.jsonl", before.session)))
        .find(|file| file.is_file())
        .expect("假程序的对话记录");
    let said = json!({
        "type": "user", "uuid": "u1", "parentUuid": null,
        "timestamp": "2026-12-19T10:00:00.000Z",
        "message": { "role": "user", "content": "hello" },
    });
    std::fs::write(&records, format!("{said}\n")).unwrap();

    // 新版本的客户端连上来，常驻进程换成新的
    let mut second = home.connect(&new);
    assert_eq!(second.hello().build, "1.0.1-bbbbbbbbbbbb");
    let watch = second.send("chat.watch", json!({ "id": term }), &[]);
    let since = Instant::now();
    while since.elapsed() < Duration::from_secs(6) {
        let terms = second.terms();
        let info = terms.iter().find(|info| info.term == term).unwrap();
        let talk = (info.talk.as_ref())
            .unwrap_or_else(|| panic!("过了 {:?} 列表里没有对话了", since.elapsed()));
        assert_eq!((talk.agent, &talk.session), (before.agent, &before.session));
        std::thread::sleep(Duration::from_millis(50));
    }
    let (first, _) = second.take("对话的整份", |r| r.id == watch && r.chunk);
    let events: Vec<fr_core::agent::Event> =
        serde_json::from_value(first.result.unwrap()["events"].clone()).unwrap();
    let [fr_core::agent::Event::Snapshot(snapshot)] = events.as_slice() else {
        panic!("先推整份：{events:?}");
    };
    assert_eq!(snapshot.items.len(), 1, "{:?}", snapshot.items);
}

#[test]
fn 插件带来的程序_终端里起它_认成对话() {
    let mut home = Home::new();
    let claude_dir = home.dir.join("claude");
    std::fs::create_dir_all(&claude_dir).unwrap();
    home.env = vec![(
        "CLAUDE_CONFIG_DIR".into(),
        claude_dir.to_string_lossy().into_owned(),
    )];
    let Some(claude) = fake_claude(&home) else {
        eprintln!("没有 csc.exe，跳过");
        return;
    };
    // 假程序换个名字：程序表里没有 pix 这一家，靠插件带来的定义认
    let pix = claude.with_file_name("pix.exe");
    std::fs::copy(&claude, &pix).unwrap();
    let exe = home.install("1.0.0-pix");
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
    ok(&home, &exe, &["plugin", "add", &source.to_string_lossy()]);
    ok(&home, &exe, &["plugin", "enable", "pix-agent", "--yes"]);

    let repo = home.dir.join("code");
    std::fs::create_dir_all(&repo).unwrap();
    let mut client = home.connect(&exe);
    client.hello();
    let command = pix.to_string_lossy().into_owned();
    let stream = client.send(
        "term.open",
        json!({
            "key": repo, "cwd": repo, "cols": 160, "rows": 40, "shell": shell(),
            "launch": { "launch": { "command": command, "prompt": "paste" }, "prompt": "" },
        }),
        &[],
    );
    let (response, _) = client.take("term.open 的回答", |r| r.id == stream && r.ask.is_none());
    assert_eq!(response.error, None);
    let term = serde_json::from_value::<TermOpened>(response.result.unwrap())
        .unwrap()
        .term;
    client.output_until(stream, "fake-claude new ");
    client.output_until(stream, "> ");
    client.line(&term, "hello");
    client.output_until(stream, "reply 13 to: hello");
    // 认出是 pix、连上了对话；列表里报的程序是它的完整编号
    let listed = term_until(&mut client, &term, "连上对话", |info| {
        info.talk.is_some()
    });
    assert_eq!(listed.programs.as_deref(), Some(&["pix".to_string()][..]));
    let raw = client.call("session.list", json!({}));
    let text = raw.to_string();
    assert!(text.contains("pix-agent/pix"), "{text}");
    let log = home.log();
    assert!(log.contains("pix-agent@0.1.0 started"), "{log}");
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

/// 不停地输出，每行一个编号。
const TICKS: &str = r#"$n=0; while($true){ $n++; echo "tick-$n."; Start-Sleep -Milliseconds 40 }"#;

/// 编号从头到尾一个不缺：`seen` 里最后那一段（屏幕从上往下还原，之后的输出接在后面）。
fn no_gap(seen: &str) {
    let ticks: Vec<u32> = seen
        .split("tick-")
        .skip(1)
        .filter_map(|rest| rest.split('.').next()?.parse().ok())
        .collect();
    let last = *ticks.iter().max().expect("一个编号都没有");
    for n in last.saturating_sub(24).max(1)..=last {
        assert!(ticks.contains(&n), "少了 tick-{n}：{ticks:?}");
    }
}

/// 只结束这一个进程（常驻进程崩了、被任务管理器结束的样子）：它起的托管进程不受影响。
fn kill(pid: u32) {
    let out = Command::new("taskkill")
        .args(["/F", "/PID", &pid.to_string()])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

fn cards(home: &Home) -> usize {
    std::fs::read_dir(home.run_dir().join("pty")).map_or(0, |entries| entries.count())
}

#[test]
fn 新程序起不来_不换_终端留着() {
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    // 起来就退出的程序：装坏了、被安全软件拦下的样子
    let bad = home.dir.join(".kuai").join("1.0.1-bad");
    std::fs::create_dir_all(&bad).unwrap();
    let bad = bad.join("kuaid.exe");
    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    std::fs::copy(system.join("whoami.exe"), &bad).unwrap();

    let mut client = home.connect(&exe);
    let pid = client.info().pid;
    let (stream, opened) = client.open("repo", &home.dir);
    let shell_pid = pid_of_shell(&mut client, stream, &opened.term);
    client.line(&opened.term, TICKS);
    let mut seen = client.output_until(stream, "tick-3.");
    for _ in 0..2 {
        let id = client.send("daemon.upgrade", json!({ "exe": bad }), &[]);
        let (response, _) = client.reply(id, "没换成的回答");
        let error = response.error.expect("应当报没换成");
        assert!(error.message.contains("启动后退出"), "{error:?}");
    }
    // 还是原来那个，连接、终端都在，这中间的输出一行不少
    assert_eq!(client.info().pid, pid);
    assert!(!home.run_dir().join("handoff").exists());
    client.send("term.input", json!({ "term": opened.term }), b"\x03");
    seen.push_str(&client.output_until(stream, ">"));
    client.line(&opened.term, r#"echo "end-$(1+1)""#);
    seen.push_str(&client.output_until(stream, "end-2"));
    no_gap(&seen);
    assert_eq!(pid_of_shell(&mut client, stream, &opened.term), shell_pid);
    // 之后换得成好的
    let new = home.install("1.0.2-bbbbbbbbbbbb");
    let mut second = home.connect(&new);
    assert_eq!(second.hello().build, "1.0.2-bbbbbbbbbbbb");
    let (stream, again) = second.open("repo", &home.dir);
    assert_eq!(again.term, opened.term);
    second.restored(stream, &again);
    assert_eq!(pid_of_shell(&mut second, stream, &again.term), shell_pid);
}

#[test]
fn 常驻进程意外退出_终端接回来_画面一行不少() {
    let mut home = Home::new();
    home.env = vec![("FR_KUAID_ARCHIVE_TICK".into(), "200".into())];
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    let mut client = home.connect(&exe);
    let (stream, opened) = client.open("repo", &home.dir);
    let shell_pid = pid_of_shell(&mut client, stream, &opened.term);
    client.line(&opened.term, "$MARK='kept'");
    let (_, idle) = client.open("idle", &home.dir);
    client.line(&opened.term, TICKS);
    client.output_until(stream, "tick-3.");
    // 存过画面以后：接着那一份补发
    let saved = home
        .dir
        .join(r".kuai\archive\live")
        .join(format!("{}.bin", opened.term));
    let text = || String::from_utf8_lossy(&std::fs::read(&saved).unwrap_or_default()).into_owned();
    wait_until("存下带编号的画面", || text().contains("tick-"));
    assert_eq!(cards(&home), 2);

    // 接连两次：接回来的再丢一次也接得回
    for round in 0..2 {
        let pid = client.info().pid;
        kill(pid);
        client = home.connect(&exe);
        assert_ne!(client.info().pid, pid);
        let terms = client.terms();
        assert_eq!(terms.len(), 2, "第 {round} 次：{terms:?}");
        assert!(terms.iter().all(|t| t.alive), "{terms:?}");
        assert!(client.archives().is_empty(), "接回来的不当成意外结束的");
        let (stream, again) = client.open("repo", &home.dir);
        assert_eq!(
            (again.term.as_str(), again.created),
            (opened.term.as_str(), false)
        );
        let mut seen = client.restored(stream, &again);
        assert!(!seen.contains("更早的画面没能保留"), "{seen}");
        // 接上以后还在来的也接得上
        let next = seen.rsplit("tick-").next().unwrap();
        let next: u32 = next.split('.').next().unwrap().parse().unwrap();
        seen.push_str(&client.output_until(stream, &format!("tick-{}.", next + 5)));
        no_gap(&seen);
        client.send("cancel", json!({ "id": stream }), &[]);
        assert!(home.log().contains("complete screen"));
    }
    let (stream, again) = client.open("repo", &home.dir);
    client.restored(stream, &again);
    client.send("term.input", json!({ "term": again.term }), b"\x03");
    client.output_until(stream, ">");
    client.line(&again.term, r#"echo "mark=$MARK=""#);
    client.output_until(stream, "mark=kept=");
    assert_eq!(pid_of_shell(&mut client, stream, &again.term), shell_pid);

    // 新开的编号不重；结束的不留说明，也不再接
    let (_, fresh) = client.open("fresh", &home.dir);
    assert!(![&opened.term, &idle.term].contains(&&fresh.term));
    client.line(&again.term, "exit 7");
    assert_eq!(client.exit_of(stream), Some(7), "退出码照样报得来");
    client.call("session.close", json!({ "id": idle.term }));
    wait_until("说明删掉", || cards(&home) == 1);
    let (ok, text) = home.run(&exe, &["--stop"]);
    assert!(ok, "{text}");
    wait_until("叫停的不留说明", || cards(&home) == 0);
}

/// 存下画面以后输出的比托管进程留着的多：从能补的那里画起，写明前面的没了。
#[test]
fn 常驻进程意外退出_输出太多补不全的说一声() {
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    let mut client = home.connect(&exe);
    let (stream, opened) = client.open("repo", &home.dir);
    let shell_pid = pid_of_shell(&mut client, stream, &opened.term);
    client.line(
        &opened.term,
        // 一直在第 5 行重画：行数没超过保留的，字节超过了
        r#"$x="$([char]27)[5;1H"+'x'*400; 1..6000 | %{ [Console]::Write($x+$_) }; echo "flood-$(1+1)"; Set-Content done.txt 1"#,
    );
    wait_until("刷完", || home.dir.join("done.txt").is_file());
    std::thread::sleep(Duration::from_millis(500));
    kill(client.info().pid);
    let mut client = home.connect(&exe);
    let (stream, again) = client.open("repo", &home.dir);
    assert_eq!(again.term, opened.term);
    let seen = client.restored(stream, &again);
    assert!(seen.contains("更早的画面没能保留"), "{seen:?}");
    // 接上时可能还没补完，剩下的随后就到
    if !seen.contains("flood-2") {
        client.output_until(stream, "flood-2");
    }
    assert_eq!(pid_of_shell(&mut client, stream, &again.term), shell_pid);
}

#[test]
fn 常驻进程意外退出_运行着的定时任务接着算() {
    let mut home = Home::new();
    home.env = vec![("FR_KUAID_TASK_TICK".into(), "300".into())];
    let exe = home.install("1.0.0-tasks");
    let repo = home.dir.join("code").join("app");
    make_repo(&repo);
    let mut client = home.connect(&exe);
    // 跑大约十秒
    let command = "ping -n 11 127.0.0.1; Write-Output";
    let preset = json!({ "name": "wait", "command": command });
    let launch = json!({ "command": command, "prompt": "arg", "exits": true });
    let task = json!({ "preset": preset, "launch": launch, "schedule": { "kind": "manual" } });
    client.call("task.apply", echo_task(&repo, task));
    client.call("task.run", json!({ "id": "t1" }));
    let run = |client: &mut Client| client.call("task.get", json!({}))["runs"][0].clone();
    wait_until("任务开出终端", || {
        run(&mut client)["term"].is_string()
    });
    let term = run(&mut client)["term"].as_str().unwrap().to_string();
    wait_until("命令在跑", || {
        (client.terms().iter()).any(|t| {
            t.term == term
                && t.programs
                    .iter()
                    .any(|p| p.iter().any(|name| name == "ping"))
        })
    });
    kill(client.info().pid);
    let mut client = home.connect(&exe);
    std::thread::sleep(Duration::from_secs(1));
    let still = run(&mut client);
    assert_eq!(
        (still["term"].as_str(), &still["ended"]),
        (Some(term.as_str()), &Value::Null)
    );
    wait_until("命令跑完，记下最后一行", || {
        run(&mut client)["last"] == "kuai-task-hello"
    });
    assert_eq!(
        client.call("task.get", json!({}))["runs"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

/// 手机看着终端（改成了手机的宽度）时更新：手机走了照样改回电脑的宽度。
#[test]
fn 升级时手机正看着_走了以后宽度改回来() {
    let home = Home::new();
    let old = home.install("1.0.0-aaaaaaaaaaaa");
    let new = home.install("1.0.1-bbbbbbbbbbbb");
    let mut first = home.connect(&old);
    let (_, opened) = first.open("repo", &home.dir);
    let size = |client: &mut Client| {
        let terms = client.terms();
        let term = terms.iter().find(|t| t.term == opened.term).unwrap();
        (term.cols, term.rows)
    };
    let phone = json!({ "term": opened.term, "cols": 60, "rows": 40, "hold": true });
    first.send("term.resize", phone, &[]);
    wait_until("改成手机的宽度", || size(&mut first) == (60, 40));
    let mut second = home.connect(&new);
    assert_eq!(second.hello().build, "1.0.1-bbbbbbbbbbbb");
    wait_until("改回电脑的宽度", || size(&mut second) == (220, 30));
}

/// 只接到在跑的常驻进程上的（手机、别的主机经它连）：半天不说话也不断。
#[test]
fn 只接上去的连接_安静一阵不断() {
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    let mut first = home.connect(&exe);
    first.hello();
    let mut second = home.connect_by(&exe, "--attach");
    second.hello();
    std::thread::sleep(Duration::from_secs(12));
    assert_eq!(second.info().pid, first.info().pid);
}

/// 断开的网络盘要等二十几秒才报不在：在那里开终端、列目录、监听仓库时，别的终端照常用。
#[test]
fn 连着断开的网络盘_别的终端不跟着卡住() {
    let home = Home::new();
    let exe = home.install("1.0.0-aaaaaaaaaaaa");
    let mut client = home.connect(&exe);
    let (stream, opened) = client.open("repo", &home.dir);
    client.line(&opened.term, r#"echo "ready-$(1+1)""#);
    client.output_until(stream, "ready-2");
    // 留给文档用的地址，没有主机
    let gone = r"\\192.0.2.1\share\app";
    let open = json!({ "key": "gone", "cwd": gone, "cols": 80, "rows": 24, "shell": shell() });
    let asked = [
        client.send("term.open", open, &[]),
        client.send("dir.list", json!({ "path": gone }), &[]),
        client.send(
            "events.subscribe",
            json!({ "topics": ["repo"], "repo": gone }),
            &[],
        ),
    ];
    let started = std::time::Instant::now();
    client.line(&opened.term, r#"echo "still-$(1+1)""#);
    client.output_until(stream, "still-2");
    assert!(client.terms().iter().any(|t| t.term == opened.term));
    let waited = started.elapsed();
    assert!(waited < Duration::from_secs(5), "等了 {waited:?}");
    for id in asked {
        client.send("cancel", json!({ "id": id }), &[]);
    }
}
