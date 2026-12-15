//! Codex 共用的服务（`codex.rs` 的 `Server`）整条路：kuaid 真的启动一个假的 `codex app-server`
//! （`tests/fake_codex.py`，把收到的每条消息连同进程号记在 `log.jsonl`）。几个会话共用一个进程、会话编号
//! 按线程设；休眠只退订线程，服务留着，下一句话在同一个进程里接着原来的线程；后台有命令的不休眠（按线程
//! 问），结束会话只清它自己的后台命令；服务没了各会话都知道，下一句话另起一个。没有 Python 的同假 ACP 程序（`KUAI_SKIP_FAKE_ACP=1` 明说跳过）。

use super::*;
use serde_json::Value;
use std::collections::HashSet;

/// 一个假 Codex：会话、预设命令（包了一层的脚本）、工作目录、记消息的目录。
struct Fake {
    agents: Agents,
    command: String,
    cwd: PathBuf,
    dir: PathBuf,
}

impl Fake {
    fn new(name: &str) -> Option<Fake> {
        let python = ["python3", "python"].into_iter().find(|python| {
            std::process::Command::new(python)
                .arg("--version")
                .output()
                .is_ok_and(|out| out.status.success())
        });
        let Some(python) = python else {
            assert!(
                std::env::var_os("KUAI_SKIP_FAKE_ACP").is_some(),
                "没有 Python（python3、python 都运行不了），假 Codex 的测试跑不了。请装上 Python；\
                 实在装不了的设 KUAI_SKIP_FAKE_ACP=1 跳过这些测试"
            );
            return None;
        };
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp/agent-fake")
            .join(format!("codex-{name}-{}", now_ms()));
        let cwd = root.join("work");
        let dir = root.join("fake");
        std::fs::create_dir_all(&cwd).unwrap();
        let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fake_codex.py");
        let line = format!(
            "{python} -u \"{}\" --dir \"{}\"",
            script.display(),
            dir.display()
        );
        // 启动服务只用预设命令里的程序名，后面接 `app-server`：包一个脚本把假程序的参数带上
        #[cfg(unix)]
        let wrapper = {
            use std::os::unix::fs::PermissionsExt as _;
            let path = root.join("codex-fake");
            std::fs::write(&path, format!("#!/bin/sh\nexec {line} \"$@\"\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        #[cfg(windows)]
        let wrapper = {
            let path = root.join("codex-fake.cmd");
            std::fs::write(&path, format!("@{line} %*\r\n")).unwrap();
            path
        };
        Some(Fake {
            agents: Agents::new(Some(root.join("agents"))),
            command: format!("\"{}\"", wrapper.display()),
            cwd,
            dir,
        })
    }

    fn open(&self, text: &str) -> (String, Arc<Session>) {
        let id = self
            .agents
            .open(
                Open {
                    agent: Program::CODEX,
                    command: self.command.clone(),
                    key: "fake#1".into(),
                    cwd: self.cwd.to_string_lossy().into(),
                    text: text.into(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        let session = self.agents.get(&id).unwrap();
        (id, session)
    }

    fn send(&self, id: &str, text: &str) {
        self.agents
            .send(fr_core::agent::Send {
                id: id.into(),
                text: text.into(),
                ..Default::default()
            })
            .unwrap();
    }

    /// 假程序收到的消息（带着收到它的进程号 `pid`）。
    fn log(&self) -> Vec<Value> {
        std::fs::read_to_string(self.dir.join("log.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    fn sent(&self, method: &str) -> Vec<Value> {
        (self.log().into_iter())
            .filter(|message| message["method"] == method)
            .collect()
    }

    /// 同 [`Self::sent`]，等到有 `n` 条（最多十秒）：发了不等回答的（退订这些）假程序收到要一会儿。
    fn sent_wait(&self, method: &str, n: usize) -> Vec<Value> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let sent = self.sent(method);
            if sent.len() >= n || Instant::now() >= deadline {
                return sent;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// 服务的进程号、闲了多久（有会话在用、要用的是 None）；没有在运行的服务是 None。
    fn server(&self) -> Option<(u32, Option<Duration>)> {
        super::codex::server_state(&self.command)
    }

    /// 常驻进程看一遍还要不要留着服务（[`Agents::keep_servers`]），直到服务闲不闲是 `idle`：别的测试
    /// 正在启动服务时这一遍不看（常驻进程里过两秒再看），多看几遍。
    fn keep_until(&self, idle: bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            self.agents.keep_servers();
            if self
                .server()
                .is_some_and(|(_, since)| since.is_some() == idle)
            {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "服务{}闲着",
                if idle { "没有" } else { "还" }
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.agents.stop_all();
    }
}

/// 等到 `done`。
fn wait(session: &Arc<Session>, done: impl Fn(&State) -> bool) -> State {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let state = lock(&session.core).state.clone();
        if done(&state) {
            return state;
        }
        assert!(Instant::now() < deadline, "超时：{state:#?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// 闲着、结束了 `n` 轮。
fn turns(n: usize) -> impl Fn(&State) -> bool {
    move |state| {
        state.info.status == Status::Idle
            && (state.items.iter())
                .filter(|item| matches!(item.body, Body::Turn { .. }))
                .count()
                >= n
    }
}

fn last_reply(state: &State) -> String {
    (state.items.iter().rev())
        .find_map(|item| match &item.body {
            Body::Assistant { text } => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

#[test]
fn 假_codex_几个会话共用一个服务_会话编号按线程设() {
    let Some(fake) = Fake::new("share") else {
        return;
    };
    let (a, first) = fake.open("one");
    let state_a = wait(&first, turns(1));
    let (b, second) = fake.open("two");
    let state_b = wait(&second, turns(1));
    let (thread_a, thread_b) = (state_a.info.session.clone(), state_b.info.session.clone());
    assert_ne!(thread_a, thread_b);
    assert_eq!(last_reply(&state_a), format!("echo {thread_a}: one"));
    assert_eq!(last_reply(&state_b), format!("echo {thread_b}: two"));
    assert_eq!(state_a.info.version, "0.0.1-fake");
    // 一个进程、只握一次手
    assert_eq!(fake.sent("initialize").len(), 1);
    let pids: HashSet<u64> = (fake.log().iter())
        .filter_map(|message| message["pid"].as_u64())
        .collect();
    assert_eq!(pids.len(), 1, "两个会话应共用一个进程");
    // 程序运行的命令带上各自的会话编号
    let started = fake.sent("thread/start");
    let terms: Vec<&str> = (started.iter())
        .filter_map(|message| {
            message["params"]["config"]["shell_environment_policy.set.KUAI_TERM"].as_str()
        })
        .collect();
    assert_eq!(terms, [a.as_str(), b.as_str()]);
    // 有会话在用：不算闲着
    let (_, idle) = fake.server().expect("服务在运行");
    assert_eq!(idle, None);
}

#[test]
fn 假_codex_休眠只退订线程_服务留着_下一句话接着原来的线程() {
    let Some(fake) = Fake::new("sleep") else {
        return;
    };
    let (a, first) = fake.open("one");
    let thread = wait(&first, turns(1)).info.session;
    let (pid, _) = fake.server().expect("服务在运行");
    assert_eq!(
        fake.agents.sleep_idle(Duration::ZERO, 30, &|_, _| false),
        1,
        "休眠"
    );
    let slept = lock(&first.core).state.clone();
    assert!(slept.info.slept);
    assert_eq!(slept.info.status, Status::Stopped);
    // 没有释放内存可写（服务几个会话共用）
    assert!(matches!(
        &slept.items.last().unwrap().body,
        Body::Notice { text, .. } if !text.contains("释放")
    ));
    let unsubscribed = fake.sent_wait("thread/unsubscribe", 1);
    assert_eq!(unsubscribed.len(), 1);
    assert_eq!(unsubscribed[0]["params"]["threadId"], thread.as_str());
    // 服务还在；会话还在（休眠的），常驻进程看过以后不算闲着
    let (still, _) = fake.server().expect("休眠后服务还在");
    assert_eq!(still, pid);
    // 休眠的会话还要用
    fake.keep_until(false);
    // 下一句话：同一个进程里接着原来的线程，不再握手；不要 Codex 再发整段记录
    fake.send(&a, "again");
    let state = wait(&first, turns(2));
    assert!(!state.info.slept);
    assert_eq!(state.info.session, thread);
    assert_eq!(last_reply(&state), format!("echo {thread}: again"));
    let resumed = fake.sent("thread/resume");
    assert_eq!(resumed.len(), 1);
    assert_eq!(resumed[0]["params"]["threadId"], thread.as_str());
    assert_eq!(resumed[0]["params"]["excludeTurns"], true);
    let shaken = fake.sent("initialize");
    assert_eq!(shaken.len(), 1);
    assert_eq!(resumed[0]["pid"], shaken[0]["pid"], "同一个进程");
    assert_eq!(fake.server().unwrap().0, pid);
    // 会话都关了：没有会话要用，开始算闲着
    fake.agents.close(&a, false);
    fake.keep_until(true);
}

#[test]
fn 假_codex_后台有命令的不休眠_结束会话只清它自己的() {
    let Some(fake) = Fake::new("background") else {
        return;
    };
    let (a, first) = fake.open("background");
    let thread_a = wait(&first, turns(1)).info.session;
    let (_, second) = fake.open("background");
    wait(&second, turns(1));
    let (_, third) = fake.open("plain");
    let thread_c = wait(&third, turns(1)).info.session;
    // 服务下面的命令分不出是谁的：按线程问，只有没有后台命令的休眠
    assert_eq!(fake.agents.sleep_idle(Duration::ZERO, 30, &|_, _| false), 1);
    assert_eq!(fake.sent("thread/backgroundTerminals/list").len(), 3);
    assert!(lock(&third.core).state.info.slept);
    assert!(!lock(&first.core).state.info.slept);
    assert!(!lock(&second.core).state.info.slept);
    // 关掉 A：先清 A 的后台命令再退订；B 的留着，还是不休眠
    fake.agents.close(&a, false);
    assert_eq!(fake.sent_wait("thread/unsubscribe", 2).len(), 2);
    let log = fake.log();
    let to_a: Vec<&str> = (log.iter())
        .filter(|message| message["params"]["threadId"] == thread_a.as_str())
        .filter_map(|message| message["method"].as_str())
        .collect();
    assert_eq!(
        to_a[to_a.len() - 2..],
        ["thread/backgroundTerminals/clean", "thread/unsubscribe"]
    );
    let cleaned: Vec<&str> = (log.iter())
        .filter(|message| message["method"] == "thread/backgroundTerminals/clean")
        .filter_map(|message| message["params"]["threadId"].as_str())
        .collect();
    assert_eq!(cleaned, [thread_c.as_str(), thread_a.as_str()]);
    assert_eq!(fake.agents.sleep_idle(Duration::ZERO, 30, &|_, _| false), 0);
    assert!(!lock(&second.core).state.info.slept);
}

#[test]
fn 假_codex_服务没了_在干活的报原因_闲着的停下_下一句话另起一个() {
    let Some(fake) = Fake::new("crash") else {
        return;
    };
    let (a, first) = fake.open("one");
    let thread_a = wait(&first, turns(1)).info.session;
    let (_, second) = fake.open("two");
    wait(&second, turns(1));
    let (pid, _) = fake.server().expect("服务在运行");
    fake.send(&a, "crash");
    let failed = |state: &State| state.info.status == Status::Failed;
    let state = wait(&first, failed);
    assert!(
        state.info.error.contains("fake codex crashed"),
        "{}",
        state.info.error
    );
    // 闲着的那个只是停下，不写出错
    let state = wait(&second, |state| state.info.status == Status::Stopped);
    assert!(state.info.error.is_empty(), "{}", state.info.error);
    // 下一句话另起一个服务，接着原来的线程
    fake.send(&a, "back");
    let state = wait(&first, |state| {
        state.info.status == Status::Idle && last_reply(state).ends_with("back")
    });
    assert_eq!(state.info.session, thread_a);
    let (again, _) = fake.server().expect("另起了一个");
    assert_ne!(again, pid);
    assert_eq!(fake.sent("initialize").len(), 2);
    let resumed = fake.sent("thread/resume");
    assert_eq!(
        resumed.last().unwrap()["params"]["threadId"],
        thread_a.as_str()
    );
}

#[test]
fn 假_codex_新建会话页问模型_用同一个服务() {
    let Some(fake) = Fake::new("caps") else {
        return;
    };
    let ask = fr_core::agent::CapsAsk {
        agent: Program::CODEX,
        command: fake.command.clone(),
        refresh: true,
    };
    let caps = fake.agents.caps(&ask).expect("问模型");
    let models: Vec<&str> = caps.models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(models, ["fake-model"]);
    let (pid, _) = fake.server().expect("问完服务留着");
    // 接着开的会话用它，不再启动、握手
    let (_, session) = fake.open("hi");
    wait(&session, turns(1));
    assert_eq!(fake.server().unwrap().0, pid);
    assert_eq!(fake.sent("initialize").len(), 1);
    // 额度问在运行的服务
    let (_, limits) = super::codex::usage(&fake.command).expect("额度");
    assert!(limits.get("rateLimits").is_some());
    assert_eq!(fake.sent("initialize").len(), 1);
}

#[test]
fn 假_codex_接不上原来的线程_报程序说的原因() {
    let Some(fake) = Fake::new("missing") else {
        return;
    };
    let (a, session) = fake.open("one");
    wait(&session, turns(1));
    fake.agents.sleep_idle(Duration::ZERO, 30, &|_, _| false);
    // 程序那边的线程没了（改成假程序认作没有的号）
    session
        .sink()
        .info(|info| info.session = "missing-1".into());
    let sent = fake.agents.send(fr_core::agent::Send {
        id: a.clone(),
        text: "again".into(),
        ..Default::default()
    });
    assert!(sent.is_err());
    let state = wait(&session, |state| state.info.status == Status::Failed);
    assert!(
        state.info.error.contains("no rollout found"),
        "{}",
        state.info.error
    );
    // 服务没事，照样留着
    assert!(fake.server().is_some());
}
