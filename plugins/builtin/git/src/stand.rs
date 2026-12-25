//! 测试用的替身：假服务器、放替身命令的目录、临时的仓库。

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::Value;

/// 收到的一次请求。
#[derive(Debug, Clone, Default)]
pub struct Got {
    pub method: String,
    pub url: String,
    pub token: Option<String>,
    pub body: Value,
    /// 请求行和请求头
    pub head: String,
}

/// 状态码、内容、另加的响应头。
pub type Said = (u16, String, Vec<(&'static str, String)>);

pub fn say(status: u16, body: Value) -> Said {
    (status, body.to_string(), Vec::new())
}

type Answer = Box<dyn FnMut(&Got) -> Said + Send>;

/// 假服务器：照 `answer` 答，收到的都记着。不关，跟着测试进程结束。
#[derive(Clone)]
pub struct Server {
    pub port: u16,
    got: Arc<Mutex<Vec<Got>>>,
    answer: Arc<Mutex<Answer>>,
}

impl Server {
    pub fn new(answer: impl FnMut(&Got) -> Said + Send + 'static) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = Server {
            port: listener.local_addr().unwrap().port(),
            got: Arc::default(),
            answer: Arc::new(Mutex::new(Box::new(answer))),
        };
        let mine = server.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mine = mine.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream);
                    let Some(got) = read(&mut reader) else {
                        return;
                    };
                    let (status, body, headers) = (mine.answer.lock().unwrap())(&got);
                    mine.got().push(got);
                    let mut reply = format!("HTTP/1.1 {status} X\r\n");
                    for (name, value) in headers {
                        reply.push_str(&format!("{name}: {value}\r\n"));
                    }
                    let size = body.len();
                    reply.push_str(&format!(
                        "Content-Length: {size}\r\nConnection: close\r\n\r\n{body}"
                    ));
                    let _ = reader.into_inner().write_all(reply.as_bytes());
                });
            }
        });
        server
    }

    /// 以后照 `answer` 答。
    pub fn then(&self, answer: impl FnMut(&Got) -> Said + Send + 'static) {
        *self.answer.lock().unwrap() = Box::new(answer);
    }

    /// 以后都答这一样。
    pub fn always(&self, said: Said) {
        self.then(move |_| said.clone());
    }

    pub fn got(&self) -> MutexGuard<'_, Vec<Got>> {
        self.got.lock().unwrap()
    }

    /// 拿走收到的。
    pub fn take(&self) -> Vec<Got> {
        std::mem::take(&mut self.got())
    }

    pub fn host(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    pub fn web(&self) -> String {
        format!("http://{}", self.host())
    }
}

fn read(reader: &mut impl BufRead) -> Option<Got> {
    let mut got = Got::default();
    let mut size = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        got.head.push_str(&line);
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if got.method.is_empty() {
            let mut words = line.split(' ');
            got.method = words.next()?.into();
            got.url = words.next()?.into();
        } else if let Some((name, value)) = line.split_once(": ") {
            match name.to_ascii_lowercase().as_str() {
                "authorization" => got.token = Some(value.into()),
                "content-length" => size = value.parse().ok()?,
                _ => {}
            }
        }
    }
    let mut body = vec![0; size];
    reader.read_exact(&mut body).ok()?;
    if size > 0 {
        got.body = serde_json::from_slice(&body).unwrap();
    }
    Some(got)
}

/// 新建一个临时目录。
fn temp() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let at = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("kuai-git-{}-{at}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// 放仓库的临时目录，用完删掉。还不是仓库：自己 `git init`。
pub struct Repo {
    pub dir: PathBuf,
}

impl Repo {
    pub fn new() -> Repo {
        Repo { dir: temp() }
    }

    /// 在里面运行 git，要成；回它写的。不看这台机器上的配置。
    pub fn git(&self, args: &[&str]) -> String {
        let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
        let out = (std::process::Command::new("git").arg("-C").arg(&self.dir))
            .args(["-c", "user.name=dev", "-c", "user.email=dev@example.com"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", null)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}：{said}");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// 放着替身命令的目录，用完删掉。
pub struct Bin(pub PathBuf);

impl Bin {
    /// 命令 `name`：Windows 上是 `.cmd`，写 `windows`；别处是 sh 脚本，写 `unix`。
    pub fn new(name: &str, windows: &str, unix: &str) -> Bin {
        let dir = temp();
        if cfg!(windows) {
            std::fs::write(dir.join(format!("{name}.cmd")), windows).unwrap();
        } else {
            let file = dir.join(name);
            std::fs::write(&file, format!("#!/bin/sh\n{unix}\n")).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        Bin(dir)
    }

    pub fn path(&self) -> String {
        self.0.to_str().unwrap().into()
    }
}

impl Drop for Bin {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
