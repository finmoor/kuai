//! 通用 ACP 接法的整条路：kuaid 真的启动一个假的 ACP 程序（`tests/fake_acp.py`，照协议说话），
//! 开会话、说话、批准工具、换模型和模式、打断、休眠后接着原来的会话、程序崩了、要登录。假程序把收到的
//! 每条消息记在 `log.jsonl`，这里照它核对 kuaid 发了什么。机器上没有 Python 的跳过。

use super::*;
use fr_core::agent::{AskKind, CapsAsk};
use serde_json::Value;

/// 一个假程序：会话、工作目录、记消息的目录。
struct Fake {
    agents: Agents,
    agent: Agent,
    command: String,
    cwd: PathBuf,
    dir: PathBuf,
}

impl Fake {
    /// `flags` 是交给假程序的参数（`--no-images`、`--auth`）。没有 Python 时是 None。
    fn new(name: &str, flags: &str) -> Option<Fake> {
        let python = ["python3", "python"].into_iter().find(|python| {
            std::process::Command::new(python)
                .arg("--version")
                .output()
                .is_ok_and(|out| out.status.success())
        });
        let Some(python) = python else {
            eprintln!("没有 Python，跳过");
            return None;
        };
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp/agent-fake")
            .join(format!("{name}-{}", now_ms()));
        let cwd = root.join("work");
        let dir = root.join("fake");
        std::fs::create_dir_all(&cwd).unwrap();
        let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fake_acp.py");
        let command = format!(
            "{python} -u \"{}\" --dir \"{}\" {flags}",
            script.display(),
            dir.display()
        );
        Some(Fake {
            agents: Agents::new(Some(root.join("agents"))),
            agent: Agent::Acp,
            command: command.trim().to_string(),
            cwd,
            dir,
        })
    }

    /// 装成 agy 1.5.30：kuai 跑 agy 是 `<程序> acp`、不带别的参数，所以包一个脚本把假程序的参数带上。
    fn agy(name: &str) -> Option<Fake> {
        let mut fake = Fake::new(name, "--agy")?;
        let root = fake.dir.parent().unwrap().to_path_buf();
        #[cfg(unix)]
        let wrapper = {
            use std::os::unix::fs::PermissionsExt as _;
            let path = root.join("agy-fake");
            std::fs::write(&path, format!("#!/bin/sh\nexec {} \"$@\"\n", fake.command)).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        #[cfg(windows)]
        let wrapper = {
            let path = root.join("agy-fake.cmd");
            std::fs::write(&path, format!("@{} %*\r\n", fake.command)).unwrap();
            path
        };
        fake.agent = Agent::Agy;
        fake.command = format!("\"{}\"", wrapper.display());
        Some(fake)
    }

    fn open(&self, text: &str) -> (String, Arc<Session>) {
        let id = self
            .agents
            .open(
                Open {
                    agent: self.agent,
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

    fn send(&self, id: &str, text: &str, images: Vec<NewImage>) {
        self.agents
            .send(fr_core::agent::Send {
                id: id.into(),
                text: text.into(),
                images,
                ..Default::default()
            })
            .unwrap();
    }

    /// 假程序收到的消息。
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
            .map(|message| message["params"].clone())
            .collect()
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.agents.stop_all();
    }
}

/// 等到 `done`；有要批准的就照 `on_ask` 答。
fn wait(
    fake: &Fake,
    session: &Arc<Session>,
    mut on_ask: impl FnMut(&Ask) -> Option<Answer>,
    done: impl Fn(&State) -> bool,
) -> State {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let state = lock(&session.core).state.clone();
        if done(&state) {
            return state;
        }
        if let Some(ask) = state.asks.first()
            && let Some(answer) = on_ask(ask)
        {
            fake.agents.answer(answer).expect("回答");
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

fn last_turn(state: &State) -> Option<TurnEnd> {
    (state.items.iter().rev()).find_map(|item| match &item.body {
        Body::Turn { outcome, .. } => Some(*outcome),
        _ => None,
    })
}

/// 1×1 的 PNG
fn image() -> NewImage {
    NewImage {
        mime: "image/png".into(),
        data: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==".into(),
        name: "dot.png".into(),
    }
}

fn print(state: &State) {
    for item in &state.items {
        let body = serde_json::to_string(&item.body).unwrap();
        eprintln!("  [{}] {:?} {}", item.turn, item.status, body);
    }
    eprintln!("  info: {:?}", state.info);
}

#[test]
fn 假_acp_程序_对话_思考_程序的名字和设置() {
    let Some(fake) = Fake::new("chat", "") else {
        return;
    };
    let (_, session) = fake.open("hello");
    let state = wait(&fake, &session, |_| None, turns(1));
    print(&state);
    assert_eq!(last_reply(&state), "Hi there");
    assert!(
        (state.items.iter())
            .any(|item| matches!(&item.body, Body::Reasoning { text } if text == "thinking"))
    );
    assert_eq!(state.info.name, "Fake ACP");
    assert_eq!(state.info.label(), "Fake ACP");
    assert_eq!(state.info.model, "m1");
    assert_eq!(state.info.effort, "low");
    assert_eq!(state.info.mode, "supervised");
    let models: Vec<&str> = state.caps.models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(models, ["m1", "m2"]);
    assert_eq!(state.caps.models[1].name, "Model Two");
    assert_eq!(state.caps.models[0].efforts, ["low", "high"]);
    let modes: Vec<&str> = state.caps.modes.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(modes, ["supervised", "edits", "plan", "full"]);
    // 预设里的参数原样带上，工作目录照会话的
    let new = fake.sent("session/new");
    assert_eq!(new.len(), 1);
    let cwd = new[0]["cwd"].as_str().unwrap().to_string();
    assert!(cwd.ends_with("work"), "{cwd}");
    let prompt = fake.sent("session/prompt");
    assert_eq!(prompt[0]["prompt"][0]["text"], "hello");
}

#[test]
fn 假_acp_程序_批准和拒绝工具() {
    let Some(fake) = Fake::new("tool", "") else {
        return;
    };
    let (id, session) = fake.open("tool");
    let mut asked = None;
    let state = wait(
        &fake,
        &session,
        |ask| {
            asked = Some(ask.clone());
            Some(Answer {
                id: id.clone(),
                ask: ask.id.clone(),
                choice: "yes".into(),
                ..Default::default()
            })
        },
        turns(1),
    );
    print(&state);
    let ask = asked.expect("问了批准");
    let AskKind::Approve { title, choices, .. } = &ask.kind else {
        panic!("{ask:?}");
    };
    assert_eq!(title, "ls -la");
    let ids: Vec<&str> = choices.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["yes", "always", "no"]);
    assert_eq!(last_reply(&state), "ran");
    // 客户端通用的「拒绝」：找程序的拒绝选项
    fake.send(&id, "tool", Vec::new());
    let state = wait(
        &fake,
        &session,
        |ask| {
            Some(Answer {
                id: id.clone(),
                ask: ask.id.clone(),
                choice: "deny".into(),
                ..Default::default()
            })
        },
        turns(2),
    );
    assert_eq!(last_reply(&state), "denied");
    let answers: Vec<String> = (fake.log().into_iter())
        .filter(|m| m["method"].is_null() && m["result"]["outcome"].is_object())
        .map(|m| {
            m["result"]["outcome"]["optionId"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    assert_eq!(answers, ["yes", "no"]);
    // 完全访问：程序自己有 yolo，交给它（不由我们放行）
    fake.agents
        .set(Set {
            id: id.clone(),
            mode: Some("full".into()),
            ..Default::default()
        })
        .unwrap();
    let state = wait(&fake, &session, |_| None, |s| s.info.mode == "full");
    assert_eq!(state.info.mode, "full");
    let sets = fake.sent("session/set_config_option");
    assert_eq!(sets.last().unwrap()["value"], "yolo");
}

#[test]
fn 假_acp_程序_换模型_深度_模式_程序自己换的也跟上() {
    let Some(fake) = Fake::new("set", "") else {
        return;
    };
    let (id, session) = fake.open("hello");
    wait(&fake, &session, |_| None, turns(1));
    fake.agents
        .set(Set {
            id: id.clone(),
            model: Some("m2".into()),
            effort: Some("high".into()),
            mode: Some("edits".into()),
            ..Default::default()
        })
        .unwrap();
    let state = wait(
        &fake,
        &session,
        |_| None,
        |s| s.info.model == "m2" && s.info.effort == "high" && s.info.mode == "edits",
    );
    print(&state);
    let sets: Vec<(String, String)> = (fake.sent("session/set_config_option").into_iter())
        .map(|p| {
            (
                p["configId"].as_str().unwrap().into(),
                p["value"].as_str().unwrap().into(),
            )
        })
        .collect();
    for want in [
        ("model", "m2"),
        ("effort", "high"),
        ("mode", "accept-edits"),
    ] {
        assert!(
            sets.contains(&(want.0.to_string(), want.1.to_string())),
            "{sets:?}"
        );
    }
    // 程序自己换了：模型 m2→m2、模式换成 plan
    fake.agents
        .set(Set {
            id: id.clone(),
            model: Some("m1".into()),
            ..Default::default()
        })
        .unwrap();
    wait(&fake, &session, |_| None, |s| s.info.model == "m1");
    fake.send(&id, "switch", Vec::new());
    let state = wait(&fake, &session, |_| None, turns(2));
    assert_eq!(last_reply(&state), "switched");
    assert_eq!(state.info.model, "m2");
    assert_eq!(state.info.mode, "plan");
}

#[test]
fn 假_acp_程序_打断() {
    let Some(fake) = Fake::new("cancel", "") else {
        return;
    };
    let (id, session) = fake.open("slow");
    wait(&fake, &session, |_| None, |s| last_reply(s) == "working");
    fake.agents.stop(&id).unwrap();
    let state = wait(&fake, &session, |_| None, turns(1));
    print(&state);
    assert_eq!(last_turn(&state), Some(TurnEnd::Stopped));
    assert_eq!(fake.sent("session/cancel").len(), 1);
    // 打断以后接着能说
    fake.send(&id, "hello", Vec::new());
    let state = wait(&fake, &session, |_| None, turns(2));
    assert_eq!(last_reply(&state), "Hi there");
}

#[test]
fn 假_acp_程序_图片_收的发_不收的不发() {
    let Some(fake) = Fake::new("images", "") else {
        return;
    };
    let (id, session) = fake.open("hello");
    wait(&fake, &session, |_| None, turns(1));
    fake.send(&id, "images", vec![image()]);
    let state = wait(&fake, &session, |_| None, turns(2));
    assert_eq!(last_reply(&state), "images=1");
    let prompt = fake.sent("session/prompt");
    let blocks = prompt.last().unwrap()["prompt"].as_array().unwrap().clone();
    assert!(
        blocks
            .iter()
            .any(|b| b["type"] == "image" && b["mimeType"] == "image/png")
    );

    let Some(fake) = Fake::new("no-images", "--no-images") else {
        return;
    };
    let (id, session) = fake.open("hello");
    wait(&fake, &session, |_| None, turns(1));
    fake.send(&id, "images", vec![image()]);
    let state = wait(&fake, &session, |_| None, turns(2));
    print(&state);
    assert_eq!(last_reply(&state), "images=0");
    assert!((state.items.iter()).any(|item| matches!(
        &item.body,
        Body::Notice { text, .. } if text == tr("这个程序不收图片，图片没有发出。")
    )));
}

#[test]
fn 假_acp_程序_休眠后接着原来的会话() {
    let Some(fake) = Fake::new("resume", "") else {
        return;
    };
    let (id, session) = fake.open("remember kiwi");
    let state = wait(&fake, &session, |_| None, turns(1));
    assert_eq!(last_reply(&state), "ok");
    let program_session = state.info.session.clone();
    assert!(program_session.starts_with("fake-"), "{program_session}");
    assert_eq!(fake.agents.sleep_idle(Duration::ZERO, 30, &|_, _| false), 1);
    assert!(lock(&session.core).state.info.slept);
    fake.send(&id, "recall", Vec::new());
    let state = wait(&fake, &session, |_| None, turns(2));
    print(&state);
    assert_eq!(last_reply(&state), "kiwi");
    assert_eq!(state.info.session, program_session);
    // 程序说了支持 resume：用它，不重放
    let resumed = fake.sent("session/resume");
    assert_eq!(resumed.len(), 1);
    assert_eq!(resumed[0]["sessionId"], program_session.as_str());
    assert!(fake.sent("session/load").is_empty());
}

#[test]
fn 假_acp_程序_崩了_报出它说的() {
    let Some(fake) = Fake::new("crash", "") else {
        return;
    };
    let (_, session) = fake.open("crash");
    let state = wait(
        &fake,
        &session,
        |_| None,
        |s| matches!(s.info.status, Status::Failed | Status::Stopped),
    );
    print(&state);
    let shown = format!("{} {:?}", state.info.error, state.items);
    assert!(shown.contains("boom"), "{shown}");
}

#[test]
fn 假_acp_程序_要登录时说怎么登录() {
    let Some(fake) = Fake::new("auth", "--auth") else {
        return;
    };
    let (id, session) = fake.open("hello");
    let mut card = None;
    let state = wait(
        &fake,
        &session,
        |ask| {
            card = Some(ask.clone());
            Some(Answer {
                id: id.clone(),
                ask: ask.id.clone(),
                choice: "kuai-login-no".into(),
                ..Default::default()
            })
        },
        |s| matches!(s.info.status, Status::Failed | Status::Stopped),
    );
    print(&state);
    // 卡片列出两种登录方式（客户端说能在终端里登录，程序多列了一种）
    match card.map(|ask| ask.kind) {
        Some(AskKind::Approve { title, choices, .. }) => {
            assert!(title.contains("要先登录"), "{title}");
            let ids: Vec<&str> = choices.iter().map(|c| c.id.as_str()).collect();
            assert_eq!(ids, ["login", "term", "kuai-login-done", "kuai-login-no"]);
            assert_eq!(choices[1].label, "在终端里登录：Terminal");
        }
        other => panic!("{other:?}"),
    }
    // 不登录：报程序列的登录方式
    let shown = format!("{} {:?}", state.info.error, state.items);
    assert!(shown.contains("没有登录"), "{shown}");
    assert!(shown.contains("Log in：Run `fake login`"), "{shown}");
}

#[test]
fn 假_acp_程序_在_kuai_里登录_程序自己登录() {
    let Some(fake) = Fake::new("auth-agent", "--auth") else {
        return;
    };
    let (id, session) = fake.open("hello");
    let state = wait(
        &fake,
        &session,
        |ask| {
            Some(Answer {
                id: id.clone(),
                ask: ask.id.clone(),
                choice: "login".into(),
                ..Default::default()
            })
        },
        turns(1),
    );
    print(&state);
    assert_eq!(last_reply(&state), "Hi there");
    let auth = fake.sent("authenticate");
    assert_eq!(auth.len(), 1);
    assert_eq!(auth[0]["methodId"], "login");
    assert_eq!(fake.sent("session/new").len(), 2);
}

#[test]
fn 假_acp_程序_在终端里登录_登录好了再开() {
    let Some(fake) = Fake::new("auth-term", "--auth") else {
        return;
    };
    // 终端：记下要运行的（目录、程序、参数），当作人在终端里登录了（假程序看 `authed` 文件）
    type Opened = Vec<(String, String, Vec<String>)>;
    let opened: Arc<Mutex<Opened>> = Arc::default();
    {
        let (opened, dir) = (opened.clone(), fake.dir.clone());
        super::set_term_opener(Arc::new(move |cwd, program, args, name| {
            lock(&opened).push((cwd.to_string(), program.to_string(), args.to_vec()));
            std::fs::write(dir.join("authed"), "yes").unwrap();
            Ok(name.to_string())
        }));
    }
    let (id, session) = fake.open("hello");
    let mut details = Vec::new();
    let state = wait(
        &fake,
        &session,
        |ask| {
            let AskKind::Approve { detail, .. } = &ask.kind else {
                return None;
            };
            details.push(detail.clone());
            // 先选在终端里登录，再点「登录好了」
            let choice = match details.len() {
                1 => "term",
                _ => "kuai-login-done",
            };
            Some(Answer {
                id: id.clone(),
                ask: ask.id.clone(),
                choice: choice.into(),
                ..Default::default()
            })
        },
        turns(1),
    );
    print(&state);
    assert_eq!(last_reply(&state), "Hi there");
    let opened = lock(&opened).clone();
    assert_eq!(opened.len(), 1);
    assert!(opened[0].0.ends_with("work"), "{opened:?}");
    // 照协议：程序本身（不带 ACP 命令里的参数）跟上登录方式给的参数
    assert!(opened[0].1.starts_with("python"), "{opened:?}");
    assert_eq!(opened[0].2, ["login", "--now"]);
    assert!(
        details[1].contains("已在终端「登录 Fake ACP」里运行"),
        "{details:?}"
    );
    assert!(fake.sent("authenticate").is_empty());
}

#[test]
fn 假_acp_程序_新建会话页问模型_问完关掉会话() {
    let Some(fake) = Fake::new("caps", "") else {
        return;
    };
    let caps = fake
        .agents
        .caps(&CapsAsk {
            agent: Agent::Acp,
            command: fake.command.clone(),
            refresh: true,
        })
        .unwrap();
    let models: Vec<&str> = caps.models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(models, ["m1", "m2"]);
    assert!(caps.models[0].default);
    let modes: Vec<&str> = caps.modes.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(modes, ["supervised", "edits", "plan", "full"]);
    assert_eq!(fake.sent("session/close").len(), 1);
    // 没填 ACP 命令
    let err = fake
        .agents
        .caps(&CapsAsk {
            agent: Agent::Acp,
            command: String::new(),
            refresh: true,
        })
        .unwrap_err();
    assert!(err.to_string().contains(tr("预设里没有填 ACP 命令")));
}

#[test]
fn 没装的_acp_程序_说怎么装() {
    let Some(fake) = Fake::new("missing", "") else {
        return;
    };
    let err = fake
        .agents
        .caps(&CapsAsk {
            agent: Agent::Acp,
            command: "kuai-no-such-acp-program --acp".into(),
            refresh: true,
        })
        .unwrap_err();
    let text = format!("{err:#}");
    assert!(
        text.contains(&super::acp::missing_program(
            "kuai-no-such-acp-program",
            cfg!(windows)
        )),
        "{text}"
    );
}

#[test]
fn 假_acp_程序_标准错误里有_gbk_后面的行也报出来() {
    let Some(fake) = Fake::new("gbk", "--stderr-gbk") else {
        return;
    };
    let err = fake
        .agents
        .caps(&CapsAsk {
            agent: Agent::Acp,
            command: fake.command.clone(),
            refresh: true,
        })
        .unwrap_err();
    let text = format!("{err:#}");
    assert!(text.contains("last line"), "{text}");
}

#[test]
fn 假_agy_两套设置都报_换深度换的是模型名() {
    let Some(fake) = Fake::agy("agy") else {
        return;
    };
    let (id, session) = fake.open("hello");
    let state = wait(&fake, &session, |_| None, turns(1));
    print(&state);
    assert_eq!(last_reply(&state), "Hi there");
    assert_eq!(state.info.model, "gemini-4-hydrogen");
    assert_eq!(state.info.effort, "high");
    let models: Vec<&str> = state.caps.models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(models, ["gemini-4-hydrogen", "gemini-4-helium"]);
    assert_eq!(state.caps.models[0].efforts, ["low", "medium", "high"]);
    // 只换深度
    fake.agents
        .set(Set {
            id: id.clone(),
            effort: Some("low".into()),
            ..Default::default()
        })
        .unwrap();
    wait(&fake, &session, |_| None, |s| s.info.effort == "low");
    // 换模型和模式
    fake.agents
        .set(Set {
            id: id.clone(),
            model: Some("gemini-4-helium".into()),
            mode: Some("plan".into()),
            ..Default::default()
        })
        .unwrap();
    let state = wait(
        &fake,
        &session,
        |_| None,
        |s| s.info.model == "gemini-4-helium" && s.info.mode == "plan",
    );
    print(&state);
    let models: Vec<String> = (fake.sent("session/set_model").into_iter())
        .map(|p| p["modelId"].as_str().unwrap().to_string())
        .collect();
    assert!(
        models.contains(&"gemini-4-hydrogen-low".to_string()),
        "{models:?}"
    );
    assert!(
        models.last().unwrap().starts_with("gemini-4-helium-"),
        "{models:?}"
    );
    let modes: Vec<Value> = fake.sent("session/set_mode");
    assert_eq!(modes.last().unwrap()["modeId"], "plan");
    assert!(
        fake.sent("session/set_config_option").is_empty(),
        "agy 不该走新的设置接口"
    );
    // 程序只在新的那套里报的变动不跟：老的接口里会话没变
    fake.send(&id, "switch", Vec::new());
    let state = wait(&fake, &session, |_| None, turns(2));
    assert_eq!(last_reply(&state), "switched");
    assert_eq!(state.info.model, "gemini-4-helium");
    assert_eq!(state.info.mode, "plan");
}

#[test]
fn 假_acp_程序_中途提问_表单答了_填错再答_跳过() {
    let Some(fake) = Fake::new("form", "") else {
        return;
    };
    let (id, session) = fake.open("form");
    let ask = wait(&fake, &session, |_| None, |s| !s.asks.is_empty()).asks[0].clone();
    let AskKind::Question { questions } = &ask.kind else {
        panic!("{:?}", ask.kind);
    };
    let ids: Vec<&str> = questions.iter().map(|q| q.id.as_str()).collect();
    assert_eq!(ids, ["name", "lang", "tags", "public", "port"]);
    let answer = |port: &str| Answer {
        id: id.clone(),
        ask: ask.id.clone(),
        answers: vec![
            vec!["kuai".into()],
            vec!["Rust".into()],
            vec!["cli".into(), "web".into()],
            vec!["是".into()],
            vec![port.into()],
        ],
        ..Default::default()
    };
    // 端口填了字：报错，卡片还在
    let err = fake.agents.answer(answer("abc")).unwrap_err();
    assert!(format!("{err:#}").contains("Port"), "{err:#}");
    assert_eq!(lock(&session.core).state.asks.len(), 1);
    fake.agents.answer(answer("8080")).unwrap();
    let state = wait(&fake, &session, |_| None, turns(1));
    assert_eq!(
        last_reply(&state),
        r#"accept {"lang": "rs", "name": "kuai", "port": 8080, "public": true, "tags": ["cli", "web"]}"#
    );
    // 跳过：不给
    fake.send(&id, "form", Vec::new());
    let state = wait(
        &fake,
        &session,
        |ask| {
            Some(Answer {
                id: id.clone(),
                ask: ask.id.clone(),
                ..Default::default()
            })
        },
        turns(2),
    );
    assert_eq!(last_reply(&state), "decline");
}

#[test]
fn 假_acp_程序_中途提问_链接() {
    let Some(fake) = Fake::new("link", "") else {
        return;
    };
    let (id, session) = fake.open("link");
    let mut detail = String::new();
    let state = wait(
        &fake,
        &session,
        |ask| {
            if let AskKind::Approve { detail: d, .. } = &ask.kind {
                detail = d.clone();
            }
            Some(Answer {
                id: id.clone(),
                ask: ask.id.clone(),
                choice: "accept".into(),
                ..Default::default()
            })
        },
        turns(1),
    );
    assert!(detail.contains("https://example.com/authorize"), "{detail}");
    assert_eq!(last_reply(&state), "accept");
    // 程序那边先做完了：卡片收起来，替人回「打开了」
    fake.send(&id, "link done", Vec::new());
    let state = wait(&fake, &session, |_| None, turns(2));
    assert_eq!(last_reply(&state), "accept");
    assert!(state.asks.is_empty());
}

#[test]
fn 假_agy_不说支持中途提问() {
    let Some(fake) = Fake::agy("agy-form") else {
        return;
    };
    let (_, session) = fake.open("form");
    let state = wait(&fake, &session, |_| None, turns(1));
    assert_eq!(last_reply(&state), "no elicitation");
}

#[test]
fn 假_acp_程序_提示和压缩对话() {
    let Some(fake) = Fake::new("notice", "") else {
        return;
    };
    let (_, session) = fake.open("compact now");
    let state = wait(&fake, &session, |_| None, turns(1));
    print(&state);
    assert_eq!(last_reply(&state), "compacted");
    let notices: Vec<(&str, bool)> = (state.items.iter())
        .filter_map(|item| match &item.body {
            Body::Notice { text, warn } => Some((text.as_str(), *warn)),
            _ => None,
        })
        .collect();
    assert_eq!(
        notices,
        [("Context almost full", true), ("对话已压缩", false)]
    );
}

/// 真程序要登录时的卡片（不在 CI 里跑）：`KUAI_REAL_ACP="copilot --acp" cargo test -- --ignored 真_acp`。
/// 选第一个在终端里办的登录方式（记下要在终端里运行的，不真开终端；`KUAI_REAL_ACP_METHOD` 另指定），
/// 再点「不登录」。
#[test]
#[ignore]
fn 真_acp_程序_要登录时的卡片() {
    let Ok(command) = std::env::var("KUAI_REAL_ACP") else {
        return;
    };
    let Some(mut fake) = Fake::new("real-login", "") else {
        return;
    };
    fake.command = command;
    type Opened = Vec<(String, String, Vec<String>)>;
    let opened: Arc<Mutex<Opened>> = Arc::default();
    {
        let opened = opened.clone();
        super::set_term_opener(Arc::new(move |cwd, program, args, name| {
            lock(&opened).push((cwd.to_string(), program.to_string(), args.to_vec()));
            Ok(name.to_string())
        }));
    }
    let (id, session) = fake.open("hello");
    let mut cards = Vec::new();
    let state = wait(
        &fake,
        &session,
        |ask| {
            let AskKind::Approve {
                title,
                detail,
                choices,
            } = &ask.kind
            else {
                return None;
            };
            cards.push((title.clone(), detail.clone(), choices.clone()));
            // `KUAI_REAL_ACP_METHOD` 指定先选哪个登录方式
            let term = std::env::var("KUAI_REAL_ACP_METHOD").ok().or_else(|| {
                (choices.iter())
                    .find(|choice| choice.label.starts_with("在终端里登录"))
                    .map(|choice| choice.id.clone())
            });
            let choice = match (cards.len(), term) {
                (1, Some(term)) => term,
                _ => "kuai-login-no".into(),
            };
            Some(Answer {
                id: id.clone(),
                ask: ask.id.clone(),
                choice,
                ..Default::default()
            })
        },
        |s| matches!(s.info.status, Status::Failed | Status::Stopped),
    );
    for (title, detail, choices) in &cards {
        eprintln!("== {title}\n{detail}");
        for choice in choices {
            eprintln!("  [{}] {}", choice.id, choice.label);
        }
    }
    eprintln!("opened: {:?}", lock(&opened));
    eprintln!("error: {}", state.info.error);
    assert!(!cards.is_empty());
    assert!(
        state.info.error.contains("没有登录"),
        "{}",
        state.info.error
    );
}
