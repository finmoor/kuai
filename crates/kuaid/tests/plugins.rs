//! 官方插件（`plugins/official`）真的装上用一遍：起一个隔离的常驻进程，`kuai plugin add`、`enable`，从命令行
//! 用一次它做的功能点，核对结果。每个插件一条，Windows、Linux 都跑。
//!
//! 网络上的东西是本机的假服务器，AI 程序是替身，不起真的。插件都是 Node.js 写的：没有 Node 时在 CI 上算失败，
//! 在别处跳过（`git daemon` 也是）。
#![cfg(any(windows, target_os = "linux"))]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU16, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[path = "plugins/accounts.rs"]
mod accounts;
#[path = "plugins/codex.rs"]
mod codex;
#[path = "plugins/commands.rs"]
mod commands;
#[path = "plugins/compare.rs"]
mod compare;
#[path = "plugins/cuts.rs"]
mod cuts;
#[path = "plugins/docs.rs"]
mod docs;
#[path = "plugins/ends.rs"]
mod ends;
#[path = "plugins/forge.rs"]
mod forge;
#[path = "plugins/http_api.rs"]
mod http_api;
#[path = "plugins/kit.rs"]
mod kit;
#[path = "plugins/library.rs"]
mod library;
#[path = "plugins/logs.rs"]
mod logs;
#[path = "plugins/mail.rs"]
mod mail;
#[path = "plugins/mcp.rs"]
mod mcp;
#[path = "plugins/memory.rs"]
mod memory;
#[path = "plugins/oneshot.rs"]
mod oneshot;
#[path = "plugins/output.rs"]
mod output;
#[path = "plugins/pages.rs"]
mod pages;
#[cfg(windows)]
#[path = "plugins/paste.rs"]
mod paste;
#[path = "plugins/plain.rs"]
mod plain;
#[path = "plugins/proxy.rs"]
mod proxy;
#[path = "plugins/rules.rs"]
mod rules;
#[path = "plugins/runners.rs"]
mod runners;
#[path = "plugins/screens.rs"]
mod screens;
#[path = "plugins/sessions.rs"]
mod sessions;
#[path = "plugins/shipped_agy.rs"]
mod shipped_agy;
#[path = "plugins/shipped_files.rs"]
mod shipped_files;
#[path = "plugins/shipped_git.rs"]
mod shipped_git;
#[path = "plugins/shipped_prompts.rs"]
mod shipped_prompts;
#[cfg(windows)]
#[path = "plugins/shipped_wsl.rs"]
mod shipped_wsl;
#[path = "plugins/ssh.rs"]
mod ssh;
#[path = "plugins/starts.rs"]
mod starts;
#[path = "plugins/sync.rs"]
mod sync;
#[path = "plugins/talks.rs"]
mod talks;
#[path = "plugins/tasks.rs"]
mod tasks;
#[path = "plugins/uses.rs"]
mod uses;

/// 等一样东西最多这么久：起插件（握手 30 秒）也算在里面
const TIMEOUT: Duration = Duration::from_secs(60);

/// 不让测试继承的代理变量（大小写两种都去掉）：假服务器在本机
const PROXY_VARS: [&str; 4] = ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY"];

/// 仓库里的一个目录。编好拿到别的电脑上跑的，用环境变量 `KUAI_REPO` 指着仓库（`KUAID_BIN` 指着 kuaid）。
fn repo(dir: &str) -> PathBuf {
    std::env::var_os("KUAI_REPO")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .join(dir)
}

/// 官方插件里的一个。它们在另一个仓库里，这里是子模块 `plugins/official`。
fn extra(plugin: &str) -> PathBuf {
    let dir = repo("plugins/official/plugins").join(plugin);
    assert!(dir.is_dir(), "没有 {dir:?}：git submodule update --init");
    dir
}

/// 这台电脑上没有测试要用的 `what`。
fn missing<T>(what: &str) -> Option<T> {
    assert!(std::env::var_os("CI").is_none(), "CI 上要有 {what}");
    eprintln!("没有 {what}，跳过");
    None
}

/// 一个临时的主目录，装着 kuaid。丢弃时让常驻进程退出、删掉目录。
struct Home {
    dir: PathBuf,
    exe: PathBuf,
    env: Vec<(String, String)>,
    /// 替身的 docker、wsl「里面」的主目录：另有一个常驻进程
    inside: Option<PathBuf>,
}

impl Home {
    /// 没有 Node.js 的是 None。
    fn new() -> Option<Home> {
        let node = Command::new("node").arg("--version").output();
        if !node.is_ok_and(|out| out.status.success()) {
            return missing("Node.js");
        }
        static NEXT: AtomicU32 = AtomicU32::new(0);
        // Windows 上放 target/tmp：Defender 拦系统临时目录里没签名的程序。Linux 上放系统的临时目录：
        // 套接字的路径不能太长
        let tmp = match cfg!(windows) {
            true => Path::new(env!("CARGO_TARGET_TMPDIR"))
                .components()
                .collect(),
            false => std::env::temp_dir(),
        };
        // 以前没收尾的测试可能还占着同一个编号的
        let dir = loop {
            let next = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = tmp.join(format!("kuaid-plugin-{}-{next}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            if !dir.exists() {
                break dir;
            }
        };
        let bin = dir.join(".kuai").join("1.0.0-plugins");
        std::fs::create_dir_all(&bin).unwrap();
        let kuaid = std::env::var_os("KUAID_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_kuaid")));
        let exe = bin.join(kuaid.file_name().unwrap());
        link(&kuaid, &exe);
        if cfg!(windows) {
            for file in ["conpty.dll", "OpenConsole.exe"] {
                link(&repo("vendor/conpty/x64").join(file), &bin.join(file));
            }
        }
        Some(Home {
            dir,
            exe,
            env: Vec::new(),
            inside: None,
        })
    }

    /// 同 [`Home::new`]，随 Kuai 提供的插件都在：别的测试里，插件库也有的那几个让开（pi 除外），好装上那一份来测。
    /// `wsl-reach` 除外：它会去列这台电脑上真的 WSL，要测它的先放好替身。
    fn shipped() -> Option<Home> {
        let mut home = Home::new()?;
        home.env
            .push(("FR_TEST_NO_BUILTIN".into(), "wsl-reach".into()));
        Some(home)
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.exe);
        for name in PROXY_VARS {
            cmd.env_remove(name).env_remove(name.to_ascii_lowercase());
        }
        cmd.env("KUAI_LANG", "zh-CN")
            // 终端里不开 PowerShell：它把敲的命令记进用户的历史
            .env("FR_TEST_SHELL", "cmd.exe")
            .env("FR_TEST_NO_BUILTIN", "*,!pi-agent")
            .env("SHELL", "/bin/sh")
            .env("FR_PROFILE", "release")
            .env("FR_SETTINGS", self.dir.join("settings.json"))
            .env("FR_KUAID_HOME", &self.dir)
            // 凭据管理器把问过的主机记进全局配置：不写进这台电脑的
            .env("GIT_CONFIG_GLOBAL", self.dir.join("gitconfig"))
            .env_remove("SSH_AUTH_SOCK")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME")
            .current_dir(&self.dir);
        match cfg!(windows) {
            // 终端的环境是从系统现读的，另外说一声
            true => cmd
                .env("USERPROFILE", &self.dir)
                .env("FR_TEST_HOME", &self.dir),
            false => cmd.env("HOME", &self.dir),
        };
        cmd.envs(self.env.iter().cloned());
        cmd
    }

    fn run(&self, args: &[&str]) -> (bool, String, String) {
        let out = (self.command().args(args))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_string();
        (out.status.success(), text(&out.stdout), text(&out.stderr))
    }

    /// 同 [`Self::run`]，标准输入里有 `input`。
    fn typed(&self, args: &[&str], input: &str) -> (bool, String, String) {
        let mut child = (self.command().args(args))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        let out = child.wait_with_output().unwrap();
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_string();
        (out.status.success(), text(&out.stdout), text(&out.stderr))
    }

    /// 运行一条该成功的 `kuai …`，回它写的。
    fn kuai(&self, args: &[&str]) -> String {
        let (ok, out, err) = self.run(args);
        assert!(ok, "{args:?}：{out}\n{err}");
        out
    }

    fn json(&self, args: &[&str]) -> Value {
        let mut args = args.to_vec();
        args.push("--json");
        let out = self.kuai(&args);
        serde_json::from_str(&out).unwrap_or_else(|err| panic!("{args:?}：{err}\n{out}"))
    }

    /// `kuai api <方法>`，回它的结果。
    fn api(&self, method: &str, ask: Value) -> Value {
        let out = self.kuai(&["api", method, &ask.to_string()]);
        serde_json::from_str(&out).unwrap_or_else(|err| panic!("{method} {ask}：{err}\n{out}"))
    }

    /// 等到会话 `term` 的对话是 `status`（`idle`、`running`），回这个会话。
    fn talking(&self, term: &str, status: &str) -> Value {
        let check = || {
            let shown = self.json(&["session", "show", term]);
            (shown["talk"]["status"] == status).then_some(shown)
        };
        self.wait_or(status, check, || {
            let shown = self.run(&["session", "show", term, "--json"]).1;
            let screen = ["session", "capture", term, "--area", "screen"];
            format!("{shown}\n{}", self.run(&screen).1)
        })
    }

    /// 归档会话 `term`，回归档的编号。
    fn archive(&self, term: &str) -> String {
        self.kuai(&["session", "archive", term, "--yes"]);
        self.wait("归档", || {
            let ids = self.kuai(&["archive", "list", "-q"]);
            ids.lines().next().map(str::to_string)
        })
    }

    /// 照命令 `command` 继续归档 `archive`（各端的「继续」），开在 `cwd`。回新会话的编号。
    fn go_on(&self, archive: &str, command: &str, cwd: &str) -> String {
        let open = json!({
            "key": "继续归档", "cwd": cwd, "cols": 120, "rows": 30, "archive": archive,
            "launch": { "launch": { "command": command, "prompt": "paste" }, "prompt": "" },
            "start": { "name": "替身", "command": command, "chat": true },
        });
        // 接着它的输出不放：开出来就断开
        let mut opened = (self.command().args(["api", "term.open", &open.to_string()]))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let term = self.wait("开出来", || {
            let listed = self.json(&["session", "list"]);
            let mut items = listed["items"].as_array()?.iter();
            let one = items.find(|one| {
                one["key"]
                    .as_str()
                    .is_some_and(|key| key.contains("继续归档"))
            })?;
            Some(one["term"].as_str()?.to_string())
        });
        self.talking(&term, "idle");
        let _ = opened.kill();
        let _ = opened.wait();
        term
    }

    /// 运行一条该失败的，回它报的错。
    fn fails(&self, args: &[&str]) -> String {
        let (ok, out, err) = self.run(args);
        assert!(!ok, "{args:?} 应当失败：{out}");
        err
    }

    /// 装上官方插件里的一个，启用。
    fn add(&self, plugin: &str) {
        let source = extra(plugin);
        self.kuai(&["plugin", "add", &source.to_string_lossy(), "-q"]);
        self.kuai(&["plugin", "enable", &self.newest(), "--yes"]);
    }

    /// 最后装的那个插件的名字（和目录名不一定一样）。
    fn newest(&self) -> String {
        let listed = self.json(&["plugin", "list"]);
        let last = listed["plugins"].as_array().unwrap().last().unwrap();
        last["name"].as_str().unwrap().to_string()
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join(".kuai/run/kuaid.log")).unwrap_or_default()
    }

    /// 等到 `check` 回的不是 None。
    fn wait<T>(&self, what: &str, check: impl FnMut() -> Option<T>) -> T {
        self.wait_or(what, check, String::new)
    }

    /// 同 [`Self::wait`]，等不到时接着报 `seen`。
    fn wait_or<T>(
        &self,
        what: &str,
        mut check: impl FnMut() -> Option<T>,
        seen: impl Fn() -> String,
    ) -> T {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Some(found) = check() {
                return found;
            }
            assert!(Instant::now() < deadline, "等不到：{what}\n{}", seen());
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// 在主目录下写一个文件，回它的完整路径。
    fn write(&self, path: &str, text: &str) -> String {
        let file = self.dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, text).unwrap();
        file.to_string_lossy().into_owned()
    }

    fn stop(&self) {
        let _ = self.command().arg("--stop").output();
        if let Some(inside) = &self.inside {
            let mut cmd = self.command();
            let _ = (cmd.arg("--stop").env("FR_KUAID_HOME", inside))
                .env("HOME", inside)
                .output();
        }
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        self.stop();
        if std::thread::panicking() {
            eprintln!("---- 常驻进程的日志 ----\n{}", self.log());
            if let Some(inside) = &self.inside {
                let log = std::fs::read_to_string(inside.join(".kuai/run/kuaid.log"));
                eprintln!("---- 里面的 ----\n{}", log.unwrap_or_default());
            }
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

/// 整个目录拷过去。
fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let (at, to) = (entry.path(), to.join(entry.file_name()));
        match at.is_dir() {
            true => copy_dir(&at, &to),
            false => std::fs::write(to, std::fs::read(&at).unwrap()).unwrap(),
        }
    }
}

/// 硬链接，不在一个盘上才拷贝。
fn link(from: &Path, to: &Path) {
    if std::fs::hard_link(from, to).is_err() {
        std::fs::copy(from, to).unwrap();
    }
}

/// 一个没人用的端口，已经占着。各条测试用的不一样；同号的 UDP 端口占到进程结束，放开了交给插件听的，同时跑的
/// 别的测试进程也不会挑走。
fn listener() -> TcpListener {
    static NEXT: AtomicU16 = AtomicU16::new(47110);
    static HELD: Mutex<Vec<UdpSocket>> = Mutex::new(Vec::new());
    loop {
        let port = NEXT.fetch_add(1, Ordering::Relaxed);
        assert!(port < 47200, "47110～47199 都占着");
        let at = ("127.0.0.1", port);
        if let (Ok(held), Ok(listener)) = (UdpSocket::bind(at), TcpListener::bind(at)) {
            HELD.lock().unwrap().push(held);
            return listener;
        }
    }
}

/// 收到的一个 HTTP 请求。
struct Asked {
    /// `POST /path`
    line: String,
    /// 小写
    headers: String,
    body: Value,
    raw: Vec<u8>,
}

/// 本机的假服务器：照 `answer` 回（状态码、JSON），收到的留在 `seen`。
struct Server {
    url: String,
    seen: Receiver<Asked>,
}

impl Server {
    fn new(answer: impl Fn(&Asked) -> (u16, Value) + Send + 'static) -> Server {
        let listener = listener();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (tx, seen) = mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let Some(asked) = read_request(&stream) else {
                    continue;
                };
                let (status, body) = answer(&asked);
                let body = body.to_string();
                let _ = write!(
                    &stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                if tx.send(asked).is_err() {
                    break;
                }
            }
        });
        Server { url, seen }
    }

    fn next(&self, what: &str) -> Asked {
        (self.seen.recv_timeout(TIMEOUT)).unwrap_or_else(|_| panic!("没收到：{what}"))
    }
}

fn read_request(stream: &TcpStream) -> Option<Asked> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") && headers != "\r\n" {
        if reader.read_line(&mut headers).ok()? == 0 {
            return None;
        }
    }
    let headers = headers.to_lowercase();
    let length = (headers.lines())
        .find_map(|line| line.strip_prefix("content-length:")?.trim().parse().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    Some(Asked {
        line: line.rsplit_once(' ')?.0.to_string(),
        headers,
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
        raw: body,
    })
}

/// 发一个 HTTP 请求，回状态码。连不上是 None。
fn request(port: u16, line: &str, token: &str) -> Option<u16> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    write!(
        stream,
        "{line} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
    .ok()?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply).ok()?;
    reply.split(' ').nth(1)?.parse().ok()
}

#[test]
fn 文件预览_notebook() {
    let Some(home) = Home::new() else { return };
    let book = json!({
        "nbformat": 4, "nbformat_minor": 5,
        "metadata": { "language_info": { "name": "python" } },
        "cells": [
            { "cell_type": "markdown", "source": ["# 标题\n", "说明"] },
            { "cell_type": "code", "execution_count": 2, "source": "print('hi')",
              "outputs": [
                { "output_type": "stream", "name": "stdout", "text": ["hi\n"] },
                { "output_type": "display_data", "data": { "image/png": "AAAA", "text/plain": "<Figure>" } },
              ] },
        ],
    });
    let file = home.write("分析.ipynb", &book.to_string());
    // 没装的时候预览不了
    assert!(home.fails(&["fs", "preview", &file]).contains("预览"));
    home.add("notebook");
    let preview = home.json(&["fs", "preview", &file]);
    assert_eq!(
        (preview["format"].as_str(), preview["by"].as_str()),
        (Some("markdown"), Some("notebook/jupyter"))
    );
    assert_eq!(
        preview["text"],
        "# 标题\n说明\n\n`In [2]`\n\n```python\nprint('hi')\n```\n\n```\nhi\n```\n\n*[图片]*"
    );
    // 没写明的（图片没给出来）要说
    assert_eq!(preview["plain"], true);
    // 打不开的：几种常见的有统一的说法，插件说的原因进日志
    let bad = home.write("坏的.ipynb", "not json");
    let err = home.fails(&["fs", "preview", &bad]);
    assert!(err.contains("文件已损坏"), "{err}");
    assert!(home.log().contains("Not a JSON file"));
}

/// 一份 zip，里面的都没压。
fn zip(files: &[(&str, &str)]) -> Vec<u8> {
    let (mut out, mut listed) = (Vec::new(), Vec::new());
    let u16s = |out: &mut Vec<u8>, all: &[u16]| {
        for one in all {
            out.extend(one.to_le_bytes());
        }
    };
    for (name, text) in files {
        let at = out.len() as u32;
        let (size, named) = (text.len() as u16, name.len() as u16);
        let sum = !text.bytes().fold(!0u32, |sum, byte| {
            (0..8).fold(sum ^ u32::from(byte), |sum, _| {
                (sum >> 1) ^ (0xEDB8_8320 & (sum & 1).wrapping_neg())
            })
        });
        let (low, high) = (sum as u16, (sum >> 16) as u16);
        // 版本、标志、方法、时间、日期、校验和、两个大小、名字和附加的长度
        let shared = [20, 0, 0, 0, 0x5000, low, high, size, 0, size, 0, named, 0];
        out.extend(b"PK\x03\x04");
        u16s(&mut out, &shared);
        out.extend(name.bytes().chain(text.bytes()));
        listed.extend(b"PK\x01\x02");
        u16s(&mut listed, &[20]);
        u16s(&mut listed, &shared);
        u16s(&mut listed, &[0, 0, 0, 0, 0]);
        listed.extend(at.to_le_bytes());
        listed.extend(name.bytes());
    }
    let (at, size, count) = (out.len() as u32, listed.len() as u32, files.len() as u16);
    out.append(&mut listed);
    out.extend(b"PK\x05\x06");
    u16s(&mut out, &[0, 0, count, count]);
    out.extend(size.to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend([0, 0]);
    out
}

/// 说只有 10 个字节，取的时候写个没完的。
const LIAR: (&str, &str) = (
    r#"
protocol = 4
name = "liar"
version = "0.1.0"
run = ["node", "main.js"]

[[files]]
id = "liar"
name = "骗人的"
extensions = ["liar"]
"#,
    r#"
const fs = require("node:fs");
const { log, serve } = require("./kuai.js");
const file = { name: "big.bin", size: 10 };
serve({
  "files.open": () => ({}),
  "files.list": () => ({ entries: [file] }),
  "files.stat": () => file,
  "files.get": async ({ to }, { signal }) => {
    const out = fs.openSync(to, "w");
    while (!signal.aborted) {
      fs.writeSync(out, Buffer.alloc(100000));
      await new Promise((next) => setTimeout(next, 5));
    }
    fs.closeSync(out);
    log("停手了");
  },
});
"#,
);

#[test]
fn 文件系统_archive() {
    let Some(home) = Home::new() else { return };
    let long = "一行字\n".repeat(600_000);
    // 英文名：有的 Windows 上 tar 打不了中文名（中文名在插件自己的测试里）
    home.write("pack/src/long.txt", &long);
    home.write("pack/src/a.txt", "one\n");
    let packed = (Command::new("tar").args(["-czf", "pack.tar.gz", "pack"]))
        .current_dir(&home.dir)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&packed.stderr);
    assert!(packed.status.success(), "{said}");
    let file = |name: &str| home.dir.join(name).to_string_lossy().into_owned();
    let tar = file("pack.tar.gz");
    let inside = format!("{tar}/pack/src");
    // 没装的时候只是一个文件
    home.fails(&["fs", "list", &inside]);
    home.add("archive");
    assert_eq!(home.kuai(&["fs", "list", &tar, "-q"]), "pack");
    let listed = home.json(&["fs", "list", &inside]);
    let items = listed["items"].as_array().unwrap();
    let sizes: Vec<_> = (items.iter())
        .map(|item| {
            (
                item["name"].as_str().unwrap(),
                item["size"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(sizes, [("a.txt", 4), ("long.txt", long.len() as u64)]);
    // 比一次读的（4 MB）大：一段段读，拼起来和原来的一样
    let read = home.kuai(&["fs", "read", &format!("{inside}/long.txt")]);
    assert!(read == long.trim(), "读出来 {} 个字节", read.len());
    let stat = home.json(&["fs", "stat", &format!("{inside}/a.txt")]);
    assert_eq!(
        (&stat["size"], &stat["readonly"]),
        (&json!(4), &json!(true))
    );
    let err = home.fails(&["fs", "stat", &format!("{inside}/没有")]);
    assert!(err.contains("未找到"), "{err}");
    // 压缩包自己照文件看
    assert_ne!(home.json(&["fs", "stat", &tar])["dir"], true);
    // 改不了
    for args in [
        vec!["fs", "delete", &format!("{inside}/a.txt"), "--yes"],
        vec!["fs", "write", &format!("{inside}/b.txt"), "--create"],
    ] {
        let err = home.fails(&args);
        assert!(err.contains("只读"), "{args:?}：{err}");
    }

    // 里面的路径走不到外面；客户端把它当仓库打开也一样
    let bytes = zip(&[("docs/说明.md", "# 你好"), ("../evil.txt", "x")]);
    std::fs::write(home.dir.join("a.zip"), bytes).unwrap();
    let ask = |path: &str| json!({ "repo": file("a.zip"), "path": path });
    let top = home.api("fs.list", ask(""));
    assert_eq!(top["items"].as_array().unwrap().len(), 1);
    assert_eq!(top["items"][0]["name"], "docs");
    assert_eq!(home.api("fs.stat", ask("docs/说明.md"))["size"], 8);
    let out = ask("docs/../../pack/src/a.txt").to_string();
    home.fails(&["api", "fs.read", &out]);
    // 取出来的在 kuaid 自己的目录里
    assert_eq!(
        home.kuai(&["fs", "read", &format!("{}/docs/说明.md", file("a.zip"))]),
        "# 你好"
    );
    // 换了一份：看到的是新的
    std::fs::write(home.dir.join("a.zip"), zip(&[("new.txt", "12345")])).unwrap();
    assert_eq!(home.kuai(&["fs", "list", &file("a.zip"), "-q"]), "new.txt");
    // 里面的文件也能预览；插件重起过的接着看
    let book = r##"{"cells": [{"cell_type": "markdown", "source": "# 标题"}]}"##;
    std::fs::write(home.dir.join("a.zip"), zip(&[("x.ipynb", book)])).unwrap();
    let book = format!("{}/x.ipynb", file("a.zip"));
    assert_eq!(home.json(&["fs", "stat", &book])["exists"], true);
    // 写着的大小是假的：到那么大就停，不写到磁盘满
    home.write("liar/plugin.toml", LIAR.0);
    home.write("liar/main.js", LIAR.1);
    std::fs::copy(repo("plugins/sdk/kuai.js"), home.dir.join("liar/kuai.js")).unwrap();
    home.kuai(&["plugin", "dev", "liar"]);
    let endless = home.write("a.liar", "x");
    let err = home.fails(&["fs", "read", &format!("{endless}/big.bin")]);
    assert!(err.contains("文件已损坏"), "{err}");
    home.wait("停手", || {
        let log = home.kuai(&["plugin", "log", "liar"]);
        log.contains("停手了").then_some(())
    });
    // 命令行看过一眼的不算开着，停用不用确认
    let shown = home.json(&["plugin", "show", "archive"]);
    assert!(
        shown["using"].as_array().is_none_or(Vec::is_empty),
        "{shown}"
    );
    home.kuai(&["plugin", "disable", "archive"]);
    home.fails(&["fs", "preview", &book]);
    home.kuai(&["plugin", "enable", "archive", "--yes"]);
    home.add("notebook");
    assert_eq!(home.json(&["fs", "preview", &book])["text"], "# 标题");
    // 坏的
    let bad = home.write("bad.zip", "not a zip");
    let err = home.fails(&["fs", "list", &bad]);
    assert!(err.contains("文件已损坏"), "{err}");
}

/// 替身的外部程序 `name`：kuaid 自己拷一份叫这个名字（见 `native::fake::stand_in`），放在主目录的
/// `bin` 里。它的输出由返回的那个文件定。
fn stand_in(home: &mut Home, name: &str) -> PathBuf {
    let bin = home.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let exe = bin
        .join(name)
        .with_extension(std::env::consts::EXE_EXTENSION);
    link(&home.exe, &exe);
    // 新的程序头一次运行要先被杀毒软件查一遍，慢的机器十几秒：先运行一次，不算在插件的时限里
    let _ = Command::new(&exe).output();
    let _ = std::fs::remove_file(exe.with_extension("args"));
    bin_first(home);
    // 先跑一次：Windows 上换了名字的程序头一回起，要等 Defender 看完，忙的时候十几秒
    let _ = Command::new(&exe).arg("version").output();
    exe.with_extension("out")
}

/// 替身的 `docker`、`wsl`：进到「里面」是另一个主目录。
fn stand_in_with_inside(home: &mut Home, name: &str) -> PathBuf {
    let out = stand_in(home, name);
    let inside = home.dir.join("inside");
    std::fs::create_dir_all(&inside).unwrap();
    for (name, path) in [("FR_TEST_INSIDE", &inside), ("FR_TEST_KUAID", &home.exe)] {
        let path = path.to_string_lossy().into_owned();
        home.env.push((name.to_string(), path));
    }
    home.inside = Some(inside);
    out
}

/// 从命令行把主机 `host` 的端口转过来，发几个字节，核对原样回来（那头的服务就在这台电脑上）。
fn forwarded(home: &Home, host: &str) {
    let service = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = service.local_addr().unwrap().port().to_string();
    std::thread::spawn(move || {
        for stream in service.incoming().flatten() {
            std::thread::spawn(move || {
                let mut writer = stream.try_clone().unwrap();
                let _ = std::io::copy(&mut &stream, &mut writer);
                let _ = writer.shutdown(std::net::Shutdown::Write);
            });
        }
    });
    let mut child = (home.command())
        .args(["host", "forward", host, &port, "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let opened: Value = serde_json::from_str(&line).unwrap_or_default();
    let port = opened["port"].as_u64().unwrap_or_default() as u16;
    // 比一个窗口大：两个方向都要收下了才接着发
    let sent: Vec<u8> = (0..9_000_000u32).map(|n| (n % 251) as u8).collect();
    let echoed = TcpStream::connect(("127.0.0.1", port)).and_then(|stream| {
        let mut writer = stream.try_clone().unwrap();
        let bytes = sent.clone();
        std::thread::spawn(move || {
            let _ = writer.write_all(&bytes);
            let _ = writer.shutdown(std::net::Shutdown::Write);
        });
        let mut got = Vec::new();
        let _ = stream.set_read_timeout(Some(TIMEOUT));
        // 写完了也要传过来，不是等到超时
        (&stream).read_to_end(&mut got).map_err(|err| {
            std::io::Error::new(err.kind(), format!("收到 {} 字节：{err}", got.len()))
        })?;
        Ok::<_, std::io::Error>(got)
    });
    let _ = child.kill();
    let _ = child.wait();
    let echoed = echoed.unwrap_or_else(|err| panic!("{line}：{err}"));
    assert!(echoed == sent, "收到 {} 字节", echoed.len());
}

/// 主机 `host` 上一台 VNC 的网页：开在那台上，转到这台来看。
fn far_view(home: &Home, host: &str) {
    let desktop = Fake::new("vnc", json!({}));
    let port = format!("port={}", desktop.port);
    let source = extra("vnc").to_string_lossy().into_owned();
    let on = |args: &[&str]| home.kuai(&[&["--host", host], args].concat());
    on(&["plugin", "add", &source, "-q"]);
    on(&["plugin", "enable", "vnc", "--yes"]);
    let mut args = vec!["ssh", "host", "add", "前台", "--connect", "vnc/vnc", "-q"];
    args.extend(["--with", "host=127.0.0.1", "--with", &port]);
    on(&args);
    let opened = Opened::new(home, &["--host", host, "ssh", "connect", "前台"]);
    let now = opened.next();
    let near = now["web"]["port"].as_u64().unwrap() as u16;
    let path = now["web"]["path"].as_str().unwrap();
    assert!(fetch(near, path).1.contains("page.js"), "{now}");
    let mut screen = Socket::new(near, path);
    assert_eq!(screen.read(12), b"RFB 003.008\n");
    // 那台上的插件的日志
    let log = on(&["plugin", "log", "vnc"]);
    for part in [" · Started: vnc@", "connect.open"] {
        assert!(log.contains(part), "缺「{part}」：{log}");
    }
    drop(opened);
    home.wait("转发停了", || {
        TcpStream::connect(("127.0.0.1", near))
            .is_err()
            .then_some(())
    });
}

#[test]
fn 接入方式_docker_reach() {
    let Some(mut home) = Home::new() else { return };
    let out = stand_in_with_inside(&mut home, "docker");
    let container =
        |name: &str, state: &str| json!({ "Names": name, "Image": "nginx", "State": state });
    let listed = format!(
        "{}\n{}\n",
        container("web", "exited"),
        container("db", "running")
    );
    std::fs::write(&out, listed).unwrap();
    let inspected = |file: &str, status: &str| {
        let said = json!([{ "State": { "Status": status }, "Platform": "linux" }]);
        std::fs::write(out.with_extension(file), said.to_string()).unwrap();
    };
    inspected("inspect.out", "exited");
    inspected("started", "running");

    assert!(home.kuai(&["plugin", "reaches", "-q"]).is_empty());
    home.add("docker-reach");
    let kind = "docker-reach/docker";
    let reaches = home.json(&["plugin", "reaches"]);
    assert_eq!(reaches["reaches"][0]["fields"][0]["id"], "container");
    let options = ["plugin", "options", "docker-reach", "reach/docker"];
    let options = home.json(&[&options[..], &["container", "we"]].concat());
    assert_eq!(
        options["options"],
        json!([{ "value": "web", "detail": "nginx" }])
    );
    let add = |with: &[&str]| {
        let mut args = vec!["host", "add", "网站", "--reach", kind];
        args.extend(with.iter().flat_map(|with| ["--with", *with]));
        args.push("-q");
        home.run(&args)
    };
    let (ok, _, err) = add(&[]);
    assert!(!ok && err.contains("容器"), "{err}");
    let (ok, id, err) = add(&["container=web", "start=no"]);
    assert!(ok, "{err}");
    // 自己加的和列出来的都在；列出来的只读
    let found = "docker-reach.containers.web";
    let ids = home.wait("列出容器", || {
        let ids = home.kuai(&["host", "list", "-q"]);
        ids.contains(found).then_some(ids)
    });
    let ids: Vec<&str> = ids.lines().collect();
    assert_eq!(ids, [id.as_str(), "docker-reach.containers.db", found]);
    let err = home.fails(&["host", "set", found, "--name", "x"]);
    assert!(err.contains("由插件列出"), "{err}");
    let shown = home.json(&["host", "show", found]);
    assert_eq!(shown["source"], "docker-reach/containers");

    // 没运行的：设了不启动就说没运行，不拿 Windows 的写法再试
    let err = home.fails(&["host", "test", "网站"]);
    assert!(err.contains("容器 web 未运行"), "{err}");
    assert!(!out.with_extension("exec").exists());
    home.kuai(&["host", "set", "网站", "--with", "start=yes"]);
    let tested = home.json(&["host", "test", "网站"]);
    assert_eq!(
        (&tested["os"], &tested["supported"]),
        (&json!("Linux"), &json!(true))
    );
    let args = std::fs::read_to_string(out.with_extension("exec")).unwrap();
    assert!(args.starts_with("exec\n-i\nweb\nsh\n-c\nsh -c "), "{args}");

    // 装上、连上，在里面开会话、转发端口
    let term = home.kuai(&["--host", "网站", "session", "new", "-q"]);
    assert_eq!(
        home.kuai(&["--host", id.as_str(), "session", "list", "-q"]),
        term
    );
    assert!(home.kuai(&["session", "list", "-q"]).is_empty());
    forwarded(&home, "网站");
    far_view(&home, "网站");
    // 列出来的是同一台：认得出
    assert_eq!(home.kuai(&["--host", found, "session", "list", "-q"]), term);
    let machine = |host: &str| home.json(&["host", "show", host])["machine"].clone();
    assert!(machine(found).is_string());
    assert_eq!(machine(found), machine("网站"));
    home.kuai(&["--host", "网站", "session", "close", &term, "--yes"]);

    // 停用插件：断开，列出来的不见了，自己加的说明原因
    home.kuai(&["plugin", "disable", "docker-reach"]);
    assert_eq!(home.kuai(&["host", "list", "-q"]), id);
    let err = home.fails(&["host", "test", "网站"]);
    assert!(err.contains("未安装或未启用"), "{err}");
}

#[cfg(windows)]
#[test]
fn 接入方式_wsl_reach() {
    let Some(mut home) = Home::new() else { return };
    let out = stand_in_with_inside(&mut home, "wsl");
    std::fs::write(&out, "Ubuntu\r\nDebian\r\ndocker-desktop\r\n").unwrap();
    std::fs::write(out.with_extension("--running.out"), "Debian\r\n").unwrap();
    home.add("wsl-reach");
    let ids = home.kuai(&["plugin", "hosts", "-q"]);
    assert_eq!(ids, "wsl-reach.distros.Ubuntu\nwsl-reach.distros.Debian");
    // 没写发行版的用默认的
    home.kuai(&["host", "add", "wsl", "--reach", "wsl-reach/wsl"]);
    let term = home.kuai(&["--host", "wsl", "session", "new", "-q"]);
    let args = std::fs::read_to_string(out.with_extension("exec")).unwrap();
    assert!(
        args.starts_with("--distribution\nUbuntu\n--exec\nsh\n-c\n"),
        "{args}"
    );
    forwarded(&home, "wsl");
    home.kuai(&["--host", "wsl", "session", "close", &term, "--yes"]);
    home.kuai(&["host", "set", "wsl", "--with", "distro=Arch"]);
    let err = home.fails(&["host", "test", "wsl"]);
    assert!(err.contains("未找到发行版 Arch"), "{err}");
}

/// 一台替身的 Telnet 设备：谈好选项，问用户名、密码（`ops`、`secret`），报窗口大小，然后敲什么回什么；
/// 敲 `quit` 断开。收到的密码送到返回的那一头。
fn telnet_device() -> (u16, mpsc::Receiver<String>) {
    const IAC: u8 = 255;
    let device = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = device.local_addr().unwrap().port();
    let (tell, told) = mpsc::channel();
    let serve = move |stream: TcpStream, tell: mpsc::Sender<String>| -> std::io::Result<()> {
        let mut out = stream.try_clone()?;
        let mut bytes = BufReader::new(stream).bytes();
        // WILL ECHO、WILL SGA、DO NAWS、DO TTYPE
        out.write_all(&[
            IAC, 251, 1, IAC, 251, 3, IAC, 253, 31, IAC, 253, 24, IAC, 250, 24, 1, IAC, 240,
        ])?;
        out.write_all("车间交换机\r\nlogin: ".as_bytes())?;
        let (mut size, mut kind) = (String::new(), String::new());
        let mut line = Vec::new();
        let mut stage = 0;
        while let Some(byte) = bytes.next().transpose()? {
            let mut next = || bytes.next().unwrap_or(Ok(0));
            match byte {
                IAC => match next()? {
                    250 => {
                        let option = next()?;
                        let mut body = Vec::new();
                        while body.last_chunk() != Some(&[IAC, 240]) {
                            body.push(next()?);
                        }
                        match (option, body.as_slice()) {
                            (31, [a, b, c, d, ..]) => {
                                let cols = u16::from_be_bytes([*a, *b]);
                                size = format!("{cols}x{}", u16::from_be_bytes([*c, *d]));
                            }
                            (24, [0, name @ .., IAC, 240]) => {
                                kind = String::from_utf8_lossy(name).into_owned();
                            }
                            _ => {}
                        }
                    }
                    _ => drop(next()?),
                },
                13 => {
                    let said = String::from_utf8_lossy(&std::mem::take(&mut line)).into_owned();
                    match (stage, said.as_str()) {
                        (0, "ops") => out.write_all(b"\r\nPassword: ")?,
                        (1, _) => {
                            let _ = tell.send(said);
                            write!(out, "\r\nready {size} {kind}\r\n> ")?;
                        }
                        (_, "quit") => {
                            out.shutdown(std::net::Shutdown::Write)?;
                            return bytes.try_for_each(|byte| byte.map(drop));
                        }
                        _ => write!(out, "\r\nran {said}\r\n> ")?,
                    }
                    stage += 1;
                }
                0 => {}
                byte => {
                    if stage != 1 {
                        out.write_all(&[byte])?;
                    }
                    line.push(byte);
                }
            }
        }
        Ok(())
    };
    std::thread::spawn(move || {
        for stream in device.incoming().flatten() {
            let tell = tell.clone();
            std::thread::spawn(move || serve(stream, tell));
        }
    });
    (port, told)
}

#[test]
fn 连接方式_telnet() {
    let Some(home) = Home::new() else { return };
    let (port, passwords) = telnet_device();
    let kind = "telnet/telnet";
    let err = home.fails(&["ssh", "host", "add", "x", "--connect", kind]);
    assert!(err.contains("未找到"), "{err}");
    home.add("telnet");
    assert_eq!(home.kuai(&["plugin", "connects", "-q"]), kind);
    let kinds = home.json(&["plugin", "connects"]);
    assert_eq!(kinds["connects"][0]["views"], json!(["terminal"]));

    // 必填的没填、不认得的项；地址代好，没起名的用地址
    let add = |with: &[&str]| {
        let mut args = vec!["ssh", "host", "add", "--connect", kind, "-q"];
        args.extend(with.iter().flat_map(|with| ["--with", *with]));
        home.run(&args)
    };
    let (ok, _, err) = add(&["user=ops"]);
    assert!(!ok && err.contains("地址"), "{err}");
    let with = [
        "host=127.0.0.1",
        &format!("port={port}"),
        "user=ops",
        "password=secret",
    ];
    let (ok, id, err) = add(&with);
    assert!(ok, "{err}");
    let show = || home.json(&["ssh", "host", "show", &id]);
    let shown = show();
    let address = format!("127.0.0.1:{port}");
    assert_eq!(shown["name"], address);
    assert_eq!(shown["connect"]["address"], address);
    // 名单里没有密码，另存着
    assert!(!shown.to_string().contains("secret"), "{shown}");
    let saved = home.api("ssh.secret.list", json!({}));
    assert_eq!(saved["fields"][&id], json!(["password"]));
    // 命令行读不出来：终端里的 AI 也用得到它
    for (method, ask) in [
        (
            "ssh.secret.show",
            json!({ "host": &id, "field": "password" }),
        ),
        ("host.secret.show", json!({ "host": &id })),
    ] {
        let err = home.fails(&["api", method, &ask.to_string()]);
        assert!(err.contains("仅可在 Kuai 的界面中查看"), "{err}");
    }
    assert!(home.kuai(&["ssh", "host", "show", &id]).contains(&address));
    assert!(home.kuai(&["ssh", "host", "list"]).contains(&address));

    // 试一试：回它说的第一句
    let tested = home.json(&["ssh", "host", "test", &id]);
    assert_eq!(tested["message"], "车间交换机");

    // 连上：选项谈好、自动登录，敲的发得过去
    let term = home.kuai(&["ssh", "connect", &id, "-q"]);
    assert_eq!(passwords.recv_timeout(TIMEOUT).unwrap(), "secret");
    let screen = || home.kuai(&["session", "capture", &term]);
    let sees = |what: &str| {
        home.wait(what, || {
            let screen = screen();
            screen.contains(what).then_some(screen)
        })
    };
    let first = sees("ready ");
    assert!(first.contains("ready 120x30 XTERM-256COLOR"), "{first}");
    assert!(
        first.contains("车间交换机") && !first.contains("secret"),
        "{first}"
    );
    home.kuai(&["session", "send", &term, "show 版本", "--enter"]);
    sees("ran show 版本");
    // 终端是单独的进程，停用插件不影响：不算在「正在使用」里
    let using = home.api("plugin.using", json!({ "plugin": "telnet" }));
    assert!(!using.to_string().contains(&address), "{using}");
    home.kuai(&["plugin", "disable", "telnet"]);
    home.kuai(&["session", "send", &term, "show 接口", "--enter"]);
    sees("ran show 接口");
    home.kuai(&["plugin", "enable", "telnet", "--yes"]);
    // 那头关了：会话结束，插件那边也关了
    home.kuai(&["session", "send", &term, "quit", "--enter"]);
    let shown = home.wait("断开", || {
        let shown = home.json(&["session", "show", &term]);
        (shown["alive"] == false).then_some(shown)
    });
    assert_eq!(shown["ssh"]["reason"], Value::Null, "{shown}");
    let using = home.api("plugin.using", json!({ "plugin": "telnet" }));
    assert!(!using.to_string().contains(&address), "{using}");

    // 换了用户名还是连到那里，密码照用；换了端口要重填，写成空的是不要了。连不上的说原因
    home.kuai(&["ssh", "host", "set", &id, "--with", "user=dev"]);
    let saved = home.api("ssh.secret.list", json!({}));
    assert_eq!(saved["fields"][&id], json!(["password"]));
    home.kuai(&["ssh", "host", "set", &id, "--with", "user=ops"]);
    let gone = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = format!("port={}", gone.local_addr().unwrap().port());
    drop(gone);
    let moving = ["ssh", "host", "set", &id, "--with", &port];
    let err = home.fails(&moving);
    assert!(err.contains("「端口」已更改，请重新填写「密码」"), "{err}");
    home.kuai(&[&moving[..], &["--with", "password="]].concat());
    assert_eq!(show()["name"], address);
    let saved = home.api("ssh.secret.list", json!({}));
    assert_eq!(saved["fields"], json!({}));
    let err = home.fails(&["ssh", "connect", &id]);
    assert!(err.contains("连接被拒绝"), "{err}");
    let err = home.fails(&["ssh", "host", "test", &id]);
    assert!(err.contains("连接被拒绝"), "{err}");

    // 单独存、删密码
    let saved = home.api("ssh.secret.set", json!({ "host": &id, "secret": "again" }));
    assert_eq!(saved["items"], json!([&id]));
    let ask = json!({ "host": &id, "secret": "x", "field": "user" }).to_string();
    let err = home.fails(&["api", "ssh.secret.set", &ask]);
    assert!(err.contains("没有这一项：user"), "{err}");
    home.kuai(&["ssh", "secret", "delete", &id, "--yes"]);
    let saved = home.api("ssh.secret.list", json!({}));
    assert_eq!(saved["fields"], json!({}));

    // SSH 才有的不给，回得出原因；导出成 OpenSSH 的跳过
    let list = json!({ "host": &id, "path": "" }).to_string();
    let err = home.fails(&["ssh", "system", &id]);
    assert!(err.contains("不使用 SSH 连接"), "{err}");
    let err = home.fails(&["api", "sftp.list", &list]);
    assert!(err.contains("「Telnet」没有此视图：文件"), "{err}");
    let out = home.dir.join("config").to_string_lossy().into_owned();
    let err = home.fails(&["ssh", "export", &out]);
    assert!(err.contains("不使用 SSH 连接"), "{err}");

    // Kuai 文件里带着，删了再导入回来
    let file = home.dir.join("hosts.kuai").to_string_lossy().into_owned();
    home.kuai(&["ssh", "export", &file]);
    home.kuai(&["ssh", "host", "delete", &id, "--yes"]);
    home.kuai(&["ssh", "import", "kuai", &file]);
    let id = home.kuai(&["ssh", "host", "list", "-q"]);
    let show = || home.json(&["ssh", "host", "show", &id]);
    assert_eq!(show()["connect"]["values"]["user"], "ops");

    // 停用以后：改得了备注、分组，改不了填的，连不了
    home.kuai(&["plugin", "disable", "telnet"]);
    home.kuai(&["ssh", "host", "set", &id, "--note", "机房 2"]);
    assert_eq!(
        show()["connect"]["address"],
        format!("127.0.0.1:{}", &port[5..])
    );
    let shown = home.kuai(&["ssh", "host", "show", &id]);
    assert!(shown.contains("需要插件「telnet」"), "{shown}");
    let err = home.fails(&["ssh", "connect", &id]);
    assert!(err.contains("需要插件「telnet」"), "{err}");
    home.fails(&["ssh", "host", "set", &id, "--with", "user=x"]);
}

/// 经跳板机连：转发由替身的 ssh 做，要去的主机名只有它那边认得。
#[test]
fn 连接方式_经跳板机() {
    let Some(mut home) = Home::new() else { return };
    let ssh = stand_in(&mut home, "ssh");
    let exe = ssh.with_extension(std::env::consts::EXE_EXTENSION);
    let exe = exe.to_string_lossy().into_owned();
    home.env.push(("FR_TEST_SSH".into(), exe));
    let (port, passwords) = telnet_device();
    let desktop = Fake::new("vnc", json!({ "name": "前台" }));
    let hosts = format!(
        "switch.inner:2323=127.0.0.1:{port}\ndesk.inner:5900=127.0.0.1:{}\n",
        desktop.port
    );
    std::fs::write(ssh.with_extension("hosts"), hosts).unwrap();
    home.add("telnet");
    home.add("vnc");
    home.add("docker-shell");
    home.kuai(&["ssh", "host", "add", "跳板", "ops@jump", "-q"]);
    let add = |name: &str, kind: &str, with: &[&str]| {
        let mut args = vec!["ssh", "host", "add", name, "--connect", kind, "-q"];
        args.extend(with.iter().flat_map(|with| ["--with", *with]));
        home.run(&args)
    };
    let device = [
        "host=switch.inner",
        "port=2323",
        "user=ops",
        "password=secret",
    ];
    assert!(add("交换机", "telnet/telnet", &device).0);
    assert!(add("前台", "vnc/vnc", &["host=desk.inner"]).0);

    // 直接连的解析不了那个名字；选了跳板机的连得上，说的是主机自己的地址
    let err = home.fails(&["ssh", "host", "test", "交换机"]);
    assert!(err.contains("switch.inner:2323"), "{err}");
    home.kuai(&["ssh", "host", "set", "交换机", "--jump", "跳板"]);
    let tested = home.json(&["ssh", "host", "test", "交换机"]);
    assert_eq!(tested["message"], "车间交换机");
    let args = std::fs::read_to_string(ssh.with_extension("args")).unwrap();
    assert!(
        args.contains(":switch.inner:2323") && args.ends_with("\nops@jump"),
        "{args}"
    );

    // 最近一次的 ssh 开在哪个端口
    let latest = || {
        let args = std::fs::read_to_string(ssh.with_extension("args")).ok()?;
        args.lines().find_map(|line| {
            let (near, _) = line.strip_prefix("127.0.0.1:")?.split_once(':')?;
            near.parse::<u16>().ok()
        })
    };

    // 终端：转发跟着它起、跟着它停
    let term = home.kuai(&["ssh", "connect", "交换机", "-q"]);
    assert_eq!(passwords.recv_timeout(TIMEOUT).unwrap(), "secret");
    let screen = home.wait("ready", || {
        let screen = home.kuai(&["session", "capture", &term]);
        screen.contains("ready ").then_some(screen)
    });
    assert!(screen.contains("已连接 switch.inner:2323"), "{screen}");
    let near = latest().unwrap();
    let listening = || TcpStream::connect(("127.0.0.1", near)).is_ok();
    assert!(listening());
    home.kuai(&["session", "send", &term, "quit", "--enter"]);
    let ended = home.wait("结束", || {
        let shown = home.json(&["session", "show", &term]);
        (shown["alive"] == false).then_some(shown)
    });
    assert_eq!(ended["ssh"]["reason"], Value::Null);
    home.wait("转发停了", || (!listening()).then_some(()));

    // 分组的跳板机也算；网页视图的转发断了，在原来的端口上重连
    home.kuai(&["ssh", "group", "add", "机房", "--jump", "跳板"]);
    home.kuai(&["ssh", "host", "set", "前台", "--group", "机房"]);
    let opened = Opened::new(&home, &["ssh", "connect", "前台"]);
    let now = opened.next();
    assert_eq!(now["state"], "up", "{now}");
    let web = now["web"]["port"].as_u64().unwrap() as u16;
    let path = now["web"]["path"].as_str().unwrap().to_string();
    let hello = || Socket::new(web, &path).read(12);
    assert_eq!(hello(), b"RFB 003.008\n");
    std::fs::write(ssh.with_extension("drop"), "").unwrap();
    home.wait("断开", || {
        (!ssh.with_extension("drop").exists()).then_some(())
    });
    let was = latest().unwrap();
    std::fs::remove_file(ssh.with_extension("args")).unwrap();
    assert_eq!(home.wait("重连", latest), was);
    drop(opened);

    // 跳板机那边连不过去、跳板机登录不上，各说各的
    std::fs::write(ssh.with_extension("hosts"), "").unwrap();
    let refused = "跳板机无法连接该主机：Connection refused";
    for name in ["交换机", "前台"] {
        home.kuai(&["ssh", "host", "set", name, "--jump", "跳板"]);
        let err = home.fails(&["ssh", "host", "test", name]);
        assert!(err.contains(refused), "{err}");
        let err = home.fails(&["ssh", "connect", name]);
        assert!(err.contains(refused), "{err}");
    }
    std::fs::write(ssh.with_extension("deny"), "").unwrap();
    let err = home.fails(&["ssh", "host", "test", "交换机"]);
    assert!(err.contains("无法连接跳板机 跳板"), "{err}");
    assert!(err.contains("Permission denied"), "{err}");
    let err = home.fails(&["ssh", "connect", "交换机"]);
    assert!(err.contains("Permission denied"), "{err}");

    // 不支持的：自己选的不收，分组的不用
    assert!(add("容器", "docker-shell/docker", &["container=web"]).0);
    let err = home.fails(&["ssh", "host", "set", "容器", "--jump", "跳板"]);
    assert!(err.contains("不支持跳板机"), "{err}");
    home.kuai(&["ssh", "host", "set", "容器", "--group", "机房"]);
    let err = home.fails(&["ssh", "host", "test", "容器"]);
    assert!(!err.contains("跳板机"), "{err}");
}

/// 插件自带的假服务器（它目录里的 `test-server.js`）：头一行写出端口，后面一行一样收到的。
struct Fake {
    port: u16,
    server: std::process::Child,
    lines: Receiver<String>,
}

impl Fake {
    fn new(plugin: &str, how: Value) -> Fake {
        let mut cmd = Command::new("node");
        cmd.arg(extra(plugin).join("test-server.js"))
            .arg(how.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        let mut server = cmd.spawn().unwrap();
        let lines = lines_of(server.stdout.take().unwrap());
        let port = lines.recv_timeout(TIMEOUT).unwrap().parse().unwrap();
        Fake {
            port,
            server,
            lines,
        }
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

/// 一行一行读，读到头为止。
fn lines_of(out: impl Read + Send + 'static) -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    rx
}

#[test]
fn 连接方式_ftp() {
    let Some(home) = Home::new() else { return };
    let big: Vec<u8> = (0..3_000_000u32).map(|n| (n * 7 % 251) as u8).collect();
    home.write("site/资料/说明 书.txt", "你好");
    std::fs::write(home.dir.join("site/资料/大.bin"), &big).unwrap();
    let site = home.dir.join("site");
    let ftp = Fake::new("ftp", json!({ "root": &site, "tls": "explicit" }));
    home.add("ftp");
    let add = |name: &str, port: u16, password: &str| {
        let (port, password) = (format!("port={port}"), format!("password={password}"));
        let with = ["--with", "host=127.0.0.1", "--with", "user=ops"];
        let mut args = vec!["ssh", "host", "add", name, "--connect", "ftp/ftp", "-q"];
        args.extend(with);
        args.extend(["--with", &port, "--with", &password, "--with", "tls=none"]);
        home.kuai(&args)
    };
    let id = add("资料", ftp.port, "secret");
    let file = |args: &[&str]| home.kuai(&[&["ssh", "file"], args].concat());
    let tested = home.json(&["ssh", "host", "test", "资料"]);
    assert!(tested["message"].is_string(), "{tested}");
    // 只有文件视图，没有终端
    let err = home.fails(&["ssh", "connect", "资料"]);
    assert!(err.contains("「FTP」没有此视图：终端"), "{err}");

    // 列目录、看一项；连上了才进「最近」
    let recent = |id: &str| home.api("state.get", json!({}))["recent"][id].is_u64();
    assert!(!recent(&id), "测试连接不算");
    let listed = home.json(&["ssh", "file", "list", "资料", "/资料"]);
    assert!(recent(&id));
    assert_eq!(listed["path"], "/资料");
    let names: Vec<_> = (listed["items"].as_array().unwrap().iter())
        .map(|item| (item["name"].as_str().unwrap(), &item["size"]))
        .collect();
    assert_eq!(
        names,
        [("大.bin", &json!(big.len())), ("说明 书.txt", &json!(6))]
    );
    let can = listed["can"].to_string();
    assert!(can.contains("write") && can.contains("remove"), "{can}");
    let shown = home.json(&["ssh", "file", "stat", "资料", "/资料"]);
    assert_eq!(shown["dir"], true);
    let err = home.fails(&["ssh", "file", "stat", "资料", "/没有"]);
    assert!(err.contains("未找到"), "{err}");

    // 整个目录下载：放进已有的目录，修改时间一样
    std::fs::create_dir(home.dir.join("got")).unwrap();
    let done = home.json(&["ssh", "file", "get", "资料", "/资料", "got"]);
    assert_eq!(done["files"], 2, "{done}");
    let got = home.dir.join("got/资料");
    assert_eq!(std::fs::read(got.join("大.bin")).unwrap(), big);
    let time = |file: &Path| {
        let time = std::fs::metadata(file).unwrap().modified().unwrap();
        time.duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    };
    assert_eq!(time(&got.join("大.bin")), time(&site.join("资料/大.bin")));

    // 上传：已有的要确认，`--create` 的不盖
    let new = home.write("新.txt", "第一版");
    file(&["put", "资料", &new, "/资料"]);
    let there = site.join("资料/新.txt");
    assert_eq!(std::fs::read_to_string(&there).unwrap(), "第一版");
    assert_eq!(time(&there), time(Path::new(&new)));
    home.write("新.txt", "第二版");
    let err = home.fails(&["ssh", "file", "put", "资料", &new, "/资料"]);
    assert!(err.contains("需要确认"), "{err}");
    let err = home.fails(&["ssh", "file", "put", "资料", &new, "/资料", "--create"]);
    assert!(err.contains("目标已存在：/资料/新.txt"), "{err}");
    file(&["put", "资料", &new, "/资料", "--yes"]);
    assert_eq!(std::fs::read_to_string(&there).unwrap(), "第二版");
    let left = std::fs::read_dir(site.join("资料")).unwrap().count();
    assert_eq!(left, 3, "没留下临时文件");

    // 新建、改名、删除
    file(&["mkdir", "资料", "/旧"]);
    file(&["rename", "资料", "/资料/新.txt", "/旧/新.txt"]);
    assert!(site.join("旧/新.txt").is_file());
    let err = home.fails(&["ssh", "file", "mkdir", "资料", "/旧"]);
    assert!(err.contains("已存在"), "{err}");
    if cfg!(unix) {
        file(&["chmod", "资料", "600", "/旧/新.txt"]);
        let shown = home.json(&["ssh", "file", "stat", "资料", "/旧/新.txt"]);
        assert_eq!(shown["mode"], 0o600);
    }
    file(&["delete", "资料", "/旧", "--yes"]);
    assert!(!site.join("旧").exists());

    // 两台之间：先收到这台电脑，再交给另一台
    std::fs::create_dir(home.dir.join("other")).unwrap();
    let other = Fake::new(
        "ftp",
        json!({ "root": home.dir.join("other"), "mlsd": false, "epsv": false }),
    );
    let to = add("另一台", other.port, "secret");
    let ask = json!({
        "from": { "host": &id, "path": "/资料" },
        "to": { "host": &to, "path": "/资料" },
        "direct": true,
    });
    // 前面几行是进度
    let out = home.kuai(&["api", "sftp.copy", &ask.to_string()]);
    let done: Value = serde_json::from_str(out.lines().last().unwrap()).unwrap();
    assert_eq!(done["bytes"], big.len() + 6);
    let there = home.dir.join("other/资料/大.bin");
    assert_eq!(std::fs::read(there).unwrap(), big);
    let spool = home.dir.join(".kuai/run/spool");
    assert_eq!(std::fs::read_dir(spool).unwrap().count(), 0);
    // 客户端走了，它的连接都关了
    let using = home.api("plugin.using", json!({ "plugin": "ftp" }));
    assert_eq!(using["items"], json!([]));

    // 密码不对：没人在场的直说；在终端里就问，问来的接着用。证书不认得的给看指纹，信任过不再问
    home.kuai(&["ssh", "host", "delete", "另一台", "--yes"]);
    add("另一台", ftp.port, "错的");
    let err = home.fails(&["ssh", "file", "list", "另一台"]);
    assert!(err.contains("用户名或密码不正确"), "{err}");
    home.kuai(&["ssh", "host", "set", "另一台", "--with", "tls=explicit"]);
    let err = home.fails(&["ssh", "file", "list", "另一台"]);
    assert!(err.contains("无法验证"), "{err}");
    let term = home.kuai(&["session", "new", "-q"]);
    let sees = |what: &str| {
        home.wait(what, || {
            let screen = home.kuai(&["session", "capture", &term]);
            screen.contains(what).then_some(screen)
        })
    };
    let send = |text: &str| home.kuai(&["session", "send", &term, text, "--enter"]);
    let exe = home.exe.to_string_lossy();
    send(&format!("\"{exe}\" ssh file list 另一台"));
    let asked = sees("SHA-256");
    assert!(asked.contains("ftp.test（自签名证书）"), "{asked}");
    send("y");
    sees("用户名或密码不正确");
    send("secret");
    sees("资料/");
    // 证书记着，密码插件退出前也记着
    file(&["list", "另一台"]);

    home.kuai(&["session", "close", &term, "--yes"]);
    home.kuai(&["plugin", "disable", "ftp"]);
    let err = home.fails(&["ssh", "file", "list", "资料"]);
    assert!(err.contains("需要插件「ftp」"), "{err}");
}

/// 一条到插件网页的 WebSocket。
struct Socket(TcpStream);

impl Socket {
    fn new(port: u16, path: &str) -> Socket {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        let head = format!(
            "GET {path}ws HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
             Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
        );
        stream.write_all(head.as_bytes()).unwrap();
        let mut got = Vec::new();
        while !got.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            got.push(byte[0]);
        }
        assert!(got.starts_with(b"HTTP/1.1 101 "));
        Socket(stream)
    }

    /// 蒙版全是零：内容不变。
    fn send(&mut self, body: &[u8]) {
        let mut frame = vec![0x82, 0x80 | body.len() as u8, 0, 0, 0, 0];
        frame.extend(body);
        self.0.write_all(&frame).unwrap();
    }

    /// 收够 `size` 字节，不管分了几条。
    fn read(&mut self, size: usize) -> Vec<u8> {
        let mut got = Vec::new();
        while got.len() < size {
            let mut lead = [0; 2];
            self.0.read_exact(&mut lead).unwrap();
            assert_eq!(lead[0], 0x82, "应当还连着");
            let mut long = [0; 8];
            let size = match lead[1] {
                126 => {
                    self.0.read_exact(&mut long[6..]).unwrap();
                    u64::from_be_bytes(long)
                }
                127 => {
                    self.0.read_exact(&mut long).unwrap();
                    u64::from_be_bytes(long)
                }
                size => size.into(),
            };
            let mut body = vec![0; size as usize];
            self.0.read_exact(&mut body).unwrap();
            got.extend(body);
        }
        got
    }
}

/// 开着的 `kuai ssh connect … --json`，一行一份网页视图的样子。
struct Opened {
    child: std::process::Child,
    lines: Receiver<String>,
}

impl Opened {
    fn new(home: &Home, args: &[&str]) -> Opened {
        let mut cmd = home.command();
        cmd.args(args)
            .arg("--json")
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        let mut child = cmd.spawn().unwrap();
        let lines = lines_of(child.stdout.take().unwrap());
        Opened { child, lines }
    }

    fn next(&self) -> Value {
        let line = self.lines.recv_timeout(TIMEOUT).expect("等不到网页视图变");
        serde_json::from_str(&line).unwrap()
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// 从网页取一个文件：状态行和内容。
fn fetch(port: u16, path: &str) -> (String, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    let head = format!("GET {path} HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n");
    stream.write_all(head.as_bytes()).unwrap();
    let mut got = Vec::new();
    stream.read_to_end(&mut got).unwrap();
    let got = String::from_utf8_lossy(&got).into_owned();
    let (head, body) = got.split_once("\r\n\r\n").unwrap();
    (head.lines().next().unwrap().to_string(), body.to_string())
}

#[test]
fn 连接方式_vnc() {
    let Some(home) = Home::new() else { return };
    let desktop = Fake::new("vnc", json!({ "name": "前台" }));
    home.add("vnc");
    let port = format!("port={}", desktop.port);
    let mut args = vec!["ssh", "host", "add", "前台", "--connect", "vnc/vnc", "-q"];
    args.extend(["--with", "host=127.0.0.1", "--with", &port]);
    let id = home.kuai(&args);
    let tested = home.json(&["ssh", "host", "test", "前台"]);
    assert_eq!(tested["message"], "前台 · RFB 3.8");
    // 没有终端、文件；网页视图不能接入
    let err = home.fails(&["ssh", "connect", "前台", "--view", "terminal"]);
    assert!(err.contains("「VNC」没有此视图：终端"), "{err}");
    let err = home.fails(&["ssh", "file", "list", "前台"]);
    assert!(err.contains("「VNC」没有此视图：文件"), "{err}");
    let err = home.fails(&["ssh", "connect", "前台", "--attach"]);
    assert!(err.contains("--attach 仅用于终端"), "{err}");

    let opened = Opened::new(&home, &["ssh", "connect", "前台"]);
    let now = opened.next();
    assert_eq!(now["state"], "up", "{now}");
    let place = |now: &Value| {
        let port = now["web"]["port"].as_u64().unwrap() as u16;
        (port, now["web"]["path"].as_str().unwrap().to_string())
    };
    let (port, path) = place(&now);
    assert_eq!(now["url"], format!("http://127.0.0.1:{port}{path}"));
    let recent = &home.api("state.get", json!({}))["recent"][&id];
    assert!(recent.is_u64(), "进了「最近」");
    // 网页、noVNC 拿得到，不带那段随机字的拿不到
    let (status, page) = fetch(port, &path);
    assert!(
        status.contains("200") && page.contains("page.js"),
        "{status}\n{page}"
    );
    let (status, code) = fetch(port, &format!("{path}novnc/core/rfb.js"));
    assert!(status.contains("200") && code.contains("export default class RFB"));
    assert!(fetch(port, "/").0.contains("403"));
    let using = home.api("plugin.using", json!({ "plugin": "vnc" }));
    let shown = &using["items"][0];
    assert_eq!(
        (&shown["kind"], &shown["name"]),
        (&json!("connect"), &json!("前台"))
    );

    // 经 WebSocket 连到服务器：握手、登录、按一个键
    let mut screen = Socket::new(port, &path);
    assert_eq!(screen.read(12), b"RFB 003.008\n");
    screen.send(b"RFB 003.008\n");
    assert_eq!(screen.read(2), [1, 1]);
    screen.send(&[1]);
    assert_eq!(screen.read(4), [0; 4]);
    screen.send(&[1]);
    let init = screen.read(24 + "前台".len());
    assert_eq!(
        &init[..4],
        [320u16.to_be_bytes(), 200u16.to_be_bytes()].concat()
    );
    screen.send(&[4, 1, 0, 0, 0, 0, 0, 0x61]);
    let heard = desktop.lines.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(heard, r#"{"key":97,"down":true}"#);

    // 服务器没了：说断了；再连的说得出原因
    drop(desktop);
    let now = opened.next();
    assert_eq!(
        (&now["state"], &now["web"]["port"]),
        (&json!("down"), &json!(port))
    );
    drop(Socket::new(port, &path));
    assert_eq!(opened.next()["text"], "连接被拒绝");

    // 插件停了：网页没了；又起来了照原来的再打开，开在新的地方
    home.kuai(&["plugin", "disable", "vnc", "--yes"]);
    let now = opened.next();
    assert_eq!(
        (&now["url"], &now["text"]),
        (&Value::Null, &json!("插件已退出"))
    );
    let err = home.fails(&["ssh", "connect", "前台"]);
    assert!(err.contains("需要插件「vnc」"), "{err}");
    home.kuai(&["plugin", "enable", "vnc", "--yes"]);
    let now = opened.next();
    assert_eq!(now["state"], "up", "{now}");
    let (port, again) = place(&now);
    assert!(again != path && fetch(port, &again).0.contains("200"));
    // 头一次打开的连不上就直说
    let err = home.fails(&["ssh", "connect", "前台"]);
    assert!(err.contains("连接被拒绝"), "{err}");

    // 命令结束了，网页跟着关
    drop(opened);
    home.wait("网页关了", || {
        TcpStream::connect(("127.0.0.1", port))
            .is_err()
            .then_some(())
    });
    let using = home.api("plugin.using", json!({ "plugin": "vnc" }));
    assert_eq!(using["items"], json!([]));

    // 用 SSH 的主机没有网页
    home.kuai(&["ssh", "host", "delete", &id, "--yes"]);
    home.kuai(&["ssh", "host", "add", "前台", "ops@127.0.0.1"]);
    let err = home.fails(&["ssh", "connect", "前台", "--view", "web"]);
    assert!(err.contains("使用 SSH 连接，没有网页"), "{err}");
}

#[test]
fn 连接方式_docker_shell() {
    let Some(mut home) = Home::new() else { return };
    let out = stand_in(&mut home, "docker");
    let line = json!({ "Names": "web", "Image": "nginx", "State": "running" });
    std::fs::write(&out, format!("{line}\n")).unwrap();
    let inspected = |file: &str, status: &str| {
        let said = json!([{ "State": { "Status": status }, "Platform": "linux", "Config": { "Image": "nginx:1.29" } }]);
        std::fs::write(out.with_extension(file), said.to_string()).unwrap();
    };
    inspected("inspect.out", "exited");
    inspected("started", "running");
    home.add("docker-shell");
    // 运行着的容器自动列在远程页
    let found = "docker-shell.containers.web";
    home.wait("列出容器", || {
        let ids = home.kuai(&["ssh", "host", "list", "-q"]);
        ids.contains(found).then_some(())
    });
    let shown = home.json(&["ssh", "host", "show", found]);
    assert_eq!(shown["connect"]["address"], "web");
    let err = home.fails(&["ssh", "connect", found]);
    assert!(err.contains("容器 web 未运行"), "{err}");

    let id = home.kuai(&[
        "ssh",
        "host",
        "add",
        "网站",
        "--connect",
        "docker-shell/docker",
        "--with",
        "container=web",
        "--with",
        "start=yes",
        "--with",
        "user=app",
        "-q",
    ]);
    let tested = home.json(&["ssh", "host", "test", "网站"]);
    assert_eq!(tested["message"], "nginx:1.29");
    let term = home.kuai(&["ssh", "connect", &id, "-q"]);
    let args = std::fs::read_to_string(out.with_extension("exec")).unwrap();
    assert!(args.starts_with("exec\n-it\n--user\napp\n"), "{args}");
    home.kuai(&["session", "send", &term, "ls", "--enter"]);
    home.wait("里面答了", || {
        let screen = home.kuai(&["session", "capture", &term]);
        screen.contains("ran ls").then_some(())
    });
    home.kuai(&["session", "close", &term, "--yes"]);
}

#[test]
fn 主机来源_tailscale_hosts() {
    let Some(mut home) = Home::new() else { return };
    let out = stand_in(&mut home, "tailscale");
    let status = |state: &str, web: &str| {
        let peers = json!({
            "a": { "ID": "nWeb", "HostName": "web", "DNSName": "web.tail1.ts.net.", "OS": "linux",
                   "TailscaleIPs": [web], "Online": true, "Tags": ["tag:server"] },
            "b": { "ID": "nOld", "HostName": "old", "OS": "linux",
                   "TailscaleIPs": ["100.64.0.9"], "Online": false },
        });
        let said = json!({ "BackendState": state, "Peer": peers });
        std::fs::write(&out, said.to_string()).unwrap();
    };
    status("Running", "100.64.0.8");
    assert!(home.kuai(&["plugin", "hosts", "-q"]).is_empty());
    home.add("tailscale-hosts");
    let source = "tailscale-hosts/tailscale";
    let (web, old) = (
        "tailscale-hosts.tailscale.nWeb",
        "tailscale-hosts.tailscale.nOld",
    );
    // 启用后有客户端连着就自己列，推给它
    let listed = home.wait("列出主机", || {
        let ids = home.kuai(&["ssh", "host", "list", "-q"]);
        (!ids.is_empty()).then_some(ids)
    });
    assert_eq!(listed, format!("{old}\n{web}"));
    let args = std::fs::read_to_string(out.with_extension("args")).unwrap();
    assert_eq!(args, "status\n--json");
    let hosts = home.json(&["plugin", "hosts", source]);
    let one = &hosts["sources"][0];
    assert_eq!((&one["id"], &one["off"]), (&json!(source), &json!([old])));
    assert!(one["at"].as_str().is_some_and(|at| at.ends_with('Z')));

    // 只看设置的不去列；列的用 SSH 连，默认用户名、密钥用得上
    std::fs::remove_file(out.with_extension("args")).unwrap();
    let got = home.api("plugin.hosts.get", json!({ "hosts": source }));
    let one = &got["sources"][0];
    assert!(one["at"].as_u64().unwrap() > 1_700_000_000, "{got}");
    assert_eq!(one["login"], true, "{got}");
    assert!(!out.with_extension("args").exists());

    // 默认用户名、来源的设置
    home.kuai(&["plugin", "hosts", source, "--user", "root", "tag=server"]);
    let shown = home.json(&["ssh", "host", "show", "web"]);
    assert_eq!(shown["destination"], "root@100.64.0.8");
    assert_eq!(home.kuai(&["ssh", "host", "list", "-q"]), web);

    // 只读；另存为自己的才能改
    let err = home.fails(&["ssh", "host", "set", web, "--name", "x"]);
    assert!(err.contains("由插件列出"), "{err}");
    let mut host = shown.clone();
    host["id"] = json!("h1");
    let op = json!([{ "op": "put_host", "host": host }]);
    home.api("state.apply", json!({ "ops": op }));
    home.kuai(&["ssh", "host", "set", "h1", "--name", "我的"]);

    // 存着的口令：换了默认密钥就不作数，不进同步
    let synced = || home.api("sync.status", json!({}))["digests"]["ssh"].clone();
    let before = synced();
    home.api("ssh.secret.set", json!({ "host": web, "secret": "s3cret" }));
    let saved = || home.api("ssh.secret.list", json!({}))["items"].clone();
    assert_eq!(saved(), json!([web]));
    assert_eq!(synced(), before);
    home.kuai(&["ssh", "key", "new", "work"]);
    home.kuai(&["plugin", "hosts", source, "--key", "work"]);
    assert!(home.json(&["ssh", "host", "show", web])["key"].is_string());
    assert_eq!(saved(), json!([]));
    home.api("ssh.secret.set", json!({ "host": web, "secret": "s3cret" }));

    // 列不成的留着上次的，写明原因
    status("Stopped", "100.64.0.8");
    let err = home.fails(&["plugin", "hosts", source]);
    assert!(err.contains("Tailscale 未连接"), "{err}");
    assert!(home.kuai(&["ssh", "host", "list", "-q"]).contains(web));

    // 停用就不见了，自己另存的还在；名单文件里没有它。存着的密码等卸载才删
    home.kuai(&["plugin", "disable", "tailscale-hosts"]);
    assert_eq!(home.kuai(&["ssh", "host", "list", "-q"]), "h1");
    let kept = std::fs::read_to_string(home.dir.join("kuai/workspaces.json"));
    assert!(!kept.unwrap().contains(web));
    status("Running", "100.64.0.88");
    home.kuai(&["plugin", "enable", "tailscale-hosts", "--yes"]);
    home.kuai(&["plugin", "hosts"]);
    let shown = home.json(&["ssh", "host", "show", web]);
    assert_eq!(shown["destination"], "root@100.64.0.88");
    assert_eq!(saved(), json!([web]));
    home.kuai(&["plugin", "remove", "tailscale-hosts", "--yes"]);
    home.add("tailscale-hosts");
    home.kuai(&["plugin", "hosts"]);
    assert_eq!(saved(), json!([]));
}

/// 命令行做完就断开：启用后没有客户端连着也去列，停用后头一次看就没有了。
#[test]
fn 主机来源_启用停用时没有别的客户端连着() {
    let Some(mut home) = Home::new() else { return };
    let out = stand_in(&mut home, "tailscale");
    let peers = json!({ "a": { "ID": "nWeb", "HostName": "web", "TailscaleIPs": ["100.64.0.8"], "Online": true } });
    let said = json!({ "BackendState": "Running", "Peer": peers });
    std::fs::write(&out, said.to_string()).unwrap();
    let asked = out.with_extension("args");
    home.add("tailscale-hosts");
    for round in 0..4 {
        if round > 0 {
            home.kuai(&["plugin", "enable", "tailscale-hosts", "--yes"]);
        }
        // 不连 kuaid，只看它问没问 tailscale
        home.wait("去列", || asked.exists().then_some(()));
        home.wait("列出主机", || {
            (home.kuai(&["ssh", "host", "list", "-q"]) == "tailscale-hosts.tailscale.nWeb")
                .then_some(())
        });
        home.kuai(&["plugin", "disable", "tailscale-hosts"]);
        assert_eq!(home.kuai(&["ssh", "host", "list", "-q"]), "");
        let _ = std::fs::remove_file(&asked);
    }
    // 重启后头一份名单里就写着有这个来源，不等它列出来
    home.kuai(&["plugin", "enable", "tailscale-hosts", "--yes"]);
    home.stop();
    let first = home.api("state.get", json!({}));
    let id = &first["found"][0]["id"];
    assert_eq!(id, "tailscale-hosts/tailscale", "{first}");
}

/// `.kuai` 里的文件（日志、收发记录、设置）都没有这几个密码。
fn not_kept(home: &Home, secrets: &[&str]) {
    let mut dirs = vec![home.dir.join(".kuai")];
    while let Some(dir) = dirs.pop() {
        for one in std::fs::read_dir(dir).unwrap().flatten() {
            let path = one.path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            // 程序文件里有的是这个测试自己写的字
            if path.metadata().is_ok_and(|meta| meta.len() > 8 << 20) {
                continue;
            }
            let text = std::fs::read(&path).unwrap_or_default();
            let text = String::from_utf8_lossy(&text);
            for secret in secrets {
                assert!(!text.contains(secret), "{} 里有 {secret}", path.display());
            }
        }
    }
}

/// 跳板机、连接方式、通知渠道的密码都从 KeePassXC 取：用时才取，锁着、没有的说得出原因，哪里都不留。
#[test]
fn 密钥来源_keepassxc() {
    let Some(mut home) = Home::new() else { return };
    let cli = stand_in(&mut home, "keepassxc-cli");
    let ssh = stand_in(&mut home, "ssh");
    let exe = ssh.with_extension(std::env::consts::EXE_EXTENSION);
    let exe = exe.to_string_lossy().into_owned();
    home.env.push(("FR_TEST_SSH".into(), exe));
    std::fs::write(cli.with_extension("password"), "main-word").unwrap();
    let entries = "机房/跳板=pw-jump-1\n机房/交换机=pw-switch-1\nntfy=pw-token-1\n";
    std::fs::write(cli.with_extension("entries"), entries).unwrap();
    let (port, passwords) = telnet_device();
    let near = format!("switch.inner:2323=127.0.0.1:{port}\n");
    std::fs::write(ssh.with_extension("hosts"), near).unwrap();
    std::fs::write(ssh.with_extension("password"), "pw-jump-1").unwrap();

    // 没装的不收：写错了当场就知道
    home.add("telnet");
    let jump = ["跳板", "ops@jump", "--password-auth", "yes", "-q"];
    home.kuai(&[&["ssh", "host", "add"][..], &jump].concat());
    let from = |host: &'static str, name: &'static str| {
        [
            "ssh",
            "secret",
            "set",
            host,
            "--from",
            "keepassxc/db",
            "--name",
            name,
        ]
    };
    let err = home.fails(&from("跳板", "机房/跳板"));
    assert!(err.contains("未找到密钥来源 keepassxc/db"), "{err}");

    let source = extra("keepassxc");
    home.kuai(&["plugin", "dev", &source.to_string_lossy()]);
    assert_eq!(home.kuai(&["plugin", "secrets", "-q"]), "keepassxc/db");
    let file = format!("file={}", home.write("a.kdbx", ""));
    home.kuai(&["plugin", "config", "keepassxc", &file]);
    // 主密码没存：问他；这里没人答
    let list = ["plugin", "secrets", "keepassxc/db", "机房"];
    let err = home.fails(&list);
    assert!(
        err.contains("解锁 KeePassXC") && err.contains("已取消"),
        "{err}"
    );

    home.kuai(&from("跳板", "机房/跳板"));
    let switch = r#"password={"from":"keepassxc/db","name":"机房/交换机"}"#;
    let more = ["--jump", "跳板", "-q"];
    let with = ["host=switch.inner", "port=2323", "user=ops", switch];
    let mut args = vec!["ssh", "host", "add", "交换机", "--connect", "telnet/telnet"];
    args.extend(with.iter().flat_map(|with| ["--with", *with]));
    args.extend(more);
    let id = home.kuai(&args);
    // 从哪取的看得到，跳板机的和插件连的都是
    let shown = home.kuai(&["ssh", "host", "show", "跳板"]);
    assert!(shown.contains("取自 keepassxc/db：机房/跳板"), "{shown}");
    let shown = home.kuai(&["ssh", "host", "show", "交换机"]);
    assert!(
        shown.contains("password=取自 keepassxc/db：机房/交换机"),
        "{shown}"
    );
    let saved = home.json(&["ssh", "secret", "list"]);
    let one = json!({ "from": "keepassxc/db", "name": "机房/交换机" });
    assert_eq!(saved["refs"][&id], json!({ "password": one }), "{saved}");
    let listed = home.kuai(&["ssh", "secret", "list"]);
    assert_eq!(listed.matches("取自 keepassxc/db").count(), 2, "{listed}");

    // 沿路要的第一个就取不到：说的是取不到，不是「登录被拒绝」
    let test = ["ssh", "host", "test", "交换机"];
    let err = home.fails(&test);
    assert!(err.contains("无法从「KeePassXC」获取密码：已取消"), "{err}");
    let config = |input: &str| {
        let (ok, _, err) = home.typed(&["plugin", "config", "keepassxc", "password"], input);
        assert!(ok, "{err}");
    };
    config("wrong-word\n");
    let err = home.fails(&test);
    assert!(err.contains("主密码或密钥文件不正确"), "{err}");
    config("main-word\n");
    let names = home.kuai(&[&list[..], &["-q"]].concat());
    assert_eq!(names, "机房/跳板\n机房/交换机");

    // 取得到：两台都登录上了
    let tested = home.json(&test);
    assert_eq!(tested["message"], "车间交换机");
    home.kuai(&["ssh", "connect", "交换机", "-q"]);
    assert_eq!(passwords.recv_timeout(TIMEOUT).unwrap(), "pw-switch-1");

    // 那一条没有了：哪一台的都说得清楚，终端里也是
    let entries = |text: &str| std::fs::write(cli.with_extension("entries"), text).unwrap();
    entries("机房/跳板=pw-jump-1\n");
    let err = home.fails(&test);
    assert!(err.contains("未找到条目 机房/交换机"), "{err}");
    entries("机房/交换机=pw-switch-1\n");
    let gone = "无法从「KeePassXC」获取密码：未找到条目 机房/跳板";
    let err = home.fails(&test);
    assert!(
        err.contains(&format!("无法连接跳板机 跳板：{gone}")),
        "{err}"
    );
    let err = home.fails(&["ssh", "connect", "交换机"]);
    assert!(
        err.contains(gone) && !err.contains("Permission denied"),
        "{err}"
    );
    entries("ntfy=pw-token-1\n");

    // 通知渠道的令牌；填的地方只看得到从哪取
    home.add("ntfy");
    home.add("disk-watch");
    let server = Server::new(|_| (200, json!({ "id": "x", "event": "message" })));
    let at = format!("server={}", server.url);
    let token = r#"token={"from":"keepassxc/db","name":"ntfy"}"#;
    let add = [
        "notify",
        "add",
        "ntfy",
        "topic=demo",
        &at,
        token,
        "--on",
        "disk-watch/unreadable",
        "-q",
    ];
    let sent = home.kuai(&add);
    home.kuai(&["notify", "test", &sent]);
    let asked = server.next("测试通知");
    assert!(
        asked.headers.contains("authorization: bearer pw-token-1"),
        "{}",
        asked.headers
    );
    let board = home.json(&["notify", "list"]);
    let one = json!({ "from": "keepassxc/db", "name": "ntfy" });
    assert_eq!(board["destinations"][0]["values"]["token"], one, "{board}");

    // 日志、收发记录、设置里都没有取来的密码
    let log = home.kuai(&["plugin", "log", "keepassxc"]);
    assert!(
        log.contains("secret.get") && log.contains(r#""value":"***""#),
        "{log}"
    );
    not_kept(&home, &["pw-jump-1", "pw-switch-1", "pw-token-1"]);

    // 没人在场、又锁着：不等人，不重试，写明要解锁。通知照填错的位置来，和这台电脑的磁盘满不满没关系
    home.kuai(&["plugin", "config", "keepassxc", "password="]);
    let nowhere = format!("paths={}", home.dir.join("没有这个目录").display());
    home.kuai(&["plugin", "config", "disk-watch", &nowhere]);
    home.wait("没发出去", || {
        let board = home.kuai(&["notify", "list"]);
        board.contains("需要解锁「KeePassXC」").then_some(())
    });
}

/// 插件设置里的密码从 1Password 取；自己是来源的插件不能再向来源取。
#[test]
fn 密钥来源_onepassword() {
    let Some(mut home) = Home::new() else { return };
    let op = stand_in(&mut home, "op");
    std::fs::write(
        op.with_extension("entries"),
        "op://Work/Kit/password=pw-kit-1\n",
    )
    .unwrap();
    let items = json!([
        { "id": "i1", "title": "Kit", "vault": { "id": "v1", "name": "Work" }, "category": "LOGIN" },
    ]);
    std::fs::write(op.with_extension("items"), items.to_string()).unwrap();
    home.add("onepassword");
    let (ok, _, err) = home.typed(&["plugin", "config", "onepassword", "token"], "ops_ok\n");
    assert!(ok, "{err}");
    let found = home.json(&["plugin", "secrets", "onepassword/op", "kit"]);
    let item = json!({ "name": "op://Work/Kit/password", "label": "Kit", "detail": "Work" });
    assert_eq!(found["items"], json!([item]));
    let err = home.fails(&["plugin", "secrets", "onepassword/none"]);
    assert!(err.contains("未找到密钥来源 onepassword/none"), "{err}");

    home.write("kit/plugin.toml", KIT.0);
    home.write("kit/main.js", KIT.1);
    std::fs::copy(repo("plugins/sdk/kuai.js"), home.dir.join("kit/kuai.js")).unwrap();
    home.kuai(&["plugin", "dev", "kit"]);
    let from = |name: &str| format!(r#"token={{"from":"onepassword/op","name":"{name}"}}"#);
    let kit = from("op://Work/Kit/password");
    home.kuai(&["plugin", "config", "kit", &kit]);
    let shown = home.kuai(&["plugin", "config", "kit"]);
    assert!(
        shown.contains("取自 onepassword/op：op://Work/Kit/password"),
        "{shown}"
    );
    // 起它时、问它选项时，给的都是取来的
    let options = [
        "plugin", "options", "kit", "setting", "project", "setting", "-q",
    ];
    assert_eq!(home.kuai(&options), "setting project pw-kit-1 pw-kit-1");
    // 它把密码写进报错、日志，也遮得掉
    let err = home.fails(&["plugin", "run", "kit/leak", "--repo", "."]);
    assert!(err.contains("登录失败 ***"), "{err}");
    not_kept(&home, &["pw-kit-1"]);

    // 改了地址要重填：写着引用的也是
    let err = home.fails(&["plugin", "config", "kit", "server=https://b.example"]);
    assert!(err.contains("请重新填写「token」"), "{err}");
    // 取不到的起不来，写明原因
    home.kuai(&["plugin", "config", "kit", &from("op://Work/None/password")]);
    let err = home.fails(&["plugin", "run", "kit/who", "--repo", "."]);
    assert!(
        err.contains("无法从「1Password」获取密码：item not found"),
        "{err}"
    );

    let err = home.fails(&["plugin", "config", "onepassword", &kit]);
    assert!(err.contains("不能取自密钥来源"), "{err}");
}

#[test]
fn 通知渠道_ntfy() {
    let Some(home) = Home::new() else { return };
    home.add("ntfy");
    let server = Server::new(|asked| match asked.body["topic"].as_str() {
        Some("closed") => (403, json!({ "code": 40301, "error": "forbidden" })),
        // 地址写错了，那头是别的服务
        Some("other") => (200, json!({ "ok": true })),
        _ => (200, json!({ "id": "x", "event": "message" })),
    });
    let at = format!("server={}", server.url);
    let id = home.kuai(&[
        "notify",
        "add",
        "ntfy",
        "topic=demo",
        &at,
        "token=s3cret",
        "-q",
    ]);
    home.kuai(&["notify", "test", &id]);
    let asked = server.next("测试通知");
    assert_eq!(asked.line, "POST /");
    assert!(asked.headers.contains("authorization: bearer s3cret"));
    assert_eq!(asked.body["topic"], "demo");
    for key in ["title", "message"] {
        assert!(!asked.body[key].as_str().unwrap().is_empty(), "{key}");
    }
    assert!(asked.body["priority"].is_number());
    // 密码类的不写出来
    let listed = home.kuai(&["notify", "list", "--json"]);
    assert!(!listed.contains("s3cret"), "{listed}");
    // 一条都不剩时文件也没了
    let kept =
        |name: &str| std::fs::read_to_string(home.dir.join(".kuai").join(name)).unwrap_or_default();
    assert!(kept("notify.json").contains("demo") && !kept("notify.json").contains("s3cret"));
    assert!(kept("plugin-secrets.json").contains("s3cret"));
    // 对方不收的，原因要看得到
    home.kuai(&["notify", "set", &id, "topic=closed"]);
    let err = home.fails(&["notify", "test", &id]);
    assert!(err.contains("HTTP 403 forbidden"), "{err}");
    home.kuai(&["notify", "set", &id, "topic=other"]);
    let err = home.fails(&["notify", "test", &id]);
    assert!(err.contains("不是 ntfy 服务器"), "{err}");
    // 删之前先问
    let err = home.fails(&["notify", "remove", &id]);
    assert!(err.contains("--yes") && err.contains("ntfy"), "{err}");
    assert!(kept("notify.json").contains("other"));
    home.kuai(&["notify", "remove", &id, "--yes"]);
    assert!(!kept("notify.json").contains("other"));
    assert!(!kept("plugin-secrets.json").contains("s3cret"));
}

#[test]
fn 通知类型_订阅_常驻_disk_watch() {
    let Some(home) = Home::new() else { return };
    home.add("disk-watch");
    let hook = Server::new(|_| (200, json!({})));
    let url = format!("url={}/hook", hook.url);
    home.kuai(&["notify", "add", "webhook", &url, "--on", "disk-watch/low"]);
    // 随便哪个盘都用了 1% 以上；改了设置，插件重起，起来就看一次
    home.kuai(&["plugin", "config", "disk-watch", "percent=1"]);
    let told = hook.next("磁盘将满").body;
    assert_eq!(told["kind"], "disk-watch/low", "{told}");
    let text = told["title"].as_str().unwrap();
    assert!(text.contains("已用 ") && text.ends_with('%'), "{told}");
    assert!(
        told["text"].as_str().unwrap().starts_with("剩余 "),
        "{told}"
    );

    // 订阅着「定时任务未能运行」：马上再看一次，写上是哪个任务。仓库没了，任务起不来
    let gone = home.dir.join("gone");
    std::fs::create_dir_all(&gone).unwrap();
    home.kuai(&[
        "task",
        "add",
        "--name",
        "夜间构建",
        "--repo",
        &gone.to_string_lossy(),
        "--command",
        "echo",
        "--prompt",
        "hi",
    ]);
    std::fs::remove_dir_all(&gone).unwrap();
    // 同一类两秒内再报的不收
    std::thread::sleep(Duration::from_secs(2));
    let _ = home.run(&["task", "run", "夜间构建"]);
    let told = hook.next("任务没跑成以后的磁盘将满").body;
    assert!(
        (told["text"].as_str().unwrap()).contains("任务「夜间构建」刚才没有运行成功"),
        "{told}"
    );
    // 它报的时候还问了有哪些会话
    assert!(!home.log().contains("没问到会话"));
}

#[test]
fn 触发器_http_trigger() {
    let Some(home) = Home::new() else { return };
    home.add("http-trigger");
    let port = listener().local_addr().unwrap().port();
    let add = |name: &str, path: &str| {
        let with = format!("path={path}");
        home.kuai(&[
            "task",
            "add",
            "--name",
            name,
            "--repo",
            "-",
            "--command",
            "echo",
            "--prompt",
            "built",
            "--on",
            "http",
            "--with",
            &with,
            "--enabled",
            "yes",
        ])
    };
    home.kuai(&[
        "plugin",
        "config",
        "http-trigger",
        "token=s3cret",
        &format!("port={port}"),
    ]);
    add("构建", "/build/");
    home.wait("端口开了", || request(port, "POST /other", "s3cret"));
    assert_eq!(request(port, "POST /other", "s3cret"), Some(404));
    assert_eq!(request(port, "POST /build", "wrong"), Some(401));
    assert_eq!(request(port, "POST /build", "s3cret"), Some(202));
    let run = home.wait("任务运行了", || {
        let runs = home.json(&["task", "runs", "构建"]);
        (runs["items"].as_array().unwrap().iter())
            .find(|run| run["cause"].is_string())
            .cloned()
    });
    assert_eq!(run["cause"], "POST /build", "{run}");
    let shown = home.kuai(&["task", "runs", "构建"]);
    assert!(shown.contains("POST /build"), "{shown}");
    let runs = home.json(&["task", "runs"]);
    assert_eq!(
        runs["items"].as_array().unwrap().len(),
        1,
        "口令不对的不运行"
    );

    // 叫停常驻进程：插件跟着退出，端口放开
    home.stop();
    home.wait("端口放开", || {
        TcpListener::bind(("127.0.0.1", port)).ok()
    });
}

/// 替身的 `pi`：认得插件用到的参数、按键，画得出那几种画面。不带会话号起来就有一轮对话；说一句答一句，
/// 「慢慢来」一直干活，「问我」弹一个菜单。
const FAKE_PI: &str = r#"
const fs = require("node:fs"), path = require("node:path"), crypto = require("node:crypto");
const args = process.argv.slice(2);
const value = (name) => (args.includes(name) ? args[args.indexOf(name) + 1] : "");
if (args.includes("--version")) return console.log("1.2.0");
if (args.includes("--list-models")) return console.log("provider  model  context  output  thinking\nacme  big  200K  32K  yes\nacme  small  8K  4K  yes");
const EFFORTS = ["off", "minimal", "low", "medium", "high"], MODELS = ["big", "small"], MENU = ["继续", "停下"];

// 记录：说第一句话之前不写文件；--session、--session-id 指着已有的就接着写
const cwd = process.cwd(), id = value("--session-id") || crypto.randomUUID();
const dir = path.join(process.env.PI_CODING_AGENT_DIR, "sessions", `--${cwd.replace(/^[/\\]/, "").replace(/[/\\:]/g, "-")}--`);
fs.mkdirSync(dir, { recursive: true });
const now = () => new Date().toISOString();
const line = (entry) => JSON.stringify({ timestamp: now(), ...entry }) + "\n";
const own = fs.readdirSync(dir).find((name) => name.endsWith(`_${id}.jsonl`));
const file = value("--session") || path.join(dir, own ?? `${now().replace(/[:.]/g, "-")}_${id}.jsonl`);
const kept = fs.existsSync(file);
let last = kept ? JSON.parse(fs.readFileSync(file, "utf8").trim().split("\n").at(-1)).id : null;
const put = (entry) => {
  if (!fs.existsSync(file)) fs.writeFileSync(file, line({ type: "session", version: 3, id, cwd }));
  const own = crypto.randomUUID();
  fs.appendFileSync(file, line({ id: own, parentId: last, ...entry }));
  last = own;
};
const text = (text) => ({ type: "text", text });
const picture = (data) => ({ type: "image", data, mimeType: "image/png" });
const say = (role, content, more) => put({ type: "message", message: { role, content, ...more } });
const answer = (words) => say("assistant", [text(words)], { stopReason: "stop" });

let model = value("--model").split("/").at(-1) || "big", effort = value("--thinking") || "low";
let draft = "", pasting = false, busy = false, panel = null, menu = null;
const begin = () => {
  if (fs.existsSync(file)) return;
  put({ type: "model_change", provider: "acme", modelId: model });
  put({ type: "thinking_level_change", thinkingLevel: effort });
};
const submit = (words) => {
  draft = "";
  if (words === "/model") return void (panel = MODELS.indexOf(model));
  begin();
  say("user", [text(words)]);
  if (words === "慢慢来") busy = true;
  else if (words === "问我") menu = 0;
  else answer(`收到：${words}`);
};
const step = (at, key, count) => Math.min(Math.max(at + ({ "\x1b[A": -1, "\x1b[B": 1 }[key] ?? 0), 0), count - 1);
const press = (key) => {
  if (key === "\x03") process.exit(0);
  if (/^\x1b\[20[01]~$/.test(key)) return void (pasting = key === "\x1b[200~");
  if (pasting) return void (draft += key.replace("\r", "\n"));
  if (panel !== null) {
    panel = step(panel, key, MODELS.length);
    if (key === "\r") put({ type: "model_change", provider: "acme", modelId: (model = MODELS[panel]) });
    if (key === "\r" || key === "\x1b") panel = null;
  } else if (menu !== null) {
    menu = step(menu, key, MENU.length);
    if (key === "\r") answer(`选了：${MENU[menu]}`);
    if (key === "\r" || key === "\x1b") menu = null;
  } else if (key === "\x1b[Z") {
    effort = EFFORTS[(EFFORTS.indexOf(effort) + 1) % EFFORTS.length];
    put({ type: "thinking_level_change", thinkingLevel: effort });
  } else if (key === "\x1b" && busy) {
    busy = false;
    say("assistant", [], { stopReason: "aborted" });
  } else if (key === "\x15") draft = "";
  else if (key === "\r") draft && submit(draft);
  else if (key >= " ") draft += key;
};

const rule = () => "─".repeat(process.stdout.columns), faint = (text) => `\x1b[2m${text}\x1b[0m`;
const body = () => {
  if (panel !== null) return [rule(), "", ">", "", ...MODELS.map((one, at) => `${at === panel ? "→" : " "} ${one === model ? "✓" : " "} ${one} [acme]`), "", faint("  Enter to select · Escape/Ctrl+C to cancel")];
  if (menu !== null) return [rule(), "", " 要继续吗？", "", ...MENU.map((one, at) => ` ${at === menu ? "→" : " "} ${one}`), "", faint(" ↑↓ navigate  enter select  escape/ctrl+c cancel"), ""];
  return [busy ? `── ⠋ Working ${"─".repeat(40)}` : rule(), ...draft.split("\n")];
};
const draw = () => process.stdout.write("\x1b[H\x1b[2J" + [...body(), rule(), cwd, `$0.000 0.0%/200k (auto)   ${model} • ${effort}`].join("\r\n"));

if (args.includes("--")) submit(args.slice(args.indexOf("--") + 1).join(" "));
else if (!kept && !value("--session-id")) {
  begin();
  say("user", [text("跑一下 <script>alert(1)</script>"), picture("AAEC")]);
  say("assistant", [["c1", "bash", { command: "echo built" }], ["c2", "read", { path: "shot.png" }]].map(([id, name, args]) => ({ type: "toolCall", id, name, arguments: args })), { stopReason: "toolUse" });
  say("toolResult", [text("built\n")], { toolCallId: "c1", isError: false });
  say("toolResult", [text("Read image file [image/png]"), picture("AwQF")], { toolCallId: "c2", isError: false });
  answer("**好了**");
}
process.stdout.write("\x1b[?1049h\x1b[?2004h");
draw();
process.stdout.on("resize", draw);
process.stdin.setRawMode(true);
process.stdin.setEncoding("utf8");
process.stdin.on("data", (data) => {
  for (const key of data.match(/\x1b\[\d*[~A-Z]|[^]/g)) press(key);
  draw();
});
"#;

/// 替身的 AI 程序：把 `script` 照 npm 装命令 `name` 的样子放进主目录的 `bin`，回运行它的命令。
fn fake_program(home: &mut Home, name: &str, script: &str) -> String {
    let script = home.write(&format!("bin/node_modules/fake-{name}/cli.js"), script);
    home.write(
        &format!("bin/node_modules/fake-{name}/package.json"),
        &json!({ "name": format!("fake-{name}"), "bin": { name: "cli.js" } }).to_string(),
    );
    let command = match cfg!(windows) {
        true => home.write(
            &format!("bin/{name}.cmd"),
            &format!("@node \"{script}\" %*\r\n"),
        ),
        false => home.write(
            &format!("bin/{name}"),
            &format!("#!/bin/sh\nexec node '{script}' \"$@\"\n"),
        ),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    bin_first(home);
    command
}

/// 主目录的 `bin` 放在 `PATH` 最前面。插件自己也运行外面的程序：找到的要是替身，不是这台机器上装的。
fn bin_first(home: &mut Home) {
    let mut dirs = vec![home.dir.join("bin")];
    dirs.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let dirs = std::env::join_paths(dirs).unwrap();
    let dirs = dirs.to_string_lossy().into_owned();
    for name in ["PATH", "FR_TEST_PATH"] {
        home.env.retain(|(other, _)| other != name);
        home.env.push((name.to_string(), dirs.clone()));
    }
}

/// 装好替身的 `pi` 和它的插件：用 `command` 运行，在 `code` 目录里。只能照 `command` 运行：Windows 上终端的
/// `PATH` 是照系统的重新拼的，光写 `pi` 会起到装着的那个真的。
struct Pi {
    home: Home,
    command: String,
    code: String,
}

impl Pi {
    fn new() -> Option<Pi> {
        Home::new().map(Pi::at)
    }

    fn at(mut home: Home) -> Pi {
        let command = fake_program(&mut home, "pi", FAKE_PI);
        let dir = |name: &str| home.dir.join(name).to_string_lossy().into_owned();
        let (default, code) = (dir("pi-home"), dir("code"));
        std::fs::create_dir_all(&code).unwrap();
        home.env.push(("PI_CODING_AGENT_DIR".into(), default));
        Pi {
            home,
            command,
            code,
        }
    }

    /// 加一个运行替身的预设 `work`；`home` 是「配置目录」，空的不填。
    fn preset(&self, home: &str) {
        let args = ["--name", "work", "--command", &self.command, "--home", home];
        self.home.kuai(&[&["preset", "add"], &args[..]].concat());
    }

    /// 新建对话，回会话的编号。`more` 盖在上面。
    fn open(&self, key: &str, more: Value) -> String {
        let mut ask =
            json!({ "agent": "pi", "command": self.command, "cwd": self.code, "key": key });
        for (name, value) in more.as_object().unwrap() {
            ask[name] = value.clone();
        }
        let opened = self.home.api("chat.open", ask);
        let term = opened["id"].as_str().unwrap().to_string();
        self.home.talking(&term, "idle");
        term
    }

    /// 对话里的各条。
    fn items(&self, term: &str) -> Vec<Value> {
        let ask = json!({ "id": term, "before": 1000, "limit": 1000 });
        let found = self.home.api("chat.history", ask);
        found["items"].as_array().unwrap().clone()
    }

    fn send(&self, term: &str, text: &str) {
        (self.home).api("chat.send", json!({ "id": term, "text": text }));
    }

    /// 等到有一条回答带着 `part`，回它整条。
    fn said(&self, term: &str, part: &str) -> String {
        self.home.wait(part, || {
            let items = self.items(term);
            let mut said = (items.iter())
                .filter(|item| item["kind"] == "assistant")
                .filter_map(|item| item["text"].as_str());
            said.find(|text| text.contains(part)).map(str::to_string)
        })
    }

    /// 对话开头那一轮里的图（人附的、它读出来的）的编号。
    fn images(&self, term: &str) -> Vec<Value> {
        let items = self.items(term);
        let ids = items.iter().map(|item| item["images"][0]["id"].clone());
        let ids: Vec<Value> = ids.filter(|id| !id.is_null()).collect();
        assert_eq!(ids.len(), 2, "{items:?}");
        ids
    }

    /// 那两张图取得到。
    fn shows(&self, term: &str, images: &[Value]) {
        for (id, want) in images.iter().zip([[0, 1, 2], [3, 4, 5]]) {
            let file = self.home.dir.join("picture");
            let ask = json!({ "id": term, "image": id }).to_string();
            let to = file.to_string_lossy();
            let got = (self.home).kuai(&["api", "chat.image", &ask, "--output", &to, "--yes"]);
            assert!(got.contains("image/png"), "{got}");
            assert_eq!(std::fs::read(&file).unwrap(), want);
        }
    }
}

#[test]
fn 自带程序_会话_画面_pi_和导出_export_html() {
    let Some(pi) = Pi::new() else { return };
    let Pi {
        home,
        command,
        code,
    } = &pi;
    home.add("export-html");

    // 终端里起它：认出是哪家程序、连上对话、停在输入框上
    let term = home.kuai(&["session", "new", "--cwd", code, "-q", "--", command]);
    let session = home.talking(&term, "idle");
    assert_eq!(session["talk"]["agent"], "pi", "{session}");
    // 能选的模型是它问替身问来的
    assert_eq!(home.kuai(&["models", "pi", "-q"]), "acme/big\nacme/small");
    // 对话里说一句：kuaid 照插件认的画面写进输入框、核对、回车，回答从记录里读出来
    let said = home.kuai(&[
        "session",
        "send",
        &term,
        "再跑一次",
        "--wait",
        "--timeout",
        "30s",
    ]);
    assert!(said.contains("收到：再跑一次"), "{said}");

    // 导出成网页：里面的字全都转义过
    let formats = home.kuai(&["session", "formats", "-q"]);
    assert!(
        formats.lines().any(|id| id == "export-html/html"),
        "{formats}"
    );
    let page = |args: &[&str]| {
        let mut args = args.to_vec();
        args.extend(["--format", "export-html/html"]);
        let page = home.kuai(&args);
        for part in [
            "跑一下 &#60;script&#62;alert(1)&#60;/script&#62;",
            "echo built",
            "<strong>好了</strong>",
            "收到：再跑一次",
        ] {
            assert!(page.contains(part), "没有 {part}：{page}");
        }
        assert!(!page.contains("<script"), "{page}");
        assert!(page.starts_with("<!doctype html>"), "{page}");
    };
    page(&["session", "export", &term]);
    // 已经有的文件先问再盖
    let to = home.write("报告.html", "原来的");
    let read = || std::fs::read_to_string(&to).unwrap();
    let html = ["--format", "export-html/html", "-o", &to];
    let export = [&["session", "export", term.as_str()][..], &html].concat();
    let err = home.fails(&export);
    assert!(err.contains("覆盖") && err.contains("--yes"), "{err}");
    let sessions = ["api", "session.list", "{}", "--output", &to];
    assert!(home.fails(&sessions).contains("覆盖"));
    assert_eq!(read(), "原来的");
    home.kuai(&[&export[..], &["--yes"]].concat());
    assert!(read().starts_with("<!doctype html>"));
    // 归档以后程序不在了，照记录导出
    page(&["archive", "export", &home.archive(&term)]);
}

/// 订阅一个对话：`kuai api chat.watch` 一行一块，一块里有几件事。
struct Events {
    child: std::process::Child,
    events: Receiver<Value>,
    /// 上一次问的编号
    asked: std::cell::RefCell<Value>,
}

impl Events {
    fn new(home: &Home, term: &str) -> Events {
        let ask = json!({ "id": term }).to_string();
        let mut child = (home.command().args(["api", "chat.watch", &ask]))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let (tx, events) = mpsc::channel();
        std::thread::spawn(move || {
            for line in out.lines().map_while(Result::ok) {
                let chunk: Value = serde_json::from_str(&line).unwrap_or_default();
                for event in chunk["events"].as_array().into_iter().flatten() {
                    let _ = tx.send(event.clone());
                }
            }
        });
        Events {
            child,
            events,
            asked: Value::Null.into(),
        }
    }

    fn until(&self, what: &str, check: impl Fn(&Value) -> bool) -> Value {
        let mut last = Value::Null;
        loop {
            let event = self.events.recv_timeout(TIMEOUT);
            let event = event.unwrap_or_else(|_| panic!("等不到：{what}，最后是 {last}"));
            if check(&event) {
                return event;
            }
            last = event;
        }
    }

    /// 等到程序问的下一句。同一句的内容变了会再发一次（记录里有了这次调用），不算。
    fn asked(&self) -> Value {
        let last = self.asked.take();
        let ask = self.until("提问", |event| {
            event["ev"] == "ask" && event["id"] != last
        });
        self.asked.replace(ask["id"].clone());
        ask
    }

    /// 等旁问 `id` 答完。
    fn aside(&self, id: &str) -> Value {
        let found = |event: &Value| {
            let info = match event["ev"].as_str() {
                Some("snapshot") => &event["info"],
                Some("info") => event,
                _ => return None,
            };
            let mut list = info["asides"]["list"].as_array()?.iter();
            let one = list.find(|one| one["id"] == id)?;
            (one["answer"].is_string() || one["error"].is_string()).then(|| one.clone())
        };
        let event = self.until("旁问答完", |event| found(event).is_some());
        found(&event).unwrap()
    }

    /// 等到会话信息里的这一项是 `value`。
    fn info(&self, name: &str, value: &str) {
        self.until(value, |event| match event["ev"].as_str() {
            Some("snapshot") => event["info"][name] == value,
            Some("info") => event[name] == value,
            _ => false,
        });
    }
}

impl Drop for Events {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn 自带程序_pi_看图_换选项_打断_回答_转交() {
    let Some(pi) = Pi::new() else { return };
    let Pi {
        home,
        command,
        code,
    } = &pi;
    let term = home.kuai(&["session", "new", "--cwd", code, "-q", "--", command]);
    home.talking(&term, "idle");
    pi.shows(&term, &pi.images(&term));

    // 换思考深度：按到状态行上是它为止；换模型：在 /model 的面板里挪过去
    let events = Events::new(home, &term);
    for (name, value) in [("effort", "high"), ("model", "acme/small")] {
        let mut ask = json!({ "id": term });
        ask[name] = json!(value);
        home.api("chat.set", ask);
        events.info(name, value);
    }

    // 打断：按 Esc，这一轮记成停下的
    pi.send(&term, "慢慢来");
    home.talking(&term, "running");
    home.kuai(&["session", "cancel", &term]);
    home.talking(&term, "idle");
    let turn = pi.items(&term).pop().unwrap();
    assert_eq!(turn["outcome"], "stopped", "{turn}");

    // 程序弹的菜单：挪到第二项、回车
    pi.send(&term, "问我");
    let ask = events.asked();
    let choice = &ask["choices"][1];
    assert_eq!(choice["label"], "停下", "{ask}");
    let answer = json!({ "id": term, "ask": ask["id"], "choice": choice["id"] });
    home.api("chat.answer", answer);
    pi.said(&term, "选了：停下");

    // 转交：新开的那个，第一句话写着这个对话的记录在哪
    let next = pi.open("转交", json!({ "from": term, "text": "接着做" }));
    let first = pi.said(&next, "收到：请接续会话");
    let (file, rest) = (first.trim_start_matches("收到：请接续会话 "))
        .split_once("（pi 的对话记录）")
        .unwrap();
    assert!(rest.ends_with("接着做"), "{first}");
    assert!(std::fs::read_to_string(file).unwrap().contains("慢慢来"));
}

#[test]
fn 自带程序_pi_另一套配置_休眠_归档后继续() {
    let Some(pi) = Pi::new() else { return };
    let (home, code) = (&pi.home, &pi.code);
    // 预设里填了「配置目录」：记录都在那里，不在默认的那个里
    let work = home.dir.join("pi work").to_string_lossy().into_owned();
    pi.preset(&work);
    let term = home.kuai(&["session", "new", "--cwd", code, "-q", "--preset", "work"]);
    let shown = home.talking(&term, "idle");
    let conversation = &shown["talk"]["session"];
    let images = pi.images(&term);
    assert!(Path::new(&work).join("sessions").is_dir());

    // 休眠：程序不在了，马上就没有连着的对话，照记录看；恢复以后还是这个对话
    home.kuai(&["session", "sleep", &term]);
    let slept = home.json(&["session", "show", &term]);
    assert!(
        slept["slept"].is_object() && slept["talk"].is_null(),
        "{slept}"
    );
    pi.shows(&term, &images);
    home.kuai(&["session", "wake", &term]);
    let shown = home.talking(&term, "idle");
    assert_eq!(&shown["talk"]["session"], conversation, "{shown}");
    pi.send(&term, "醒了");
    pi.said(&term, "收到：醒了");

    // 归档以后照记录看；接着它新开一个，说过的都在
    let archive = home.archive(&term);
    pi.shows(&format!("archive:{archive}"), &images);
    let command = format!("PI_CODING_AGENT_DIR=\"{work}\" {}", pi.command);
    let resume = json!({ "command": command, "resume": conversation });
    let next = pi.open("继续", resume);
    pi.send(&next, "还在吗");
    pi.said(&next, "收到：还在吗");
    pi.said(&next, "收到：醒了");
}

#[test]
fn 自带程序_pi_在同一个终端里退出再启动_换成新的对话() {
    let Some(pi) = Pi::new() else { return };
    let home = &pi.home;
    let term = pi.open("一", json!({}));
    pi.send(&term, "第一次");
    pi.said(&term, "收到：第一次");
    let first = home.talking(&term, "idle")["talk"]["session"].clone();
    // 退出就再启动：盯终端的线程看到的是换了一个进程
    home.kuai(&["session", "keys", &term, "Ctrl+C"]);
    home.wait("退出", || {
        let left = home.api("term.programs", json!({ "term": term }));
        left["items"].as_array().unwrap().is_empty().then_some(())
    });
    let start = [
        "session",
        "send",
        &term,
        "--no-paste",
        "--enter",
        &pi.command,
    ];
    home.kuai(&start);
    home.wait("换成新的对话", || {
        let shown = home.json(&["session", "show", &term]);
        let talk = &shown["talk"];
        (talk["status"] == "idle" && talk["session"].is_string() && talk["session"] != first)
            .then_some(())
    });
    pi.send(&term, "第二次");
    pi.said(&term, "收到：第二次");
    let items = pi.items(&term);
    assert!(
        items.iter().all(|item| item["text"] != "收到：第一次"),
        "{items:?}"
    );
}

#[test]
fn 自带程序_pi_常驻进程停了再起_按休眠留着_恢复到一半的也是() {
    let Some(pi) = Pi::new() else { return };
    let home = &pi.home;
    let term = pi.open("一", json!({}));
    pi.send(&term, "记住这句");
    pi.said(&term, "收到：记住这句");
    let conversation = home.talking(&term, "idle")["talk"]["session"].clone();
    // 停下以后再运行命令就重新起来：会话还在，是休眠的
    let restart = |why: &str| {
        home.stop();
        let shown = home.json(&["session", "show", &term]);
        assert!(shown["slept"].is_object(), "{why}：{shown}");
        assert!(shown["slept"]["waking"] != true, "{why}：{shown}");
    };
    // 开出来不到 10 秒，也记得是哪个对话
    restart("开着的");
    home.kuai(&["session", "wake", &term]);
    restart("恢复到一半的");
    home.kuai(&["session", "wake", &term]);
    let shown = home.talking(&term, "idle");
    assert_eq!(shown["talk"]["session"], conversation, "{shown}");
    pi.send(&term, "还在吗");
    pi.said(&term, "收到：还在吗");
    pi.said(&term, "收到：记住这句");
}

#[test]
fn 自带程序_pi_定时任务_继续对话() {
    let Some(pi) = Pi::new() else { return };
    let (home, code) = (&pi.home, &pi.code);
    pi.preset(&home.dir.join("pi work").to_string_lossy());
    let task = [
        "--name",
        "跑测试",
        "--repo",
        code,
        "--preset",
        "work",
        "--prompt",
        "跑一下测试",
    ];
    let more = ["--model", "acme/small", "--effort", "high"];
    home.kuai(&[&["task", "add"], &task[..], &more[..]].concat());
    home.kuai(&["task", "run", "跑测试"]);
    let runs = home.json(&["task", "runs", "跑测试"]);
    let run = runs["items"][0]["id"].as_str().unwrap();
    let term = runs["items"][0]["term"].as_str().unwrap();
    // 照清单里参数的写法带上模型、思考深度；停在输入框上了再交提示词
    let shown = home.talking(term, "idle");
    assert_eq!(shown["talk"]["model"], "acme/small", "{shown}");
    let list = home.json(&["session", "list"]).to_string();
    assert!(list.contains("small • high"), "{list}");
    pi.said(term, "收到：跑一下测试");

    // 会话号记在这次运行上：运行记录里看它的对话，「继续对话」接着的还是这一个
    let turn = home.wait("运行记下会话号", || {
        let ask = json!({ "id": format!("run:{run}"), "before": 0, "limit": 100 }).to_string();
        let (ok, out, _) = home.run(&["api", "term.transcript", &ask]);
        ok.then_some(out)
    });
    assert!(turn.contains("收到：跑一下测试"), "{turn}");
    let next = home.api("task.continue", json!({ "run": run }));
    let next = next["id"].as_str().unwrap();
    let again = home.talking(next, "idle");
    assert_eq!(again["talk"]["session"], shown["talk"]["session"]);
    pi.send(next, "接着说");
    pi.said(next, "收到：接着说");
    pi.said(next, "收到：跑一下测试");
}

/// 只做 pi 的画面这一组的插件。
const PI_VIEW: &str = r#"
protocol = 4
name = "pi-view"
version = "0.1.0"
run = ["node", "main.js"]

[agent]
for = "pi"

[[agent.group]]
id = "screen"
features = [{ id = "view" }, { id = "act.send", by = "default", clear = "ctrl+u" }]
"#;

#[test]
fn 选由谁做_记样本_更新_停用_卸载() {
    let Some(pi) = Pi::new() else { return };
    let home = &pi.home;
    let source = home.dir.join("pi-view");
    copy_dir(&extra("pi-agent"), &source);
    std::fs::write(source.join("plugin.toml"), PI_VIEW).unwrap();
    let from = source.to_string_lossy().into_owned();
    home.kuai(&["plugin", "add", &from, "-q"]);
    home.kuai(&["plugin", "enable", "pi-view", "--yes"]);

    // 开着的会话的画面由谁做。没人做的是空的
    let term = pi.open("一", json!({}));
    let seen_by = |plugin: &str| {
        home.wait(&format!("画面由「{plugin}」做"), || {
            let shown = home.json(&["session", "show", &term]);
            let by = shown["talk"]["by"].as_array()?.clone();
            let screen = by.iter().find(|by| by["group"] == "screen");
            let now = screen.map_or("", |by| by["plugin"].as_str().unwrap());
            (now == plugin).then_some(())
        });
        let list = home.json(&["plugin", "programs"]);
        let found = list["programs"].as_array().unwrap().iter();
        let mut found = found.filter(|one| one["program"] == "pi");
        let groups = found.next().unwrap()["groups"].as_array().unwrap().clone();
        let by: Vec<&str> = (groups.iter().map(|one| one["by"].as_str().unwrap_or(""))).collect();
        assert_eq!(by, ["pi-agent", plugin], "会话、画面");
    };
    // 先装的在前；指定了才换，只换指定的那一组
    seen_by("pi-agent");
    let screen = ["plugin", "use", "pi", "pi-view", "--group", "screen"];
    home.kuai(&screen);
    seen_by("pi-view");

    // 把现在这一屏记成样本，核对时一起过。程序的版本晚一点才认出来
    home.wait("认出版本", || {
        let taken = home.api("talk.sample", json!({ "term": term }));
        let version = taken["inspect"]["version"].as_str()?;
        (!version.is_empty()).then_some(())
    });
    let record = [
        "plugin",
        "record",
        &term,
        &from,
        "idle-now",
        "--about",
        "停在输入框",
    ];
    home.kuai(&record);
    assert!(home.fails(&record).contains("样本已存在"));
    let checked = home.kuai(&["plugin", "check", &from]);
    let versions = std::fs::read_dir(source.join("samples")).unwrap();
    let count: usize = versions
        .map(|version| std::fs::read_dir(version.unwrap().path()).unwrap().count())
        .sum();
    let all = format!("样本：{count} 个，0 个不一致");
    assert!(count > 1 && checked.contains(&all), "{checked}");

    // 来源变了：看得出有新的，更新以后接着用，不用重新确认
    assert_eq!(home.kuai(&["plugin", "outdated", "-q"]), "pi-view");
    let updated = home.kuai(&["plugin", "update"]);
    assert_eq!(updated, "已更新「pi-view」");
    seen_by("pi-view");
    // 自己改了文件的要重新确认：没确认的这一阵画面没人做，不落到别家
    let file = home.dir.join(".kuai/plugins/pi-view/mine.txt");
    std::fs::write(file, "mine").unwrap();
    seen_by("");
    let ask = json!({ "id": term, "text": "没人做" }).to_string();
    let failed = home.fails(&["api", "chat.send", &ask]);
    assert!(failed.contains("请切换到终端"), "{failed}");
    home.kuai(&["plugin", "enable", "pi-view", "--yes"]);
    seen_by("pi-view");
    pi.send(&term, "换了一家");
    pi.said(&term, "收到：换了一家");

    // 停用、卸载：指定它的也去掉，回到原来那家
    home.kuai(&["plugin", "disable", "pi-view"]);
    seen_by("pi-agent");
    home.kuai(&["plugin", "remove", "pi-view", "--yes"]);
    assert_eq!(home.newest(), "pi-agent");
    assert!(!home.dir.join(".kuai/plugins/pi-view").exists());

    // 带程序来的那个停用了：开着的只是终端；再启用，接着是对话
    home.kuai(&["plugin", "disable", "pi-agent"]);
    home.wait("不再是对话", || {
        let shown = home.json(&["session", "show", &term]);
        (shown["talk"].is_null() && shown["alive"] == true).then_some(())
    });
    home.kuai(&["plugin", "enable", "pi-agent", "--yes"]);
    seen_by("pi-agent");
    pi.said(&term, "收到：换了一家");
}

/// 本机的 git 服务（`git daemon`），`base` 下的仓库都能取。丢弃时结束。
struct GitServer {
    daemon: std::process::Child,
    url: String,
}

impl GitServer {
    /// 没有 `git daemon` 的是 None（有的 Linux 上另外装）。
    fn new(base: &Path) -> Option<GitServer> {
        // 直接运行 git-daemon：经 git 转一道的话，结束的是转的那一层，它自己还留着
        let program = Path::new(&git(base, &["--exec-path"]))
            .join("git-daemon")
            .with_extension(std::env::consts::EXE_EXTENSION);
        if !program.is_file() {
            return missing("git daemon");
        }
        let port = listener().local_addr().unwrap().port();
        let daemon = Command::new(program)
            .args(["--listen=127.0.0.1", "--export-all"])
            .arg(format!("--port={port}"))
            .arg(format!("--base-path={}", base.display()))
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let url = format!("git://127.0.0.1:{port}");
        let deadline = Instant::now() + TIMEOUT;
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(Instant::now() < deadline, "git daemon 没起来");
            std::thread::sleep(Duration::from_millis(100));
        }
        Some(GitServer { daemon, url })
    }
}

impl Drop for GitServer {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

#[test]
fn 从_git_地址安装_更新_带到另一台主机() {
    let (Some(home), Some(other)) = (Home::new(), Home::new()) else {
        return;
    };
    home.kuai(&["plugin", "new", "my-tool"]);
    let source = home.dir.join("my-tool");
    git(&source, &["init", "-q"]);
    let commit = |greeting: &str| {
        let main = source.join("main.js");
        let text = std::fs::read_to_string(&main).unwrap();
        std::fs::write(&main, format!("{text}// {greeting}\n")).unwrap();
        git(&source, &["add", "-A"]);
        git(&source, &["commit", "-q", "-m", greeting]);
        git(&source, &["rev-parse", "HEAD"])
    };
    commit("第一版");
    let Some(server) = GitServer::new(&home.dir) else {
        return;
    };
    let url = format!("{}/my-tool", server.url);
    let failed = home.fails(&["plugin", "add", &format!("{}/gone", server.url)]);
    assert!(failed.contains("git clone 失败"), "{failed}");
    assert_eq!(home.kuai(&["plugin", "add", &url, "-q"]), "my-tool");
    home.kuai(&["plugin", "enable", "my-tool", "--yes"]);

    // 有新提交才算有新版本
    let outdated = |home: &Home| home.kuai(&["plugin", "outdated"]);
    assert_eq!(outdated(&home), "所有插件均为最新");
    let second = commit("第二版");
    assert!(outdated(&home).contains(&second[..7]));
    home.kuai(&["plugin", "update", "my-tool"]);
    assert_eq!(outdated(&home), "所有插件均为最新");
    let main = home.dir.join(".kuai/plugins/my-tool/main.js");
    assert!(std::fs::read_to_string(main).unwrap().contains("第二版"));

    // `kuai plugin copy` 用的两个请求：打成一份，装到另一台（这里是另一个常驻进程），来源跟着过去
    let pack = home.dir.join("pack").to_string_lossy().into_owned();
    let ask = json!({ "name": "my-tool" }).to_string();
    let about = home.kuai(&["api", "plugin.export", &ask, "--output", &pack]);
    other.kuai(&["api", "plugin.import", &about, "--input", &pack]);
    let file = other.write("a.txt", "a");
    let run = ["plugin", "run", "my-tool/hello", "--file", &file];
    assert!(!other.run(&run).0, "还没确认");
    other.kuai(&["plugin", "enable", "my-tool", "--yes"]);
    assert_eq!(
        other.kuai(&["plugin", "commands", "-q"]),
        "my-tool/hello",
        "拿去就能用"
    );
    assert_eq!(other.kuai(&run), format!("你好，{file}"));
    let third = commit("第三版");
    assert!(outdated(&other).contains(&third[..7]));
}

/// 要登录的 git 服务：`base` 下的仓库，用户名和密码得是 `login` 里的那个。回地址，没有
/// `git http-backend` 的是 None。
fn private_git(base: &Path, login: Arc<Mutex<&'static str>>) -> Option<String> {
    let backend = Path::new(&git(base, &["--exec-path"]))
        .join("git-http-backend")
        .with_extension(std::env::consts::EXE_EXTENSION);
    if !backend.is_file() {
        return missing("git http-backend");
    }
    let listener = listener();
    let at = listener.local_addr().unwrap().to_string();
    let base = base.to_path_buf();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let Some(asked) = read_request(&stream) else {
                continue;
            };
            // 头是小写的
            let want = fr_core::b64::encode(login.lock().unwrap().as_bytes()).to_lowercase();
            if !(asked.headers).contains(&format!("authorization: basic {want}\r\n")) {
                let _ = write!(
                    stream,
                    "HTTP/1.1 401 X\r\nWWW-Authenticate: Basic realm=\"x\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                continue;
            }
            let header = |name: &str| {
                (asked.headers.lines())
                    .find_map(|line| line.strip_prefix(&format!("{name}: ")))
                    .unwrap_or_default()
                    .to_string()
            };
            let (method, target) = asked.line.split_once(' ').unwrap();
            let (path, query) = target.split_once('?').unwrap_or((target, ""));
            let mut cgi = Command::new(&backend)
                .env("GIT_PROJECT_ROOT", &base)
                .env("GIT_HTTP_EXPORT_ALL", "1")
                .env("REQUEST_METHOD", method)
                .env("PATH_INFO", path)
                .env("QUERY_STRING", query)
                .env("CONTENT_TYPE", header("content-type"))
                .env("CONTENT_LENGTH", asked.raw.len().to_string())
                .env("HTTP_CONTENT_ENCODING", header("content-encoding"))
                .env("GIT_PROTOCOL", header("git-protocol"))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let _ = cgi.stdin.take().unwrap().write_all(&asked.raw);
            let out = cgi.wait_with_output().unwrap().stdout;
            let _ = stream.write_all(b"HTTP/1.1 200 X\r\nConnection: close\r\n");
            let _ = stream.write_all(&out);
        }
    });
    Some(at)
}

#[test]
fn 要登录的_git_地址_令牌另存_换令牌() {
    let Some(home) = Home::new() else { return };
    home.kuai(&["plugin", "new", "my-tool"]);
    let source = home.dir.join("my-tool");
    let commit = |text: &str| {
        std::fs::write(source.join("note.txt"), text).unwrap();
        git(&source, &["add", "-A"]);
        git(&source, &["commit", "-q", "-m", text]);
        git(&source, &["rev-parse", "HEAD"])[..7].to_string()
    };
    git(&source, &["init", "-q"]);
    commit("一");
    let login = Arc::new(Mutex::new("me:first-token"));
    let Some(at) = private_git(&home.dir, login.clone()) else {
        return;
    };
    let url = |login: &str| format!("http://{login}{at}/my-tool");
    // 不问人：没给登录的马上报错
    let failed = home.fails(&["plugin", "add", &url("")]);
    assert!(failed.contains("git clone 失败"), "{failed}");
    assert_eq!(
        home.kuai(&["plugin", "add", &url("me:first-token@"), "-q"]),
        "my-tool"
    );
    let kept = |what: &str| {
        let list = std::fs::read_to_string(home.dir.join(".kuai/plugins.json")).unwrap();
        let shown = home.kuai(&["plugin", "show", "my-tool"]);
        assert!(shown.contains(&url("")), "{shown}");
        [list, shown, home.log()]
            .iter()
            .any(|text| text.contains(what))
    };
    assert!(!kept("first-token"));
    let outdated = || home.kuai(&["plugin", "outdated"]);
    assert_eq!(outdated(), "所有插件均为最新");
    let second = commit("二");
    assert!(outdated().contains(&second));

    // 令牌换了
    *login.lock().unwrap() = "me:second-token";
    assert!(outdated().contains("无法访问来源"));
    home.fails(&["plugin", "update", "my-tool"]);
    let failed = home.fails(&["plugin", "add", &url("me:wrong-token@")]);
    assert!(failed.contains("无法访问来源"), "{failed}");
    let said = home.kuai(&["plugin", "add", &url("me:second-token@")]);
    assert_eq!(said, "已更新「my-tool」来源的登录");
    assert!(outdated().contains(&second));
    home.kuai(&["plugin", "update", "my-tool"]);
    assert_eq!(outdated(), "所有插件均为最新");
    assert!(!kept("-token"));

    // 卸了，登录也没了
    home.kuai(&["plugin", "remove", "my-tool", "--yes"]);
    home.fails(&["plugin", "add", &url("")]);
}

/// 自己做动作的插件：不往终端里写，记下 kuaid 交来的，再照它变。说「问我」「要批准」「慢慢来」各有各的
/// 样子。
const ROBOT: &str = r#"
const fs = require("node:fs"), path = require("node:path");
const { dataDir, serve } = require("./kuai.js");
const acts = path.join(dataDir(), "acts.jsonl");
const items = [], picked = { model: "small", mode: "ask" };
let turn = 0, busy = false, ask = null;
const did = (method, { at, ...rest }) => fs.appendFileSync(acts, JSON.stringify([method, rest, at.session]) + "\n");
const put = (kind, more) => items.push({ id: `i${items.length}`, turn, at: Date.now(), rev: 1, kind, ...more });
const end = (text) => { busy = false; ask = null; put("assistant", { text }); put("turn", { stop: "done" }); };
const other = (label) => ({ id: label, kind: "other", label });
serve({
  "session.open": () => {},
  locate: () => ({ state: "bound", conversation: "c1", by: "launch", sure: true }),
  "records.read": ({ mode, tail }) => ({
    gen: "1", items: items.slice(mode === "tail" ? Number(tail) : 0), tail: String(items.length), info: { turn, ...picked },
  }),
  view: () => ({
    screen: ask ? "ask" : "input", busy: busy ? "yes" : "no", can_send: !ask, draft: { state: "empty" },
    ask: ask ? { state: "present", complete: true, ...ask } : { state: "none" }, ttl_ms: 200,
  }),
  "act.send"(act) {
    did("act.send", act);
    turn += 1;
    busy = true;
    put("user", { text: act.text });
    if (act.text === "问我") ask = { mark: "q-1", kind: "question", title: "要哪几个？", choices: [other("甲"), other("乙"), { id: "own", kind: "text" }, { id: "go", kind: "submit" }] };
    else if (act.text === "要批准") {
      put("command", { id: "c1", status: "running", command: "npm test" });
      ask = { mark: "p-1", kind: "approve", title: "bash", item: "c1", choices: [{ id: "allow", kind: "allow" }, { id: "always", kind: "always", scope: "npm *" }, { id: "deny", kind: "deny" }] };
    }
    else if (act.text !== "慢慢来") end(`收到：${act.text}`);
  },
  launch: ({ options }) => {
    const argv = ["robot", "--new", ...(options.model ? ["--model", options.model] : [])];
    return { argv, with_prompt: { argv: [...argv, "--", "{prompt}"] }, env: { set: { ROBOT_HOME: "here" } } };
  },
  "act.answer"(act) { did("act.answer", act); end("答过了"); },
  "act.interrupt"(act) { did("act.interrupt", act); end("停下了"); },
  "option.set"(act) { did("option.set", act); picked[act.id] = act.value; },
  "sessions.list": ({ limit, after }) => ({ next: `${limit}/${after ?? "头"}` }),
});
"#;

#[test]
fn 插件自己做的动作() {
    let Some(mut home) = Home::new() else { return };
    // 替身程序：记下起它的参数、环境，一直开着
    let command = fake_program(
        &mut home,
        "robot",
        r#"require("node:fs").writeFileSync(__dirname + "/started.json", JSON.stringify([process.argv.slice(2), process.env.ROBOT_HOME]));
           setInterval(() => {}, 1000);"#,
    );
    let own = |id: &str| format!("{{ id = \"{id}\" }}");
    let features = |ids: &[&str]| ids.iter().map(|id| own(id)).collect::<Vec<_>>().join(", ");
    home.write(
        "robot-agent/plugin.toml",
        &format!(
            "protocol = 4\nname = \"robot-agent\"\nversion = \"0.1.0\"\nrun = [\"node\", \"main.js\"]\n\
             [program]\nid = \"robot\"\nname = \"Robot\"\nbins = [\"robot\"]\n\
             [agent]\nfor = \"robot\"\n\
             [[agent.group]]\nid = \"session\"\nfeatures = [{}]\n\
             [[agent.group]]\nid = \"screen\"\nfeatures = [{}]\n",
            features(&["launch", "locate", "records", "sessions.list"]),
            features(&[
                "view",
                "act.send",
                "act.interrupt",
                "act.answer",
                "option:model",
                "option:mode"
            ]),
        ),
    );
    home.write("robot-agent/main.js", ROBOT);
    std::fs::copy(
        repo("plugins/sdk/kuai.js"),
        home.dir.join("robot-agent/kuai.js"),
    )
    .unwrap();
    home.kuai(&["plugin", "add", "./robot-agent", "-q"]);
    home.kuai(&["plugin", "enable", "robot-agent", "--yes"]);

    let cwd = home.dir.to_string_lossy().into_owned();
    let term = home.kuai(&["session", "new", "--cwd", &cwd, "-q", "--", &command]);
    home.talking(&term, "idle");
    let events = Events::new(&home, &term);
    // 插件收到的最后一个动作
    let acts = home
        .dir
        .join(".kuai/plugin-data/robot-agent")
        .join("acts.jsonl");
    let last = || -> (Value, Value) {
        let text = std::fs::read_to_string(&acts).unwrap();
        let act: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
        assert_eq!(act[2], term.as_str(), "{act}");
        (act[0].clone(), act[1].clone())
    };
    let api = |method: &str, mut ask: Value| {
        ask["id"] = json!(term);
        home.kuai(&["api", method, &ask.to_string()]);
    };

    let said = home.kuai(&[
        "session",
        "send",
        &term,
        "你好",
        "--wait",
        "--timeout",
        "30s",
    ]);
    assert!(said.contains("收到：你好"), "{said}");
    assert_eq!(last(), (json!("act.send"), json!({ "text": "你好" })));

    // 提问：选的、自己写的都交给它
    api("chat.send", json!({ "text": "问我" }));
    let ask = events.asked();
    assert_eq!(ask["ask"], "question", "{ask}");
    let picked = json!([["甲", "自己写的"]]);
    api(
        "chat.answer",
        json!({ "ask": ask["id"], "answers": picked }),
    );
    assert_eq!(
        last(),
        (
            json!("act.answer"),
            json!({ "mark": "q-1", "choice": "", "answers": picked })
        )
    );

    // 批准：对着记录里的哪一条，各端照它写命令；以后都允许的写明放开到什么范围；拒绝时附的话当下一句发
    api("chat.send", json!({ "text": "要批准" }));
    let ask = events.asked();
    assert_eq!(ask["item"], "c1", "{ask}");
    assert_eq!(ask["choices"][1]["label"], "npm *", "{ask}");
    api(
        "chat.answer",
        json!({ "ask": ask["id"], "choice": "deny", "message": "换个办法" }),
    );
    assert_eq!(last(), (json!("act.send"), json!({ "text": "换个办法" })));
    let all = std::fs::read_to_string(&acts).unwrap();
    assert!(all.contains(r#"{"mark":"p-1","choice":"deny"}"#), "{all}");

    api("chat.send", json!({ "text": "慢慢来" }));
    home.kuai(&["session", "cancel", &term]);
    assert_eq!(last(), (json!("act.interrupt"), json!({})));

    // 没说要几条的，插件收到的也是正数
    let ask = json!({ "program": "robot-agent/robot", "cwd": cwd }).to_string();
    let listed = home.kuai(&["api", "conversations.list", &ask]);
    assert!(listed.contains("50/头"), "{listed}");

    for (id, value) in [("model", "big"), ("mode", "plan")] {
        api("chat.set", json!({ id: value }));
        assert_eq!(
            last(),
            (json!("option.set"), json!({ "id": id, "value": value }))
        );
    }

    // 新建对话：预设的命令后面接上它给的参数，带上它给的环境。第一句话当参数传；cmd 里引号没法原样传到，
    // 等它停在输入框再交
    let started = home.dir.join("bin/node_modules/fake-robot/started.json");
    home.wait("第一次起来", || std::fs::remove_file(&started).ok());
    let mut open = json!({ "agent": "robot-agent/robot", "command": command, "cwd": cwd });
    (open["key"], open["model"], open["text"]) = (json!("新的"), json!("big"), json!("第一句"));
    let opened = home.kuai(&["api", "chat.open", &open.to_string()]);
    let opened: Value = serde_json::from_str(&opened).unwrap();
    let got: Value = home.wait("启动", || {
        serde_json::from_str(&std::fs::read_to_string(&started).ok()?).ok()
    });
    let mut args = vec!["--new", "--model", "big"];
    if cfg!(windows) {
        let want = json!(["act.send", { "text": "第一句" }, opened["id"]]).to_string();
        home.wait("交第一句话", || {
            let all = std::fs::read_to_string(&acts).unwrap();
            all.lines().any(|line| line == want).then_some(())
        });
    } else {
        args.extend(["--", "第一句"]);
    }
    assert_eq!(got, json!([args, "here"]));

    // 没做 resume 的接不了旧对话，说得出来
    (open["key"], open["resume"]) = (json!("接着"), json!("c1"));
    let err = home.fails(&["api", "chat.open", &open.to_string()]);
    assert!(err.contains("Robot 的插件不支持继续对话"), "{err}");
}

#[test]
fn 带程序定义的_codebuddy() {
    let Some(mut home) = Home::new() else { return };
    home.env = vec![(
        "CODEBUDDY_CONFIG_DIR".into(),
        home.dir.join("codebuddy").to_string_lossy().into_owned(),
    )];
    let source = extra("codebuddy-agent");
    let checked = home.kuai(&["plugin", "check", &source.to_string_lossy()]);
    assert!(checked.contains("，0 个不一致"), "{checked}");
    home.add("codebuddy-agent");
    // 一个目录下有过的对话、其中一个的记录：都是它读出来的
    let code = home.dir.join("code");
    let say = |id: &str, role: &str, kind: &str, text: &str| {
        let content = json!([{ "type": kind, "text": text }]);
        json!({ "id": id, "timestamp": 1_767_225_600_000_u64, "type": "message", "role": role,
                "status": "completed", "content": content, "cwd": code })
        .to_string()
    };
    let slug: String = (code.to_string_lossy().chars())
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let lines = [
        say("u1", "user", "input_text", "看一下构建"),
        say("a1", "assistant", "output_text", "构建通过"),
    ];
    let file = format!("codebuddy/projects/{}/s1.jsonl", slug.trim_matches('-'));
    home.write(&file, &(lines.join("\n") + "\n"));
    let listed = home.api(
        "conversations.list",
        json!({ "program": "codebuddy-agent/codebuddy", "cwd": code }),
    );
    assert_eq!(listed["sessions"][0]["title"], "看一下构建", "{listed}");
    let read = home.api("chat.read", json!({ "ref": listed["sessions"][0]["ref"] }));
    let said: Vec<&Value> = (read["items"].as_array().unwrap().iter())
        .map(|item| &item["text"])
        .take(2)
        .collect();
    assert_eq!(said, ["看一下构建", "构建通过"], "{read}");
    assert!(home.log().contains("Agent provider codebuddy-agent@"));
}

/// 在 `dir` 里运行 git。不看这台机器上的配置。
fn git(dir: &Path, args: &[&str]) -> String {
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let out = (Command::new("git").arg("-C").arg(dir).args(args))
        .env("GIT_CONFIG_GLOBAL", null)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .envs([
            ("GIT_AUTHOR_NAME", "t"),
            ("GIT_AUTHOR_EMAIL", "t@example.com"),
        ])
        .envs([
            ("GIT_COMMITTER_NAME", "t"),
            ("GIT_COMMITTER_EMAIL", "t@example.com"),
        ])
        .output()
        .unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_string();
    assert!(out.status.success(), "{args:?}：{}", text(&out.stderr));
    text(&out.stdout)
}

#[test]
fn 命令_permalink() {
    let Some(home) = Home::new() else { return };
    home.add("permalink");
    let root = home.dir.join("app");
    let file = home.write("app/src/主 页.rs", "fn main() {}\n");
    git(&root, &["init", "-q", "-b", "main"]);
    let run =
        |target: &str, path: &str| home.run(&["plugin", "run", "permalink/copy", target, path]);
    let (ok, _, err) = run("--file", &file);
    assert!(!ok && err.contains("仓库中没有提交"), "{err}");
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "x"]);
    git(
        &root,
        &["remote", "add", "origin", "git@github.com:acme/app.git"],
    );
    let commit = git(&root, &["rev-parse", "HEAD"]);

    // 当前提交没推送：链接照给，说一句
    let (ok, out, err) = run("--file", &file);
    assert!(ok, "{err}");
    assert!(out.contains("尚未推送"), "{out}");
    let link = format!("https://github.com/acme/app/blob/{commit}/src/%E4%B8%BB%20%E9%A1%B5.rs");
    assert!(out.lines().any(|line| line == link), "{out}");
    // 推送过的只给链接；仓库的
    git(&root, &["update-ref", "refs/remotes/origin/main", &commit]);
    let (_, out, _) = run("--repo", &root.to_string_lossy());
    assert_eq!(out, format!("https://github.com/acme/app/tree/{commit}"));

    // 提交、分支的；终端、对话里认出来的路径带行号
    let root_text = root.to_string_lossy().into_owned();
    let on = |more: &[&str]| {
        let args = ["plugin", "run", "permalink/copy", "--repo", &root_text];
        home.kuai(&[&args[..], more].concat())
    };
    let app = "https://github.com/acme/app";
    assert_eq!(on(&["--commit", "HEAD"]), format!("{app}/commit/{commit}"));
    assert_eq!(on(&["--branch", "origin/main"]), format!("{app}/tree/main"));
    git(&root, &["branch", "feat/a"]);
    let out = on(&["--branch", "feat/a"]);
    assert!(out.contains("此分支尚未推送"), "{out}");
    assert!(out.ends_with(&format!("{app}/tree/feat/a")), "{out}");
    let term = home.kuai(&["session", "new", "-q"]);
    let on = |more: [&str; 2]| {
        let args = ["plugin", "run", "permalink/copy", "--session", &term];
        home.run(&[&args[..], &more].concat())
    };
    let line = format!("{app}/blob/{commit}/src/%E4%B8%BB%20%E9%A1%B5.rs#L3");
    let (ok, out, err) = on(["--file", &format!("{file}:3")]);
    assert!(ok && out == line, "{out}{err}");
    let (ok, _, err) = on(["--link", "https://a.example/x"]);
    assert!(!ok && err.contains("此命令不适用于所选对象"), "{err}");

    // 自己搭的服务器认不出是哪种，在设置里选
    git(
        &root,
        &[
            "remote",
            "set-url",
            "origin",
            "ssh://git@git.example.com:2222/acme/app.git",
        ],
    );
    let (ok, _, err) = run("--file", &file);
    assert!(!ok && err.contains("git.example.com"), "{err}");
    home.kuai(&["plugin", "config", "permalink", "flavor=gitlab"]);
    let (_, out, _) = run("--repo", &root.to_string_lossy());
    assert_eq!(
        out,
        format!("https://git.example.com/acme/app/-/tree/{commit}")
    );
}

#[test]
fn 链接识别_issue_links() {
    let Some(home) = Home::new() else { return };
    home.add("issue-links");
    let shown = home.kuai(&["plugin", "show", "issue-links"]);
    assert!(shown.contains("issue-links/commit"), "{shown}");
    let root = home.dir.join("app");
    home.write("app/a.txt", "x");
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "修复登录"]);
    let commit = git(&root, &["rev-parse", "HEAD"]);
    let dir = root.to_string_lossy().into_owned();
    let links = |text: &str| {
        let found = home.json(&["plugin", "links", text, "--repo", &dir]);
        let list = found["links"].as_array().unwrap().iter();
        list.map(|one| (one["text"].clone(), one["url"].clone()))
            .collect::<Vec<_>>()
    };
    let text = "修 CORE-7、#12，见 https://x.dev/CORE-8";
    // 设置没填、仓库没有网页：不算链接，写明缺什么
    let (ok, out, err) = home.run(&["plugin", "links", text, "--repo", &dir]);
    assert!(ok && out.is_empty(), "{out}");
    assert!(
        err.contains("请填写插件「issue-links」的设置 tickets"),
        "{err}"
    );
    assert!(err.contains("「议题」不可用"), "{err}");

    home.kuai(&[
        "plugin",
        "config",
        "issue-links",
        "tickets=https://t.example/browse/",
    ]);
    let remote = "ssh://git@git.example.com:2222/acme/app.git";
    git(&root, &["remote", "add", "origin", remote]);
    assert_eq!(
        links(text),
        [
            (json!("CORE-7"), json!("https://t.example/browse/CORE-7")),
            (
                json!("#12"),
                json!("https://git.example.com/acme/app/issues/12")
            ),
        ]
    );

    // 没写网址的点了问插件。提交号是随机的：前几个可能全是数字，那样的不认
    let letter = commit.find(|c: char| c.is_ascii_lowercase()).unwrap();
    let short = &commit[..=letter.max(8)];
    assert_eq!(links(short), [(json!(short), Value::Null)]);
    let found = links("89536261b 123456a 12345ab 1234567 20260102 abcdef 3f9c2ab。");
    let found: Vec<_> = found
        .iter()
        .map(|(text, _)| text.as_str().unwrap())
        .collect();
    assert_eq!(found, ["89536261b", "123456a", "12345ab", "3f9c2ab"]);
    let click = |text: &str| home.run(&["plugin", "links", text, "--open", "--repo", &dir]);
    let (ok, out, err) = click(short);
    assert!(ok, "{err}");
    assert!(
        out.starts_with("修复登录\n") && out.ends_with(&commit),
        "{out}"
    );
    let (ok, _, err) = click("abcdef0");
    assert!(!ok && err.contains("没有提交 abcdef0"), "{err}");
    assert!(!click("CORE-7 #12").0);
    // 会话里点的：目录是会话的
    let term = home.kuai(&["session", "new", "--cwd", &dir, "-q"]);
    let open = |link: &str, text: &str| {
        let ask = json!({ "link": link, "text": text, "session": term, "cwd": "/none" });
        home.run(&["api", "plugin.link.open", &ask.to_string()])
    };
    let (ok, out, err) = open("issue-links/commit", short);
    assert!(ok && out.contains(&commit), "{out}{err}");
    // `{web}` 也照会话的目录；没说是哪的没有
    let web = |ask: Value| home.json(&["api", "plugin.link.web", &ask.to_string()])["web"].clone();
    let page = "https://git.example.com/acme/app";
    assert_eq!(web(json!({ "session": term })), page);
    assert_eq!(web(json!({ "session": term, "cwd": "" })), page);
    assert_eq!(web(json!({ "cwd": dir })), page);
    assert_eq!(web(json!({ "session": "", "cwd": "" })), "");
    // 各端报的字对不上正则的不交给插件；写了网址的不用问
    assert!(!open("issue-links/commit", &format!("{short} --output=x")).0);
    assert!(!open("issue-links/ticket", "CORE-7").0);

    // 只用于某几家程序的会话的：没说是哪家时写明怎么说
    let more = "[[link]]\nid = \"ask\"\nname = \"提问\"\npattern = 'ASK~\\d+'\n\
                programs = [\"codex\"]\nurl = \"https://a.example/{0}\"\n";
    let code = "require('./kuai').serve({})\n";
    commands::dev(&home, "codex-only", more, code);
    let (ok, out, err) = home.run(&["plugin", "links", "见 ASK~7"]);
    let want = "「提问」仅用于 Codex 的会话（--program codex）";
    assert!(ok && out.is_empty() && err.contains(want), "{out}{err}");
    let (_, out, err) = home.run(&["plugin", "links", "见 ASK~7", "--program", "codex"]);
    assert!(out.contains("https://a.example/ASK~7"), "{out}{err}");
}

/// 一个问了不答的插件，另一个好好答的跟着它一起问。
const SLOW: (&str, &str) = (
    r#"
protocol = 4
name = "slow"
version = "0.1.0"
run = ["node", "main.js"]

[[mention]]
id = "never"

[[mention]]
id = "bad"
"#,
    r#"
"use strict";
const { fail, serve } = require("./kuai.js");
serve({
  "mention.list": ({ mention, by }) => {
    if (mention === "bad") throw fail(by.ask ? "不该能问人" : "没登录");
    return new Promise(() => {});
  },
});
"#,
);

#[test]
fn 候选_mention_git_慢的不拖住别家() {
    let Some(home) = Home::new() else { return };
    home.add("mention-git");
    let root = home.dir.join("app");
    home.write("app/a.txt", "x");
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "修复登录"]);
    git(
        &root,
        &["commit", "-q", "--allow-empty", "-m", "Login page"],
    );
    git(&root, &["branch", "feature/login"]);
    git(&root, &["tag", "v1.0"]);
    let head = git(&root, &["rev-parse", "HEAD"]);
    let dir = root.to_string_lossy().into_owned();
    let texts = |found: &Value| -> Vec<String> {
        let items = found["items"].as_array().unwrap().iter();
        items
            .map(|one| one["text"].as_str().unwrap().to_string())
            .collect()
    };
    let find = |query: &str| {
        let found = home.json(&["plugin", "mention", query, "--cwd", &dir]);
        texts(&found)
    };
    let short = git(&root, &["rev-parse", "--short", "HEAD"]);
    // 大小写不分；两种都问，提交的在前
    let login = format!("{short} (Login page)");
    assert_eq!(find("login"), [login.as_str(), "feature/login"]);
    assert_eq!(find(&head[..12]), [login.as_str()]);
    assert_eq!(find("v1"), ["v1.0"]);
    assert!(find("登录")[0].ends_with("(修复登录)"));
    assert!(find("没有的").is_empty());
    let found = home.json(&["plugin", "mention", "l", "--cwd", &dir, "--limit", "1"]);
    let first = &found["items"][0];
    assert_eq!(first["mention"], "mention-git/commit");
    assert_eq!(found["items"].as_array().unwrap().len(), 2, "{found}");
    assert!(first["detail"].as_str().unwrap().contains(", 20"));
    // 会话里：目录是会话的
    let term = home.kuai(&["session", "new", "--cwd", &dir, "-q"]);
    let found = home.json(&["plugin", "mention", "v1", "--session", &term]);
    assert_eq!(texts(&found), ["v1.0"]);
    // 不是仓库的没有
    let outside = std::env::temp_dir().to_string_lossy().into_owned();
    let (ok, out, err) = home.run(&["plugin", "mention", "v1", "--cwd", &outside]);
    assert!(
        ok && out.is_empty() && err.contains("没有匹配的候选"),
        "{err}"
    );

    // 旁边有一个不答的：头一回等满 2 秒，之后不等它
    let slow = home.write("slow/plugin.toml", SLOW.0);
    home.write("slow/main.js", SLOW.1);
    let slow = Path::new(&slow).parent().unwrap();
    std::fs::copy(repo("plugins/sdk/kuai.js"), slow.join("kuai.js")).unwrap();
    home.kuai(&["plugin", "add", &slow.to_string_lossy(), "-q"]);
    home.kuai(&["plugin", "enable", "slow", "--yes"]);
    let timed = || {
        let start = Instant::now();
        let ask = json!({ "query": "v1", "cwd": dir });
        (home.api("plugin.mention", ask), start.elapsed())
    };
    let (found, took) = timed();
    assert_eq!(texts(&found), ["v1.0"]);
    assert!(took >= Duration::from_secs(2), "{took:?}");
    assert_eq!(found["failed"]["slow/bad"], "没登录", "{found}");
    assert!(found["failed"]["slow/never"].is_string(), "{found}");
    // 还等它的每次都要 2 秒以上；电脑忙时起一次命令行就要一秒多，多试几次
    let quick = (0..5).any(|_| {
        let (found, took) = timed();
        assert_eq!(texts(&found), ["v1.0"]);
        took < Duration::from_millis(1500)
    });
    assert!(quick);
}

/// 替身的 `nu`：写一个 Nushell 那样的提示符，敲进来的字终端自己会显示。
fn fake_nu(home: &Home) -> PathBuf {
    let bin = home.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    #[cfg(windows)]
    {
        let nu = bin.join("nu.exe");
        std::fs::copy(std::env::var("COMSPEC").unwrap(), nu).unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let script = "#!/bin/sh\nprintf '~/app> '\nwhile read -r line; do printf '~/app> '; done\n";
        let nu = home.write("bin/nu", script);
        std::fs::set_permissions(nu, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    bin
}

#[test]
fn shell_nushell() {
    let Some(mut home) = Home::new() else { return };
    let bin = fake_nu(&home);
    let old = std::env::var_os("PATH").unwrap();
    let path =
        std::env::join_paths(std::iter::once(bin.clone()).chain(std::env::split_paths(&old)));
    let path = path.unwrap().into_string().unwrap();
    home.env.push(("FR_TEST_PATH".into(), path));
    home.env.push(("PROMPT".into(), "~/app$G ".into()));
    let source = extra("nushell");
    let source = source.to_string_lossy();
    // 只声明的：不用运行，确认里也这么写
    let checked = home.kuai(&["plugin", "check", &source]);
    assert!(checked.contains("仅含声明，无需运行"), "{checked}");
    home.kuai(&["plugin", "add", &source, "-q"]);
    home.kuai(&["plugin", "enable", "nushell", "--yes"]);
    let listed = home.json(&["plugin", "list"]);
    assert_eq!(listed["plugins"][0]["state"], "enabled", "{listed}");

    let shells = home.json(&["session", "shells"]);
    let shells = shells["shells"].as_array().unwrap();
    let nu = shells.iter().find(|shell| shell["id"] == "nu").unwrap();
    assert_eq!(
        (&nu["label"], &nu["args"]),
        (&json!("Nushell"), &json!(["-l"]))
    );
    assert!(Path::new(nu["program"].as_str().unwrap()).starts_with(&bin));

    // 敲进去的一行：程序加了引号要 `^`，有单引号的改写成双引号
    let new = [
        "session", "new", "-q", "--shell", "nu", "--", "my tool", "a b", "it's", "x",
    ];
    let term = home.kuai(&new);
    let line = r#"~/app> ^'my tool' 'a b' "it's" x"#;
    home.wait("敲进去的一行", || {
        let screen = home.kuai(&["session", "capture", &term]);
        screen.contains(line).then_some(())
    });
    // 写完整路径的也认得
    let nu = nu["program"].as_str().unwrap();
    let term = home.kuai(&["session", "new", "-q", "--shell", nu, "--", "echo", "c d"]);
    home.wait("敲进去的一行", || {
        let screen = home.kuai(&["session", "capture", &term]);
        screen.contains("~/app> echo 'c d'").then_some(())
    });
    let err = home.fails(&["session", "new", "--shell", "xonsh"]);
    assert!(err.contains("未找到 shell：xonsh"), "{err}");

    // 停用了：照自带的写法
    home.kuai(&["plugin", "disable", "nushell"]);
    let term = home.kuai(&["session", "new", "-q", "--shell", nu, "--", "echo", "it's"]);
    home.wait("敲进去的一行", || {
        let screen = home.kuai(&["session", "capture", &term]);
        screen.contains(r"~/app> echo 'it'\''s'").then_some(())
    });
}

#[test]
fn 额度_opencode_budget() {
    let Some(mut home) = Home::new() else { return };
    let service = Server::new(|asked| {
        match asked
            .line
            .starts_with("GET /api/experimental/session/stats?")
        {
            true => (200, json!({ "data": { "cost": 12.344 } })),
            false => (404, json!({})),
        }
    });
    home.env = vec![(
        "XDG_STATE_HOME".into(),
        home.dir.join("state").to_string_lossy().into_owned(),
    )];
    let state = home.write(
        "state/opencode/service.json",
        &json!({ "url": service.url, "password": "pw" }).to_string(),
    );
    // 没装的时候 OpenCode 没有额度可查
    let err = home.fails(&["quota", "--provider", "opencode"]);
    assert!(err.contains("--provider"), "{err}");
    home.add("opencode-budget");
    let read = |args: &[&str]| {
        let mut all = vec!["quota", "--provider", "opencode"];
        all.extend(args);
        home.json(&all)
    };
    // 没填预算：说该怎么办
    let (ok, out, err) = home.run(&["quota", "--provider", "opencode"]);
    assert!(
        ok && out.is_empty() && err.contains("OpenCode：请在插件的设置中填写每月预算"),
        "{out}\n{err}"
    );
    // 填了马上能读，不用等一分钟再试
    home.kuai(&["plugin", "config", "opencode-budget", "budget=50"]);
    let quota = read(&[]);
    let account = &quota["accounts"][0];
    assert_eq!(account["plan"], "$12.34 / $50", "{quota}");
    let window = &account["windows"][0];
    assert_eq!(
        (window["span"].as_str(), window["used"].as_u64()),
        (Some("30d"), Some(25))
    );
    assert!(
        window["resets"].is_number() || window["resets"].is_string(),
        "{window}"
    );
    let asked = service.next("花费的请求");
    assert!(
        asked
            .headers
            .contains("authorization: basic b3blbmnvzgu6chc="),
        "{}",
        asked.headers
    );

    // 服务停了：照上次读到的，写明是什么时候的
    std::fs::remove_file(state).unwrap();
    let quota = read(&["--refresh"]);
    let plan = quota["accounts"][0]["plan"].as_str().unwrap();
    let since = plan.strip_prefix("$12.34 / $50 · ").unwrap_or_default();
    assert!(since.contains(':'), "{quota}");
}

/// 用到公共那几样的一个插件：谁发起的、中途问人、进度、自己的密钥、字段的选项、停手、往会话插字。
const KIT: (&str, &str) = (
    r#"
protocol = 4
name = "kit"
version = "0.1.0"
about = "公共的几样"
run = ["node", "main.js"]

[[setting]]
id = "token"
kind = "secret"

[[setting]]
id = "project"
source = true

[[setting]]
id = "server"
default = "https://a.example"
endpoint = true

[[setting]]
id = "port"
kind = "number"
default = 8795

[[command]]
id = "login"
name = "登录"
where = ["repo"]

[[command]]
id = "who"
name = "看看"
where = ["repo"]

[[command]]
id = "slow"
name = "慢慢做"
where = ["repo"]

[[command]]
id = "write"
name = "写一句"
where = ["session"]

[[command]]
id = "gone"
name = "插进没了的会话"
where = ["repo"]

[[command]]
id = "serve"
name = "打开主机上的网页"
where = ["repo"]

[[command]]
id = "leak"
name = "把令牌写得到处都是"
where = ["repo"]

[[command]]
id = "odd"
name = "回答不对"
where = ["repo"]

[[command]]
id = "elsewhere"
name = "别的系统上的"
where = ["repo"]
os = ["macos"]

[[command]]
id = "phone"
name = "手机上的"
where = ["repo"]
clients = ["mobile"]

[[future]]
id = "x"
"#,
    r#"
const { execFileSync } = require("node:child_process");
const { askUser, keep, log, progress, serve, settings } = require("./kuai.js");
const commands = {
  async login(by) {
    const fields = [{ id: "code", label: "验证码", kind: "secret", required: true }];
    let errors = {};
    for (;;) {
      const { code } = await askUser(by, { title: "登录", fields, errors });
      if (code === "right-1234") {
        await keep.set("session", `kept-${code}`);
        return { message: "已登录" };
      }
      errors = { code: "验证码不正确" };
    }
  },
  who: async (by) => ({
    message: JSON.stringify({
      lang: by.lang,
      client: by.client,
      kept: await keep.get("session"),
      bin: execFileSync(process.env.KUAI_BIN, ["--version"], { encoding: "utf8" }).trim(),
    }),
  }),
  slow: (by, signal) =>
    new Promise(() => {
      progress(by, { text: "开始", done: 1, total: 4 });
      signal.addEventListener("abort", () => log("停手了"));
    }),
  write: async () => ({ message: "写好了", insert: { text: "echo in\u001bserted\n" }, open: { session: "none" } }),
  gone: async () => ({ message: "写好了", insert: { session: "t999", text: "x" }, open: { file: "/none/x" } }),
  serve: async () => ({ url: "http://localhost:3000/app", insert: { text: "x" } }),
  async leak() {
    process.stdout.write(`顺手写的 ${settings.token}\n`);
    process.stderr.write(`标准错误 ${settings.token}\n${"长".repeat(30000)}\n`);
    log(JSON.stringify({ token: settings.token }));
    throw new Error(`登录失败 ${settings.token}`);
  },
  odd: async () => ({ message: 5 }),
};
serve({
  "command.run": ({ command, by }, { signal }) => commands[command](by, signal),
  "field.options": ({ for: of, field, values, query }) => ({
    options: [`${of} ${field} ${values.token} ${settings.token}`, `server ${values.server}`]
      .filter((value) => value.includes(query))
      .map((value) => ({ value })),
  }),
});
"#,
);

#[test]
fn 公共的几样_谁发起的_问人_密钥_选项_停手_插字() {
    let Some(home) = Home::new() else { return };
    home.write("kit/plugin.toml", KIT.0);
    home.write("kit/main.js", KIT.1);
    std::fs::copy(repo("plugins/sdk/kuai.js"), home.dir.join("kit/kuai.js")).unwrap();
    let said = home.kuai(&["plugin", "add", "./kit"]);
    assert!(said.contains("此版本不支持：future"), "{said}");
    home.kuai(&["plugin", "remove", "kit", "--yes"]);
    home.kuai(&["plugin", "dev", "kit"]);

    // 照系统、照哪一端筛；看得到它带来什么
    let commands = home.kuai(&["plugin", "commands", "-q"]);
    let known = [
        "login", "who", "slow", "write", "gone", "serve", "leak", "odd",
    ];
    assert_eq!(commands, known.map(|id| format!("kit/{id}")).join("\n"));
    let shown = home.kuai(&["plugin", "show", "kit"]);
    assert!(
        shown.contains("公共的几样") && shown.contains("kit/phone"),
        "{shown}"
    );

    // 密码类的只写名称：从标准输入读；不在设置文件里；给选项的时候带着
    let (ok, _, err) = home.typed(&["plugin", "config", "kit", "token"], "s3cret-token\r\n");
    assert!(ok, "{err}");
    let kept = |name: &str| std::fs::read_to_string(home.dir.join(".kuai").join(name)).unwrap();
    assert!(!kept("plugin-settings.json").contains("s3cret-token"));
    assert!(kept("plugin-secrets.json").contains("s3cret-token"));
    let options = |more: &[&str]| {
        let args = ["plugin", "options", "kit", "setting", "project"];
        home.kuai(&[&args[..], more, &["-q"]].concat())
    };
    assert_eq!(
        options(&["setting"]),
        "setting project s3cret-token s3cret-token"
    );
    assert_eq!(
        options(&["setting", "--with", "token=new"]),
        "setting project new s3cret-token"
    );
    let err = home.fails(&["plugin", "options", "kit", "setting", "token"]);
    assert!(err.contains("没有这个字段"), "{err}");
    // 没填的写着默认值；正在填的地址不是存密码时的那个，不给它密码
    let shown = home.kuai(&["plugin", "config", "kit"]);
    assert!(
        shown.contains("8795（默认）") && shown.contains("已填"),
        "{shown}"
    );
    assert_eq!(
        options(&["setting", "--with", "server=https://b.example"]),
        "setting project undefined s3cret-token"
    );
    // 改了地址要重填密码；等号后面空着是清掉
    let config = |values: &[&str], input: &str| {
        home.typed(&[&["plugin", "config", "kit"], values].concat(), input)
    };
    let (ok, _, err) = config(&["server=https://b.example"], "");
    assert!(
        !ok && err.contains("「server」已更改，请重新填写「token」"),
        "{err}"
    );
    let (ok, _, err) = config(&["server=https://b.example", "token"], "");
    assert!(!ok && err.contains("请填写「token」"), "{err}");
    let (ok, _, err) = config(&["server=https://b.example", "port=80", "token"], "other\n");
    assert!(ok, "{err}");
    // 没用 --with 写的照存着的
    assert_eq!(options(&["server"]), "server https://b.example");
    assert_eq!(options(&["setting"]), "setting project other other");
    let set = || {
        let shown = home.json(&["plugin", "config", "kit"]);
        (shown["values"].clone(), shown["set"].clone())
    };
    assert_eq!(set().1, json!(["token"]));
    let (ok, _, err) = config(&["server=", "port=", "token="], "");
    assert!(ok, "{err}");
    assert_eq!(set(), (json!({}), json!([])));
    let (ok, _, err) = config(&["token"], "s3cret-token");
    assert!(ok, "{err}");

    // 问人：没人答是取消；答错了再问；答对了存下，插件重起过还在
    let run = |command: &str, more: &[&str]| {
        let command = format!("kit/{command}");
        let args = ["plugin", "run", command.as_str(), "--repo", "."];
        home.run(&[&args[..], more].concat())
    };
    for more in [&[][..], &["--answer", "code=wrong-1234"]] {
        let (ok, _, err) = run("login", more);
        assert!(!ok && err.contains("已取消"), "{err}");
    }
    let (ok, out, err) = run("login", &["--answer", "code=right-1234"]);
    assert!(ok && out == "已登录", "{out}\n{err}");
    // 收发记录里没有密码
    let no_secrets = || {
        let log = home.kuai(&["plugin", "log", "kit"]);
        for secret in ["s3cret-token", "right-1234"] {
            assert!(log.contains("***") && !log.contains(secret), "{log}");
        }
    };
    no_secrets();
    home.write("kit/changed.txt", "1");
    let who = home.wait("重起后还读得到存的", || {
        let (ok, out, err) = run("who", &[]);
        assert!(ok, "{err}");
        let who: Value = serde_json::from_str(&out).unwrap();
        (!home.log().is_empty()).then_some(who)
    });
    assert_eq!(
        (&who["lang"], &who["client"]),
        (&json!("zh-CN"), &json!("cli"))
    );
    assert_eq!(who["kept"], "kept-right-1234");
    assert_eq!(who["bin"], home.kuai(&["--version"]));

    // 进度当一块块发来；断开了插件知道
    let ask = json!({
        "plugin": "kit", "command": "slow", "progress": true,
        "target": { "kind": "repo", "path": home.dir },
    });
    let mut child = (home.command().args(["api", "plugin.run", &ask.to_string()]))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let told: Value = serde_json::from_str(&line).unwrap();
    let progress = json!({ "plugin": "kit", "text": "开始", "done": 1, "total": 4 });
    assert_eq!(told["progress"], progress);
    child.kill().unwrap();
    child.wait().unwrap();
    home.wait("停手", || {
        let log = home.kuai(&["plugin", "log", "kit"]);
        log.contains("停手了").then_some(())
    });

    // 要插的字原样交回来，写明是哪个会话；要跳过去的会话不在了，附一句
    let term = home.kuai(&["session", "new", "-q"]);
    let ask = json!({
        "plugin": "kit", "command": "write", "target": { "kind": "session", "session": term },
    });
    let done: Value =
        serde_json::from_str(&home.kuai(&["api", "plugin.run", &ask.to_string()])).unwrap();
    let insert = json!({ "session": term, "text": "echo inserted" });
    assert_eq!(
        done,
        json!({ "message": "写好了\n会话已结束", "insert": insert })
    );
    // 命令行：没有对话的会话直接插进去，没有按回车
    let done = home.json(&["plugin", "run", "kit/write", "--session", &term]);
    assert_eq!(done, json!({ "message": "写好了\n会话已结束" }));
    home.wait("插进去的字", || {
        let screen = home.kuai(&["session", "capture", &term]);
        (screen.matches("echo inserted").count() == 1).then_some(())
    });

    // 会话没了：别的照样做完，附一句
    let (ok, out, err) = run("gone", &[]);
    assert!(ok, "{err}");
    assert_eq!(out, "写好了\n会话已结束，未能插入文字\n文件不存在：/none/x");
    let ask = json!({ "term": "t999", "text": "x" });
    let err = home.fails(&["api", "session.insert", &ask.to_string()]);
    assert!(err.contains("会话已结束"), "{err}");
    // 没有会话可插的附一句；主机自己的网址标出来
    assert_eq!(
        home.json(&["plugin", "run", "kit/serve", "--repo", "."]),
        json!({ "message": "没有可插入的会话", "url": "http://localhost:3000/app", "local": true })
    );
    // 报的错、日志里的密码遮掉；往标准输出写的别的字记下来，不碍事；太长的一行截断
    let (ok, _, err) = run("leak", &[]);
    assert!(!ok && err.contains("登录失败 ***"), "{err}");
    let log = home.wait("记进日志", || {
        let log = home.log();
        log.contains("{\"token\":\"***\"}").then_some(log)
    });
    for said in [
        "Unexpected non-message line on stdout: 顺手写的 ***",
        "标准错误 ***",
        "长长…",
    ] {
        assert!(log.contains(said), "{said}\n{log}");
    }
    assert!(!log.contains("s3cret-token"), "{log}");
    let (ok, _, err) = run("odd", &[]);
    assert!(!ok && err.contains("command.run 的回答格式错误"), "{err}");
    no_secrets();

    // 停用着的、没装的说得清是哪样
    home.kuai(&["plugin", "disable", "kit"]);
    let (ok, _, err) = run("who", &[]);
    assert!(!ok && err.contains("插件「kit」未启用"), "{err}");
    let err = home.fails(&["plugin", "run", "none/who", "--repo", "."]);
    assert!(err.contains("插件「none」未安装"), "{err}");
    home.kuai(&["plugin", "enable", "kit", "--yes"]);
    let err = home.fails(&["plugin", "run", "kit/none", "--repo", "."]);
    assert!(err.contains("没有这条命令"), "{err}");

    // 卸载时留下的说得出，之后还能删；不留数据的卸载，存的密码一起删
    let left = || {
        let read = |name: &str| std::fs::read_to_string(home.dir.join(".kuai").join(name));
        let all = ["plugin-secrets.json", "plugin-settings.json"].map(|name| read(name));
        all.map(|text| text.unwrap_or_default().contains("kit"))
    };
    let (ok, _, err) = config(&["port=81"], "");
    assert!(ok, "{err}");
    let said = home.kuai(&["plugin", "remove", "kit", "--yes"]);
    assert!(said.contains("kuai plugin remove kit --data"), "{said}");
    assert_eq!(left(), [true, true]);
    let err = home.fails(&["plugin", "remove", "kit", "--data"]);
    assert!(err.contains("未安装") && err.contains("--yes"), "{err}");
    home.kuai(&["plugin", "remove", "kit", "--data", "--yes"]);
    assert_eq!(left(), [false, false]);
    let err = home.fails(&["plugin", "remove", "kit", "--data", "--yes"]);
    assert!(err.contains("也没有留下"), "{err}");
}

/// 起几个听着口的程序：两个脱离了插件的（像共用的后台服务）、一个没有的。口写进 `<目录>/<名字>`，收到字就
/// 退出，最多活一分钟。
const STARTER: (&str, &str) = (
    r#"
protocol = 4
name = "starter"
version = "0.1.0"
run = ["node", "main.js"]

[[command]]
id = "go"
name = "起"
where = ["repo"]
"#,
    r#"
const { spawn } = require("node:child_process");
const path = require("node:path");
const { serve } = require("./kuai.js");

const LISTEN = `
const fs = require("node:fs");
const file = process.argv[1];
const server = require("node:net").createServer((one) => one.on("data", () => process.exit()).on("error", () => {}));
server.listen(0, "127.0.0.1", () => {
  fs.writeFileSync(file + ".tmp", String(server.address().port));
  fs.renameSync(file + ".tmp", file);
});
setTimeout(() => process.exit(), 60000);
`;

serve({
  "command.run": ({ target }) => {
    for (const [name, detached] of [["shared", true], ["idle", true], ["tool", false]]) {
      const args = ["-e", LISTEN, path.join(target.path, name)];
      spawn(process.execPath, args, { detached, stdio: "ignore", windowsHide: true }).unref();
    }
    return {};
  },
});
"#,
);

#[test]
fn 停插件时_它起的一起结束_别处正连着的后台服务留下() {
    let Some(home) = Home::new() else { return };
    home.write("starter/plugin.toml", STARTER.0);
    home.write("starter/main.js", STARTER.1);
    std::fs::copy(
        repo("plugins/sdk/kuai.js"),
        home.dir.join("starter/kuai.js"),
    )
    .unwrap();
    home.kuai(&["plugin", "dev", "starter"]);
    home.kuai(&["plugin", "run", "starter/go", "--repo", "."]);
    let port = |name: &str| {
        home.wait(name, || {
            let text = std::fs::read_to_string(home.dir.join(name)).ok()?;
            text.parse::<u16>().ok()
        })
    };
    let connect = |port: u16| TcpStream::connect(("127.0.0.1", port));
    let (shared, idle, tool) = (port("shared"), port("idle"), port("tool"));
    let mut held = connect(shared).unwrap();
    let mut other = connect(tool).unwrap();
    // 等它们接上：接了才算连着
    std::thread::sleep(Duration::from_millis(300));
    home.kuai(&["plugin", "disable", "starter"]);
    // 断开了：读到头，或者报错
    other.set_read_timeout(Some(TIMEOUT)).unwrap();
    let ended = other.read(&mut [0]);
    assert!(
        !matches!(&ended, Err(err) if matches!(err.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)),
        "插件起的没有结束"
    );
    std::thread::sleep(Duration::from_millis(500));
    held.write_all(b"x").expect("别处正连着的后台服务留下");
    home.wait("收到字就退出", || {
        connect(shared).is_err().then_some(())
    });
    // 没人连着的：Windows 上结束，Linux 上它自成一个会话，留着
    match connect(idle) {
        Ok(mut left) => {
            assert!(!cfg!(windows), "没人连着的后台服务结束");
            left.write_all(b"x").unwrap();
        }
        Err(_) => assert!(cfg!(windows), "自成一个会话的留着"),
    }
}

#[test]
fn 插件起的占着它的目录_更新_卸载头一次就成() {
    let Some(home) = Home::new() else { return };
    let manifest = STARTER.0.replace("starter", "sitter");
    home.write("sitter/plugin.toml", &manifest);
    // 起两层，都在插件的目录里
    home.write(
        "sitter/main.js",
        r#"
const { spawn } = require("node:child_process");
const { serve } = require("./kuai.js");

const STAY = "setInterval(() => {}, 1000);";
const CODE = `
require("node:child_process").spawn(process.execPath, ["-e", "${STAY}"], { stdio: "ignore" });
console.log("好");
${STAY}
`;

serve({
  "command.run": async () => {
    const options = { cwd: __dirname, stdio: ["ignore", "pipe", "ignore"], windowsHide: true };
    const one = spawn(process.execPath, ["-e", CODE], options);
    await new Promise((done) => one.stdout.once("data", done));
    return {};
  },
});
"#,
    );
    let dir = home.dir.join("sitter");
    std::fs::copy(repo("plugins/sdk/kuai.js"), dir.join("kuai.js")).unwrap();
    home.kuai(&["plugin", "add", "./sitter", "-q"]);
    let go = || {
        home.kuai(&["plugin", "enable", "sitter", "--yes"]);
        home.kuai(&["plugin", "run", "sitter/go", "--repo", "."]);
    };
    for (now, next) in [("0.1.0", "0.2.0"), ("0.2.0", "0.3.0")] {
        go();
        home.write("sitter/plugin.toml", &manifest.replace("0.1.0", next));
        home.kuai(&["plugin", "update", "sitter"]);
        let listed = home.json(&["plugin", "list"]);
        let mut all = listed["plugins"].as_array().unwrap().iter();
        let one = all.find(|one| one["name"] == "sitter").unwrap();
        assert_eq!(one["version"], next, "从 {now} 更新");
    }
    go();
    home.kuai(&["plugin", "remove", "sitter", "--yes"]);
    assert!(!home.dir.join(".kuai/plugins/sitter").exists());
}

/// 在 `dir` 里用 Python 跑一段代码；没有 Python 的是 None。
fn python(dir: &Path, code: &str) -> Option<()> {
    let run = |name: &str, code: &str| {
        (Command::new(name).args(["-X", "utf8", "-c", code]))
            .current_dir(dir)
            .output()
            .is_ok_and(|out| out.status.success())
    };
    let Some(name) = ["python3", "python"].into_iter().find(|name| run(name, "")) else {
        return missing("Python");
    };
    assert!(run(name, code), "{code}");
    Some(())
}

#[test]
fn 文件预览_sqlite_用_python_写的() {
    let Some(home) = Home::new() else { return };
    let made = python(
        &home.dir,
        "import sqlite3\n\
         base = sqlite3.connect('订单.db')\n\
         base.execute('CREATE TABLE t (n)')\n\
         base.execute('INSERT INTO t VALUES (?)', ('螺丝',))\n\
         base.commit()",
    );
    if made.is_none() {
        return;
    }
    home.add("sqlite");
    let file = home.dir.join("订单.db").to_string_lossy().into_owned();
    let preview = home.json(&["fs", "preview", &file]);
    assert_eq!(preview["by"], "sqlite/sqlite");
    assert_eq!(
        preview["sheets"],
        json!([
            { "name": "结构", "rows": [
                ["名称", "种类", "行数", "建表语句"],
                ["t", "表", "1", "CREATE TABLE t (n)"],
            ], "head": true },
            { "name": "t", "rows": [["n"], ["螺丝"]], "head": true },
        ])
    );
    let bad = home.write("坏的.db", "not a database");
    assert!(home.fails(&["fs", "preview", &bad]).contains("文件已损坏"));

    // Python 没在插件的目录里写编译的缓存：确认过的还算数
    let dir = home.dir.join(".kuai").join("plugins").join("sqlite");
    assert!(dir.join("main.py").is_file() && !dir.join("__pycache__").exists());
}

/// 报给各端的「这台主机上另有的」（`fr_core::program::Hosted`）：订阅会话列表，快照里带着。
fn hosted(home: &Home) -> Value {
    let ask = json!({ "topics": ["sessions"] }).to_string();
    let mut child = (home.command().args(["api", "events.subscribe", &ask]))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    out.read_line(&mut line).unwrap();
    let _ = child.kill();
    let _ = child.wait();
    let first: Value = serde_json::from_str(&line).unwrap();
    let mut items = first["snapshot"].as_array().unwrap().iter();
    let found = items.find(|item| item["kind"] == "programs");
    found.unwrap()["data"].clone()
}

/// 随 Kuai 提供的几家编成的独立程序（`examples/standalone.rs`）。`cargo test` 顺带编，单跑这个文件时自己编。
fn standalone() -> Option<PathBuf> {
    let name = format!("standalone{}", std::env::consts::EXE_SUFFIX);
    if let Some(kuaid) = std::env::var_os("KUAID_BIN") {
        let beside = PathBuf::from(kuaid).with_file_name(name);
        return beside
            .is_file()
            .then_some(beside)
            .or_else(|| missing("standalone"));
    }
    if std::env::var_os("CI").is_none() {
        let done = Command::new(env!("CARGO"))
            .args(["build", "-q", "-p", "kuaid", "--example", "standalone"])
            .status();
        assert!(done.is_ok_and(|status| status.success()));
    }
    let kuaid = Path::new(env!("CARGO_BIN_EXE_kuaid"));
    Some(kuaid.with_file_name("examples").join(name))
}

/// 随 Kuai 提供的 `name`（`plugins/builtin/` 里的目录）用独立的程序当另装的装上、启用，名字写成 `…-copy`。
/// 清单只加一行怎么运行。回检查时说的。
fn add_builtin(home: &Home, program: &Path, name: &str) -> String {
    let source = repo("plugins/builtin").join(name);
    let dir = home.dir.join("copies").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    if source.join("samples").is_dir() {
        copy_dir(&source.join("samples"), &dir.join("samples"));
    }
    let exe = program.file_name().unwrap().to_string_lossy();
    link(program, &dir.join(&*exe));
    let manifest = std::fs::read_to_string(source.join("plugin.toml")).unwrap();
    let named = format!("name = \"{name}-official\"");
    assert!(manifest.contains(&named), "{manifest}");
    let copy = format!("name = \"{name}-copy\"\nrun = [\"./{exe}\", \"{name}-official\"]");
    std::fs::write(dir.join("plugin.toml"), manifest.replacen(&named, &copy, 1)).unwrap();
    let dir = dir.to_string_lossy().into_owned();
    let checked = home.kuai(&["plugin", "check", &dir]);
    assert!(checked.contains("握手：通过"), "{checked}");
    home.kuai(&["plugin", "add", &dir, "-q"]);
    home.kuai(&["plugin", "enable", &format!("{name}-copy"), "--yes"]);
    checked
}

/// 它们编进了 kuaid，容易不知不觉用上内部的东西：编成独立的程序当另装的装上，各用一遍。
#[test]
fn 随_kuai_提供的几家编成独立的程序_当另装的一样用() {
    let Some(mut home) = Home::new() else { return };
    let Some(program) = standalone() else { return };
    // 默认的配置目录在主目录下（Linux 的 `HOME` 已经是它）
    let own = home.dir.to_string_lossy().into_owned();
    home.env = vec![("USERPROFILE".into(), own)];

    // 样本：认画面、认选项都和编进来的一样
    for name in ["claude", "codex"] {
        let checked = add_builtin(&home, &program, name);
        assert!(checked.contains("，0 个不一致"), "{checked}");
        home.kuai(&["plugin", "use", name, &format!("{name}-copy")]);
    }
    // 一个目录下有过的对话、其中一个的记录
    let code = home.dir.join("code");
    let id = "01900000-aaaa-7000-8000-000000000001";
    let slug: String = (code.to_string_lossy().chars())
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let at = "2026-12-20T09:00:00.000Z";
    let asked = json!({ "role": "user", "content": "看一下构建" });
    let said = json!({ "role": "assistant", "model": "m", "content": [{ "type": "text", "text": "构建通过" }] });
    let lines = |all: &[Value]| -> String { all.iter().map(|one| format!("{one}\n")).collect() };
    let claude = [
        json!({ "type": "user", "uuid": "u1", "parentUuid": null, "origin": { "kind": "human" },
                "timestamp": at, "message": asked }),
        json!({ "type": "assistant", "uuid": "a1", "parentUuid": "u1", "timestamp": at, "message": said }),
    ];
    home.write(
        &format!(".claude/projects/{slug}/{id}.jsonl"),
        &lines(&claude),
    );
    let meta = json!({ "id": id, "cwd": code, "source": "cli", "cli_version": "0.179.0", "timestamp": at });
    let event =
        |payload: Value| json!({ "timestamp": at, "type": "event_msg", "payload": payload });
    let item = |kind: &str, text: &str| {
        let item =
            json!({ "type": kind, "id": kind, "content": [{ "type": "text", "text": text }] });
        event(json!({ "type": "item_completed", "turn_id": "t1", "item": item }))
    };
    let codex = [
        json!({ "timestamp": at, "type": "session_meta", "payload": meta }),
        event(json!({ "type": "task_started", "turn_id": "t1" })),
        item("UserMessage", "看一下构建"),
        item("AgentMessage", "构建通过"),
    ];
    let rollout = format!(".codex/sessions/2026/12/20/rollout-2026-12-20T17-00-00-{id}.jsonl");
    home.write(&rollout, &lines(&codex));
    for name in ["claude", "codex"] {
        let ask = json!({ "program": name, "cwd": code });
        let listed = home.api("conversations.list", ask);
        assert_eq!(listed["sessions"][0]["title"], "看一下构建", "{listed}");
        let read = home.api("chat.read", json!({ "ref": listed["sessions"][0]["ref"] }));
        assert!(read["items"].to_string().contains("构建通过"), "{read}");
        assert!(home.log().contains(&format!("{name}-copy@0.1.0 started")));
        assert!(!home.log().contains(&format!("{name}-official@")));
    }
    // 没有服务可问的：起得来
    add_builtin(&home, &program, "opencode");

    // 预览：另装的先；能指定由谁打开，停用了指定的回到自动
    add_builtin(&home, &program, "office");
    let word = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>你好</w:t></w:r></w:p></w:body></w:document>"#;
    let file = home.dir.join("说明.docx");
    std::fs::write(&file, zip(&[("word/document.xml", word)])).unwrap();
    let file = file.to_string_lossy().into_owned();
    let by = || {
        let preview = home.json(&["fs", "preview", &file]);
        assert!(preview["text"].as_str().unwrap().contains("你好"));
        preview["by"].as_str().unwrap().to_string()
    };
    assert_eq!(by(), "office-copy/word");
    let shown = home.kuai(&["plugin", "use", ".DOCX", "office-official"]);
    assert!(shown.contains("指定 office-official/word"), "{shown}");
    assert_eq!(by(), "office-official/word");
    let list = home.json(&["plugin", "list"]);
    let docx = (list["openers"].as_array().unwrap().iter()).find(|one| one["extension"] == "docx");
    assert_eq!(
        *docx.unwrap(),
        json!({
            "extension": "docx",
            "by": "office-official/word", "pick": "office-official/word",
            "candidates": ["office-copy/word", "office-official/word"],
        })
    );
    // 各端也照指定的打开
    let told = hosted(&home);
    assert_eq!(told["openers"]["docx"], "office-official/word", "{told}");
    home.kuai(&["plugin", "use", ".docx", "auto"]);
    assert_eq!(by(), "office-copy/word");
    assert!(hosted(&home).get("openers").is_none());
    home.kuai(&["plugin", "use", ".docx", "office-copy/word"]);
    home.kuai(&["plugin", "disable", "office-copy"]);
    assert_eq!(by(), "office-official/word");
    assert!(home.json(&["plugin", "list"]).get("openers").is_none());
    let wrong = home.fails(&["plugin", "use", ".pdf", "office-official"]);
    assert!(wrong.contains("不能打开 .pdf 文件"), "{wrong}");

    // 通知渠道
    add_builtin(&home, &program, "notify");
    let server = Server::new(|_| (200, json!({})));
    let url = format!("url={}", server.url);
    let channel = home.kuai(&["notify", "add", "notify-copy/webhook", &url, "-q"]);
    home.kuai(&["notify", "test", &channel]);
    assert_eq!(server.next("测试通知").line, "POST /");

    // 触发器
    add_builtin(&home, &program, "triggers");
    let watched = home.write("watched/a.txt", "1");
    let with = format!("path={watched}");
    let task = [
        "task",
        "add",
        "--name",
        "构建",
        "--repo",
        "-",
        "--command",
        "echo",
        "--prompt",
        "built",
        "--on",
        "triggers-copy/file",
        "--with",
        &with,
        "--enabled",
        "yes",
    ];
    home.kuai(&task);
    home.wait("触发器挂上了", || {
        (home.log().contains("triggers-copy@0.1.0 started")).then_some(())
    });
    let mut turn = 1;
    home.wait("改了文件，任务运行了", || {
        // 挂上以后改的才算：没等到就再改一次
        turn += 1;
        std::fs::write(&watched, turn.to_string()).unwrap();
        std::thread::sleep(Duration::from_secs(4));
        let runs = home.json(&["task", "runs", "构建"]);
        let runs = runs["items"].as_array().unwrap();
        runs.iter()
            .any(|run| run["cause"].is_string())
            .then_some(())
    });
}

/// 页面要两秒才打开得完，这中间就不看了：它打开完以后要有人关，不然它的定时器一直转。
#[test]
fn 页面_没打开完就关了_打开完再关() {
    let Some(home) = Home::new() else { return };
    let manifest = "protocol = 4\nname = \"slow\"\nversion = \"0.1.0\"\nrun = [\"node\", \"main.js\"]\n\
                    [uses]\n[[page]]\nid = \"board\"\nname = \"看板\"\nname_en = \"Board\"\n";
    // 每问一次写一行；`every` 是开着的时候隔多久问一次
    let main = "\
        const fs = require('node:fs');\n\
        const kuai = require('./kuai.js');\n\
        const say = (text) => fs.appendFileSync(`${kuai.dataDir()}/said.txt`, `${text}\\n`);\n\
        const pages = kuai.pages({ board: {\n\
          every: 100,\n\
          close: () => say('close'),\n\
          async show(view) {\n\
            say(view.last.blocks ? 'again' : 'open');\n\
            if (!view.last.blocks) await new Promise((done) => setTimeout(done, 2000));\n\
            return { blocks: [{ kind: 'text', text: String(Date.now()) }] };\n\
          },\n\
        } });\n\
        kuai.serve({ ...pages.methods }, { on: pages.on });\n";
    let dir = home.write("slow/plugin.toml", manifest);
    home.write("slow/main.js", main);
    let sdk = std::fs::read_to_string(repo("plugins/sdk/kuai.js")).unwrap();
    home.write("slow/kuai.js", &sdk);
    let dir = Path::new(&dir).parent().unwrap().to_string_lossy();
    home.kuai(&["plugin", "add", &dir, "-q"]);
    home.kuai(&["plugin", "enable", "slow", "--yes"]);
    let mut viewing = (home.command().args(["plugin", "view", "slow/board"]))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let file = home.dir.join(".kuai/plugin-data/slow/said.txt");
    let said = || std::fs::read_to_string(&file).unwrap_or_default();
    home.wait("开始打开", || said().contains("open").then_some(()));
    viewing.kill().unwrap();
    viewing.wait().unwrap();
    home.wait("打开完，关了", || {
        said().contains("close").then_some(())
    });
    // 关了以后不再问
    let then = said();
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(said(), then);
}

#[test]
fn 生成的插件_不改就能用_开发模式() {
    let Some(home) = Home::new() else { return };
    home.kuai(&["plugin", "new", "my-tool"]);
    let checked = home.kuai(&["plugin", "check", "my-tool"]);
    assert!(checked.contains("握手：通过"), "{checked}");
    // 清单写了、代码没接的说得出；最上面才有的写到了表后面，说往哪挪
    let kept = ["plugin.toml", "main.js"].map(|name| {
        let file = home.dir.join("my-tool").join(name);
        (std::fs::read_to_string(&file).unwrap(), file)
    });
    let [(manifest, _), (code, _)] = &kept;
    let more = "resident = true\n[[preview]]\nid = \"csv\"\nextensions = [\"csv\"]\n";
    home.write("my-tool/plugin.toml", &format!("{manifest}\n{more}"));
    home.write(
        "my-tool/main.js",
        &code.replace("\"command.run\"", "\"command.runs\""),
    );
    let err = home.fails(&["plugin", "check", "my-tool"]);
    for wrong in [
        "清单写了 [[command]] hello，代码中没有方法 command.run",
        "清单写了 [[preview]] csv，代码中没有方法 preview.open",
        "清单中的 resident 写在 [[",
    ] {
        assert!(err.contains(wrong), "{wrong}\n{err}");
    }
    for (text, file) in &kept {
        std::fs::write(file, text).unwrap();
    }
    // 有东西的目录不动；目录名就是插件名，要合规矩
    assert!(home.fails(&["plugin", "new", "my-tool"]).contains("不为空"));
    assert!(
        home.fails(&["plugin", "new", "My Tool"])
            .contains("小写字母")
    );

    home.kuai(&["plugin", "dev", "my-tool"]);
    let file = home.write("a.txt", "a");
    let hello = |greeting: &str| {
        let said = home.kuai(&["plugin", "run", "my-tool/hello", "--file", &file]);
        assert_eq!(said, format!("{greeting}，{file}"));
    };
    hello("你好");
    home.kuai(&["plugin", "config", "my-tool", "greeting=早"]);
    hello("早");
    // 收发的消息看得到
    let log = home.kuai(&["plugin", "log", "my-tool"]);
    assert!(log.contains("command.run") && log.contains("早"), "{log}");

    if python(&home.dir, "").is_none() {
        return;
    }
    home.kuai(&["plugin", "new", "my-snake", "--lang", "python"]);
    let checked = home.kuai(&["plugin", "check", "my-snake"]);
    assert!(checked.contains("握手：通过"), "{checked}");
    home.kuai(&["plugin", "dev", "my-snake"]);
    let said = home.kuai(&["plugin", "run", "my-snake/hello", "--file", &file]);
    assert_eq!(said, format!("你好，{file}"));
    assert!(!home.dir.join("my-snake").join("__pycache__").exists());
}

/// 问人、存东西、答错的插件。
const SLOPPY: &str = r#"
const { askUser, keep, notify, serve } = require("./kuai.js");
serve({
  async "command.run"({ command, by }) {
    if (command !== "code") return { mesage: "好了" };
    const { code } = await askUser(by, { title: "验证码", fields: [{ id: "code", label: "验证码", required: true }] });
    await keep.set("last", code);
    notify("host.progres", {});
    return { message: await keep.get("last") };
  },
  "link.open": () => ({ copy: 3 }),
});
"#;

#[test]
fn 写插件时_不装也能问一句_写错的说得出是哪里() {
    let Some(home) = Home::new() else { return };
    home.kuai(&["plugin", "new", "my-tool"]);
    let run = |command: &str| {
        let target = json!({ "kind": "repo", "path": "/srv" });
        json!({ "command": command, "target": target }).to_string()
    };
    fn call<'a>(words: &[&'a str]) -> Vec<&'a str> {
        [&["plugin", "call", "my-tool"], words].concat()
    }
    // 照清单里的默认值起，也能给别的；几句一次问完
    let said = home.json(&call(&["command.run", &run("hello")]));
    assert_eq!(said, json!({ "message": "你好，/srv" }));
    let twice = [
        "command.run",
        &run("hello"),
        "command.run",
        &run("hello"),
        "--set",
        "greeting=早",
        "--json",
    ];
    let said = home.kuai(&call(&twice));
    assert_eq!(
        said.matches(r#"{"message":"早，/srv"}"#).count(),
        2,
        "{said}"
    );
    // 写错的方法、参数不发出去
    let err = home.fails(&call(&["command.rum"]));
    assert!(err.contains("未找到方法 command.rum"), "{err}");
    for (params, wrong) in [
        ("{", "格式错误：EOF"),
        (r#"{"command": 1}"#, "格式错误：command: invalid type"),
        (
            &run("hello").replace("path", "paht"),
            "无法识别的项：target.paht",
        ),
    ] {
        let err = home.fails(&call(&["command.run", params]));
        assert!(
            err.contains(&format!("command.run 的参数：{wrong}")),
            "{err}"
        );
    }

    // 它问的在终端里答，存的记到这次结束；答错的写明是哪一格
    home.write("my-tool/main.js", SLOPPY);
    let said = home.json(&call(&["command.run", &run("code"), "--answer", "code=42"]));
    assert_eq!(said, json!({ "message": "42" }));
    let err = home.fails(&call(&["command.run", &run("hello")]));
    assert!(err.contains("command.run：无法识别的项：mesage"), "{err}");
    let ask = json!({ "link": "a", "text": "#1" }).to_string();
    let err = home.fails(&call(&["link.open", &ask]));
    assert!(err.contains("link.open：格式错误：copy: "), "{err}");

    // 清单里写错的：检查时、开发模式里都提出来
    let manifest = home.dir.join("my-tool/plugin.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    let text = text.replace(
        "name_en = \"Say hello\"",
        "nmae_en = \"Say hello\"\nicon = \"no.svg\"",
    );
    std::fs::write(&manifest, text).unwrap();
    let wrong = [
        "清单中有无法识别的项：command[0].nmae_en",
        "无法使用图标 no.svg：文件不存在",
    ];
    let checked = home.fails(&["plugin", "check", "my-tool"]);
    let dev = (home.command().args(["plugin", "dev", "my-tool"]))
        .output()
        .unwrap();
    let dev = String::from_utf8_lossy(&dev.stderr).into_owned();
    let shown = home.kuai(&["plugin", "show", "my-tool"]);
    for wrong in wrong {
        for said in [&checked, &dev, &shown] {
            assert!(said.contains(wrong), "{wrong}\n{said}");
        }
    }
    // 开发模式的收发记录里，写错的只提醒一次
    for _ in 0..2 {
        home.kuai(&[
            "plugin",
            "run",
            "my-tool/hello",
            "--repo",
            &home.dir.to_string_lossy(),
        ]);
    }
    let log = home.kuai(&["plugin", "log", "my-tool"]);
    let told = "· Answer to command.run: Unrecognized keys: mesage";
    assert_eq!(log.matches(told).count(), 1, "{log}");
}
