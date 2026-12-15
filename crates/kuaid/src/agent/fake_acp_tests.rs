//! 通用 ACP 接法的整条路：kuaid 真的启动一个假的 ACP 程序（`tests/fake_acp.py`，照协议说话），
//! 开会话、说话、批准工具、换模型和模式、打断、休眠后接着原来的会话、程序崩了、要登录。假程序把收到的
//! 每条消息记在 `log.jsonl`，这里照它核对 kuaid 发了什么。机器上没有 Python 的算没过（不然这一整套
//! 悄悄地什么都没测）；实在装不了的设 `KUAI_SKIP_FAKE_ACP=1` 明说跳过。

use super::*;
use fr_core::agent::{AskKind, CapsAsk, ChoiceKind};
use serde_json::Value;

/// 一个假程序：会话、工作目录、记消息的目录。
struct Fake {
    agents: Agents,
    agent: Program,
    command: String,
    cwd: PathBuf,
    dir: PathBuf,
    /// 开会话时选的模型、思考深度、模式（空着是程序自己的）
    model: String,
    effort: String,
    mode: String,
}

impl Fake {
    /// `flags` 是交给假程序的参数（`--no-images`、`--auth`）。没有 Python 时测试不过；设了
    /// `KUAI_SKIP_FAKE_ACP` 的是 None（跳过）。
    fn new(name: &str, flags: &str) -> Option<Fake> {
        let python = ["python3", "python"].into_iter().find(|python| {
            std::process::Command::new(python)
                .arg("--version")
                .output()
                .is_ok_and(|out| out.status.success())
        });
        let Some(python) = python else {
            assert!(
                std::env::var_os("KUAI_SKIP_FAKE_ACP").is_some(),
                "没有 Python（python3、python 都运行不了），假 ACP 程序的测试跑不了。请装上 Python；\
                 实在装不了的设 KUAI_SKIP_FAKE_ACP=1 跳过这些测试"
            );
            eprintln!("没有 Python，照 KUAI_SKIP_FAKE_ACP 跳过");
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
            agent: Program::ACP,
            command: command.trim().to_string(),
            cwd,
            dir,
            model: String::new(),
            effort: String::new(),
            mode: String::new(),
        })
    }

    /// 装成 agy 1.5.30：kuai 跑 agy 是 `<程序> acp`、不带别的参数，所以包一个脚本把假程序的参数带上。
    fn agy(name: &str) -> Option<Fake> {
        Fake::agy_with(name, "--agy")
    }

    /// 装成 agy，假程序再带上 `flags`（`--agy --agy-bare` 这些）。
    fn agy_with(name: &str, flags: &str) -> Option<Fake> {
        let mut fake = Fake::new(name, flags)?;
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
        fake.agent = Program::AGY;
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
                    model: self.model.clone(),
                    effort: self.effort.clone(),
                    mode: self.mode.clone(),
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

/// 测试里的终端：(输入的那一行, 会话名) → 开好的终端。
type Term = Arc<dyn Fn(&str, &str) -> Result<LoginTerm> + Send + Sync>;

/// 各个假程序的终端，按工作目录分：`set_term_opener` 设的是全局的一个，几个测试又同时跑。
static TERMS: Mutex<Vec<(String, Term)>> = Mutex::new(Vec::new());

/// 假程序 `fake` 要开终端（在终端里登录）时调 `term`。
fn on_term(fake: &Fake, term: impl Fn(&str, &str) -> Result<LoginTerm> + Send + Sync + 'static) {
    lock(&TERMS).push((fake.cwd.to_string_lossy().into(), Arc::new(term)));
    super::set_term_opener(Arc::new(|cwd, line, name| {
        // 会话的目录在 Windows 上存成 `/` 的，和测试里拼出来的写法不一样
        let term = (lock(&TERMS).iter())
            .find(|(dir, _)| super::same_path(dir, cwd))
            .map(|(_, term)| term.clone());
        term.context("这个目录没有设终端")?(line, name)
    }));
}

/// 开好的终端：输入的命令已经运行完了（`done`）、还在运行。
fn term_of(name: &str, done: bool) -> LoginTerm {
    LoginTerm {
        name: name.to_string(),
        done: Box::new(move || done),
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
    // 一类一个的照类别，程序起的名字带着
    assert_eq!(
        choices_of(&ask),
        [
            ("yes", ChoiceKind::Allow, "Allow"),
            ("always", ChoiceKind::Always, "Always"),
            ("no", ChoiceKind::Deny, "Reject"),
        ]
    );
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

/// 卡片上的选项：(编号, 类别, 名字)。
fn choices_of(ask: &Ask) -> Vec<(&str, ChoiceKind, &str)> {
    let AskKind::Approve { choices, .. } = &ask.kind else {
        panic!("{ask:?}");
    };
    (choices.iter())
        .map(|c| (c.id.as_str(), c.kind, c.label.as_str()))
        .collect()
}

/// 说一句 `text`（`first` 是开会话的第一句），卡片出来选 `choice`，回 (卡片, 最后的回复)。
fn ask_and_pick(
    fake: &Fake,
    id: &str,
    session: &Arc<Session>,
    turn: usize,
    choice: &str,
) -> (Ask, String) {
    let mut asked = None;
    let state = wait(
        fake,
        session,
        |ask| {
            asked = Some(ask.clone());
            Some(Answer {
                id: id.to_string(),
                ask: ask.id.clone(),
                choice: choice.into(),
                ..Default::default()
            })
        },
        turns(turn),
    );
    (asked.expect("问了批准"), last_reply(&state))
}

#[test]
fn 假_acp_程序_批准卡片_同一类的几个选项都列出来_带着程序的名字() {
    use ChoiceKind::{Allow, Deny, Other};
    let Some(fake) = Fake::new("perms", "") else {
        return;
    };
    // 像 Qwen 运行命令：两个「总是允许」（项目里、对这个用户）、两种拒绝。都列，同一类有几个的照
    // 程序的名字；选第二个「总是允许」，程序收到的就是它
    let (id, session) = fake.open("perms");
    let (ask, reply) = ask_and_pick(&fake, &id, &session, 1, "always-user");
    assert_eq!(
        choices_of(&ask),
        [
            (
                "always-project",
                Other,
                "Always allow in this project: touch *"
            ),
            ("always-user", Other, "Always allow for this user: touch *"),
            ("once", Allow, "Allow"),
            ("no", Deny, "Reject"),
            ("never", Other, "Reject and never ask again"),
        ]
    );
    assert_eq!(reply, "chose always-user");
    // 批准计划：两个都是「这一次允许」，意思不一样（自动接受修改、逐个确认），照名字列
    fake.send(&id, "plan", Vec::new());
    let (ask, reply) = ask_and_pick(&fake, &id, &session, 2, "manual");
    assert_eq!(
        choices_of(&ask),
        [
            ("auto", Other, "Yes, and auto-accept edits"),
            ("manual", Other, "Yes, and manually approve edits"),
            ("keep", Deny, "No, keep planning"),
        ]
    );
    assert_eq!(reply, "chose manual");
    // 客户端通用的「拒绝」：只拒绝这一次的那个，不是「以后都拒绝」
    fake.send(&id, "perms", Vec::new());
    let (_, reply) = ask_and_pick(&fake, &id, &session, 3, "deny");
    assert_eq!(reply, "chose no");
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
        Body::Notice { text, .. } if text == tr("此程序不支持图片，图片未发送。")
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

/// `sessionCapabilities.resume` 写成 null 是不支持：休眠后用 `session/load` 接，不发它不认的
/// `session/resume`。
#[test]
fn 假_acp_程序_resume_写成_null_的不算支持_休眠后用_load_接() {
    let Some(fake) = Fake::new("resume-null", "--resume-null") else {
        return;
    };
    let (id, session) = fake.open("remember kiwi");
    let state = wait(&fake, &session, |_| None, turns(1));
    let program_session = state.info.session.clone();
    assert_eq!(fake.agents.sleep_idle(Duration::ZERO, 30, &|_, _| false), 1);
    fake.send(&id, "recall", Vec::new());
    let state = wait(&fake, &session, |_| None, turns(2));
    print(&state);
    assert_eq!(last_reply(&state), "kiwi");
    assert!(fake.sent("session/resume").is_empty());
    let loaded = fake.sent("session/load");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0]["sessionId"], program_session.as_str());
}

/// 连着两条回复，程序标的 `messageId` 不一样：是两条，不接成一条。
#[test]
fn 假_acp_程序_连着两条_message_id_不一样的回复_分成两条() {
    let Some(fake) = Fake::new("twomsg", "") else {
        return;
    };
    let (_, session) = fake.open("twomsg");
    let state = wait(&fake, &session, |_| None, turns(1));
    print(&state);
    let replies: Vec<&str> = (state.items.iter())
        .filter_map(|item| match &item.body {
            Body::Assistant { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(replies, ["First answer.", "Second answer."]);
    assert!(
        (state.items.iter()).all(|item| item.status != ItemStatus::Running),
        "{:#?}",
        state.items
    );
}

/// 程序问了批准，没等回答就把这一轮结束了：卡片收掉，它的请求回「取消」，不一直悬着。
#[test]
fn 假_acp_程序_这一轮结束时还等着回答的批准_回它取消() {
    let Some(fake) = Fake::new("earlyend", "") else {
        return;
    };
    let (id, session) = fake.open("earlyend");
    let state = wait(&fake, &session, |_| None, turns(1));
    print(&state);
    assert!(state.asks.is_empty(), "{:?}", state.asks);
    assert_eq!(last_reply(&state), "gave up waiting");
    fake.send(&id, "answered", Vec::new());
    let state = wait(&fake, &session, |_| None, turns(2));
    assert_eq!(last_reply(&state), "answer=cancelled");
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

/// 程序起不来：对话里写着原因（各端都看得到，不只在会话信息里），写在没送达的那句后面。
#[test]
fn 假_acp_程序_起不来_对话里写着原因() {
    let Some(fake) = Fake::new("start-failed", "--stderr-gbk") else {
        return;
    };
    let (_, session) = fake.open("hello");
    let state = wait(
        &fake,
        &session,
        |_| None,
        |s| {
            s.info.status == Status::Failed
                && (s.items.iter()).any(|item| matches!(item.body, Body::Error { .. }))
        },
    );
    print(&state);
    let kinds: Vec<&str> = (state.items.iter())
        .map(|item| match (&item.body, item.status) {
            (Body::User { .. }, ItemStatus::Failed) => "undelivered",
            (Body::Error { .. }, _) => "error",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["undelivered", "error"]);
    assert!(
        matches!(&state.items[1].body, Body::Error { text, .. } if text.contains("last line") && *text == state.info.error),
        "{:?}",
        state.items
    );
}

/// 程序回的错误只说「Internal error」、原因在 `data` 里的（Qwen Code）：对话里带上原因。
#[test]
fn 假_acp_程序_回的错误带上_data_里的细节() {
    let Some(fake) = Fake::new("fail-data", "") else {
        return;
    };
    let (_, session) = fake.open("faildata");
    let state = wait(&fake, &session, |_| None, turns(1));
    print(&state);
    assert_eq!(last_turn(&state), Some(TurnEnd::Failed));
    let error = "Internal error: 401 invalid access token or token expired";
    assert!(
        (state.items.iter())
            .any(|item| matches!(&item.body, Body::Error { text, .. } if text == error)),
        "{:?}",
        state.items
    );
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
        Some(AskKind::Approve {
            title,
            choices,
            custom,
            ..
        }) => {
            assert!(custom, "标题照原样写、按钮写选项的说法");
            assert_eq!(title, "Fake ACP 需要登录");
            let ids: Vec<&str> = choices.iter().map(|c| c.id.as_str()).collect();
            assert_eq!(ids, ["login", "term", "kuai-login-done", "kuai-login-no"]);
            assert_eq!(choices[1].label, "在终端中登录：Terminal");
            assert_eq!(choices[2].label, "已登录");
            assert_eq!(choices[3].label, "取消");
        }
        other => panic!("{other:?}"),
    }
    // 取消：报程序列的登录方式（对话里也写着）
    let shown = format!("{} {:?}", state.info.error, state.items);
    assert!(shown.contains("未登录"), "{shown}");
    assert!(
        (state.items.iter())
            .any(|item| matches!(&item.body, Body::Error { text, .. } if text.contains("未登录"))),
        "{shown}"
    );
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

/// 登录卡片：每张记一次说明，照 `pick`（第几张、说明）选；None 是不点。
fn login_cards(
    fake: &Fake,
    id: &str,
    session: &Arc<Session>,
    pick: impl Fn(usize, &str) -> Option<&'static str>,
    done: impl Fn(&State) -> bool,
) -> (State, Vec<String>) {
    let mut seen: Vec<(String, String)> = Vec::new();
    let state = wait(
        fake,
        session,
        |ask| {
            let AskKind::Approve { detail, .. } = &ask.kind else {
                return None;
            };
            if seen.iter().any(|(id, _)| *id == ask.id) {
                return None;
            }
            seen.push((ask.id.clone(), detail.clone()));
            Some(Answer {
                id: id.to_string(),
                ask: ask.id.clone(),
                choice: pick(seen.len(), detail)?.into(),
                ..Default::default()
            })
        },
        done,
    );
    (state, seen.into_iter().map(|(_, detail)| detail).collect())
}

#[test]
fn 假_acp_程序_在终端里登录_命令运行完自己重新连接再开() {
    let Some(fake) = Fake::new("auth-term", "--auth") else {
        return;
    };
    // 终端：记下输入的那一行，当作人在终端里登录了（假程序启动时看 `authed` 文件），命令马上运行完
    let lines: Arc<Mutex<Vec<String>>> = Arc::default();
    {
        let (lines, dir) = (lines.clone(), fake.dir.clone());
        on_term(&fake, move |line, name| {
            lock(&lines).push(line.to_string());
            std::fs::write(dir.join("authed"), "yes").unwrap();
            Ok(term_of(name, true))
        });
    }
    let (id, session) = fake.open("hello");
    // 只点在终端里登录：登录命令运行完自己接着往下走，不用再点「登录好了」
    let pick = |nth: usize, _: &str| (nth == 1).then_some("term");
    let (state, details) = login_cards(&fake, &id, &session, pick, turns(1));
    print(&state);
    assert_eq!(last_reply(&state), "Hi there");
    let lines = lock(&lines).clone();
    assert_eq!(lines.len(), 1, "{lines:?}");
    // 照规范：和 ACP 连接同一条命令（连它的参数），后面跟上登录方式给的参数，带上它给的环境变量
    let line = &lines[0];
    assert!(line.contains("python"), "{line}");
    assert!(line.contains("fake_acp.py"), "{line}");
    assert!(line.contains("--auth"), "{line}");
    assert!(line.ends_with(" login --now"), "{line}");
    assert!(line.contains("FAKE_LOGIN"), "{line}");
    // 点之前卡片上就写着要运行什么
    assert!(
        details[0].contains(&format!("在终端中运行：{line}")),
        "{details:?}"
    );
    // 在终端里办的不发 authenticate；登录完重新连接：程序重新启动、重新 initialize，再开会话
    assert!(fake.sent("authenticate").is_empty());
    assert_eq!(fake.sent("initialize").len(), 2);
    assert_eq!(fake.sent("session/new").len(), 2);
    assert!(state.asks.is_empty(), "{:?}", state.asks);
}

#[test]
fn 假_acp_程序_终端里的登录命令运行完还没登录_再出卡片() {
    let Some(fake) = Fake::new("auth-term-failed", "--auth") else {
        return;
    };
    // 登录命令运行完了，可是没登录成（没有 `authed` 文件）
    on_term(&fake, |_, name| Ok(term_of(name, true)));
    let (id, session) = fake.open("hello");
    let pick = |nth: usize, detail: &str| match nth {
        1 => Some("term"),
        // 第二张：命令还在运行时的那张，运行完自己收掉；也可能已经是重新连接后的那张
        _ if detail.contains("程序仍要求登录") => Some("kuai-login-no"),
        _ => None,
    };
    let failed = |s: &State| matches!(s.info.status, Status::Failed | Status::Stopped);
    let (state, details) = login_cards(&fake, &id, &session, pick, failed);
    print(&state);
    assert!(
        details.last().unwrap().contains("程序仍要求登录"),
        "{details:?}"
    );
    assert_eq!(fake.sent("initialize").len(), 2);
    assert!(state.info.error.contains("未登录"), "{:?}", state.info);
}

#[test]
fn 假_acp_程序_在别处登录了_点登录好了重新连接再开() {
    let Some(fake) = Fake::new("auth-elsewhere", "--auth") else {
        return;
    };
    let (id, session) = fake.open("hello");
    let dir = fake.dir.clone();
    let pick = move |_: usize, _: &str| {
        // 人在别处登录了：程序要重新启动才认
        std::fs::write(dir.join("authed"), "yes").unwrap();
        Some("kuai-login-done")
    };
    let (state, _) = login_cards(&fake, &id, &session, pick, turns(1));
    print(&state);
    assert_eq!(last_reply(&state), "Hi there");
    assert!(fake.sent("authenticate").is_empty());
    assert_eq!(fake.sent("initialize").len(), 2);
}

#[test]
fn 假_acp_程序_开不了终端_卡片上写要运行的命令() {
    let Some(fake) = Fake::new("auth-no-term", "--auth") else {
        return;
    };
    on_term(&fake, |_, _| anyhow::bail!("no pty"));
    let (id, session) = fake.open("hello");
    let pick = |nth: usize, _: &str| match nth {
        1 => Some("term"),
        _ => Some("kuai-login-no"),
    };
    let failed = |s: &State| matches!(s.info.status, Status::Failed | Status::Stopped);
    let (_, details) = login_cards(&fake, &id, &session, pick, failed);
    assert!(details[1].contains("无法打开终端（no pty）"), "{details:?}");
    assert!(details[1].contains(" login --now"), "{details:?}");
    // 没开成终端的不自己往下走：程序没有重新启动
    assert_eq!(fake.sent("initialize").len(), 1);
}

/// 对话里的提示。
fn notices(state: &State) -> Vec<String> {
    (state.items.iter())
        .filter_map(|item| match &item.body {
            Body::Notice { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// 假程序收到的改设置的请求：(哪一项, 值)，按收到的顺序。
fn config_sets(fake: &Fake) -> Vec<(String, String)> {
    (fake.sent("session/set_config_option").into_iter())
        .map(|p| {
            (
                p["configId"].as_str().unwrap().into(),
                p["value"].as_str().unwrap().into(),
            )
        })
        .collect()
}

/// 每个模型能选的思考深度：(模型, 几档)。
fn model_efforts(models: &[fr_core::agent::Model]) -> Vec<(&str, Vec<&str>)> {
    (models.iter())
        .map(|m| {
            (
                m.id.as_str(),
                m.efforts.iter().map(String::as_str).collect(),
            )
        })
        .collect()
}

#[test]
fn 假_acp_程序_换模型时额度不够_不说成要登录() {
    let Some(mut fake) = Fake::new("quota", "--quota") else {
        return;
    };
    // 开会话时选了另一个模型：程序回的错误号和要先登录的一样（-32000），可是不是要登录
    fake.model = "m2".into();
    let (_, session) = fake.open("hello");
    let state = wait(&fake, &session, |_| None, turns(1));
    print(&state);
    assert_eq!(notices(&state), ["更换失败：quota exceeded"]);
    assert_eq!(last_reply(&state), "Hi there");
}

#[test]
fn 假_acp_程序_每个模型的思考深度不一样_只标给现在的模型() {
    let Some(mut fake) = Fake::new("levels", "--levels") else {
        return;
    };
    // 新建会话页：程序报的是默认模型 m1 的几档，别的模型有哪几档不知道，不照 m1 的标
    let caps = fake
        .agents
        .caps(&CapsAsk {
            agent: Program::ACP,
            command: fake.command.clone(),
            refresh: true,
        })
        .unwrap();
    assert_eq!(
        model_efforts(&caps.models),
        [("m1", vec!["low", "high"]), ("m2", vec![]), ("m3", vec![])]
    );
    // 开会话时选 m2 和它的 max：先换模型，照换好之后报的几档再设深度
    fake.model = "m2".into();
    fake.effort = "max".into();
    let (id, session) = fake.open("hello");
    let state = wait(&fake, &session, |_| None, turns(1));
    print(&state);
    assert_eq!(notices(&state), Vec::<String>::new());
    assert_eq!(
        (state.info.model.as_str(), state.info.effort.as_str()),
        ("m2", "max")
    );
    assert_eq!(
        config_sets(&fake),
        [
            ("model".to_string(), "m2".to_string()),
            ("effort".into(), "max".into())
        ]
    );
    assert_eq!(
        model_efforts(&state.caps.models),
        [
            ("m1", vec![]),
            ("m2", vec!["medium", "max"]),
            ("m3", vec![])
        ]
    );
    // 会话里模型和深度一起换：等程序答应了换模型、报了 m1 的几档，再设深度
    fake.agents
        .set(Set {
            id: id.clone(),
            model: Some("m1".into()),
            effort: Some("high".into()),
            ..Default::default()
        })
        .unwrap();
    let state = wait(
        &fake,
        &session,
        |_| None,
        |s| s.info.model == "m1" && s.info.effort == "high",
    );
    assert_eq!(
        config_sets(&fake)[2..],
        [
            ("model".to_string(), "m1".to_string()),
            ("effort".into(), "high".into())
        ]
    );
    assert_eq!(
        model_efforts(&state.caps.models),
        [("m1", vec!["low", "high"]), ("m2", vec![]), ("m3", vec![])]
    );
    // 一起换成 m2 和 m2 没有的 high：模型换了，深度不发给程序，对话里说没有这一档
    fake.agents
        .set(Set {
            id: id.clone(),
            model: Some("m2".into()),
            effort: Some("high".into()),
            ..Default::default()
        })
        .unwrap();
    let state = wait(
        &fake,
        &session,
        |_| None,
        |s| s.info.model == "m2" && !notices(s).is_empty(),
    );
    assert_eq!(notices(&state), ["更换失败：Model Two 不支持思考深度 high"]);
    assert_eq!(state.info.effort, "medium");
    // 换成不能选深度的 m3，再要它的深度：不发，说不能选
    fake.agents
        .set(Set {
            id: id.clone(),
            model: Some("m3".into()),
            ..Default::default()
        })
        .unwrap();
    // 模型、深度、能力是先后报回来的：都到了再看
    let state = wait(
        &fake,
        &session,
        |_| None,
        |s| {
            s.info.model == "m3"
                && s.info.effort.is_empty()
                && model_efforts(&s.caps.models)
                    .get(1)
                    .is_some_and(|(_, e)| e.is_empty())
        },
    );
    assert_eq!(state.info.effort, "");
    assert_eq!(
        model_efforts(&state.caps.models),
        [("m1", vec![]), ("m2", vec![]), ("m3", vec![])]
    );
    fake.agents
        .set(Set {
            id: id.clone(),
            effort: Some("low".into()),
            ..Default::default()
        })
        .unwrap();
    let state = wait(&fake, &session, |_| None, |s| notices(s).len() == 2);
    assert_eq!(notices(&state)[1], "更换失败：Model Three 不支持思考深度");
    // 两次不合适的深度都没有发给程序
    assert_eq!(
        config_sets(&fake)[4..],
        [
            ("model".to_string(), "m2".to_string()),
            ("model".into(), "m3".into())
        ]
    );
}

#[test]
fn 假_acp_程序_开会话时选的深度新模型没有_不设_对话里说() {
    let Some(mut fake) = Fake::new("levels-start", "--levels") else {
        return;
    };
    // 记着的是 m1 的 high，这次选了 m2：m2 没有 high
    fake.model = "m2".into();
    fake.effort = "high".into();
    let (_, session) = fake.open("hello");
    let state = wait(&fake, &session, |_| None, turns(1));
    print(&state);
    assert_eq!(notices(&state), ["更换失败：Model Two 不支持思考深度 high"]);
    assert_eq!(
        (state.info.model.as_str(), state.info.effort.as_str()),
        ("m2", "medium")
    );
    assert_eq!(
        config_sets(&fake),
        [("model".to_string(), "m2".to_string())]
    );
    assert_eq!(last_reply(&state), "Hi there");
}

#[test]
fn 假_acp_程序_标准输出里有一行不是_utf8_握手和对话都照常() {
    // 握手的回答前面一行 GBK 的警告：以前读到它就算启动失败
    let Some(fake) = Fake::new("bad-handshake", "--bad-handshake") else {
        return;
    };
    let (id, session) = fake.open("hello");
    let state = wait(&fake, &session, |_| None, turns(1));
    assert_eq!(last_reply(&state), "Hi there");
    // 对话中间来一行：以前读的线程就此停下，这一轮再也等不到完
    fake.send(&id, "badline", Vec::new());
    let state = wait(&fake, &session, |_| None, turns(2));
    assert_eq!(last_reply(&state), "before after");
    assert_eq!(last_turn(&state), Some(TurnEnd::Done));
    // 后面的照常，中文的回复原样
    fake.send(&id, "chinese", Vec::new());
    let state = wait(&fake, &session, |_| None, turns(3));
    assert_eq!(last_reply(&state), "你好，世界");
}

#[test]
fn 假_acp_程序_新建会话页问模型_问完关掉会话() {
    let Some(fake) = Fake::new("caps", "") else {
        return;
    };
    let caps = fake
        .agents
        .caps(&CapsAsk {
            agent: Program::ACP,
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
            agent: Program::ACP,
            command: String::new(),
            refresh: true,
        })
        .unwrap_err();
    assert!(err.to_string().contains(tr("预设未填写 ACP 命令")));
}

#[test]
fn 没装的_acp_程序_说怎么装() {
    let Some(fake) = Fake::new("missing", "") else {
        return;
    };
    let err = fake
        .agents
        .caps(&CapsAsk {
            agent: Program::ACP,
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
            agent: Program::ACP,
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

/// agy 开会话的回答里没报老的模式：运行中换模式照旧发 `session/set_mode`（原来一直发），程序答应了
/// 界面才显示换了。
#[test]
fn 假_agy_没报模式_运行中换模式照发() {
    let Some(fake) = Fake::agy_with("agy-bare", "--agy --agy-bare") else {
        return;
    };
    let (id, session) = fake.open("hello");
    let state = wait(&fake, &session, |_| None, turns(1));
    let modes: Vec<&str> = state.caps.modes.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(modes, ["supervised", "edits", "plan", "auto", "full"]);
    assert_eq!(state.info.mode, "auto");
    // 开会话时没报模式的不设（原来就这样）
    assert!(fake.sent("session/set_mode").is_empty());
    let set_mode = |mode: &str| {
        fake.agents
            .set(Set {
                id: id.clone(),
                mode: Some(mode.into()),
                ..Default::default()
            })
            .unwrap();
        wait(&fake, &session, |_| None, |s| s.info.mode == mode);
    };
    set_mode("plan");
    set_mode("edits");
    set_mode("full");
    let sent: Vec<String> = (fake.sent("session/set_mode").into_iter())
        .map(|p| p["modeId"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(sent, ["plan", "accept-edits", "auto"]);
}

/// agy 的模式里多列了一个别家的写法（`yolo`）：不认，完全访问照旧是 `auto` 加我们放行。
#[test]
fn 假_agy_列了别家写法的模式_完全访问照旧用_auto() {
    let Some(mut fake) = Fake::agy_with("agy-yolo", "--agy --agy-yolo") else {
        return;
    };
    fake.mode = "supervised".into();
    let (id, session) = fake.open("hello");
    let state = wait(&fake, &session, |_| None, turns(1));
    let modes: Vec<&str> = state.caps.modes.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(modes, ["supervised", "edits", "plan", "auto", "full"]);
    fake.agents
        .set(Set {
            id: id.clone(),
            mode: Some("full".into()),
            ..Default::default()
        })
        .unwrap();
    wait(&fake, &session, |_| None, |s| s.info.mode == "full");
    let sent: Vec<String> = (fake.sent("session/set_mode").into_iter())
        .map(|p| p["modeId"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(sent, ["default", "auto"]);
    // 要批准的由我们放行：不出卡片，工具照做
    fake.send(&id, "tool", Vec::new());
    let state = wait(&fake, &session, |_| None, turns(2));
    assert!(state.asks.is_empty());
    assert_eq!(last_reply(&state), "ran");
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

/// 开会话时程序问人（不属于哪个会话的提问，登录时要人填点什么、在网页上点一下这类）：握手还没完、
/// 驱动没起来，也列成卡片等人回答，不再一律回「取消」。填得不对的说一声再问。
#[test]
fn 假_acp_程序_开会话时问人_列成卡片_填错再问_答了接着开() {
    let Some(fake) = Fake::new("ask-start", "--ask-at-start") else {
        return;
    };
    let (id, session) = fake.open("started");
    let mut seen: Vec<String> = Vec::new();
    let state = wait(
        &fake,
        &session,
        |ask| {
            let AskKind::Question { questions } = &ask.kind else {
                panic!("{:?}", ask.kind);
            };
            if seen.contains(&ask.id) {
                return None;
            }
            seen.push(ask.id.clone());
            let ids: Vec<&str> = questions.iter().map(|q| q.id.as_str()).collect();
            assert_eq!(ids, ["name", "lang", "tags", "public", "port"]);
            // 头一回端口填了字
            let port = match seen.len() {
                1 => "abc",
                _ => "8080",
            };
            Some(Answer {
                id: id.clone(),
                ask: ask.id.clone(),
                answers: vec![
                    vec!["kuai".into()],
                    vec!["Rust".into()],
                    vec!["cli".into()],
                    vec!["是".into()],
                    vec![port.into()],
                ],
                ..Default::default()
            })
        },
        turns(1),
    );
    print(&state);
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert!(
        notices(&state).iter().any(|text| text.contains("Port")),
        "{:?}",
        notices(&state)
    );
    assert_eq!(
        last_reply(&state),
        r#"start=accept {"lang": "rs", "name": "kuai", "port": 8080, "public": true, "tags": ["cli"]}"#
    );
    assert!(state.asks.is_empty());
    assert_eq!(fake.sent("session/new").len(), 1);
}

#[test]
fn 假_acp_程序_开会话时要人打开链接_不打开的回它不给() {
    let Some(fake) = Fake::new("ask-start-link", "--ask-at-start-link") else {
        return;
    };
    let (id, session) = fake.open("started");
    let mut detail = String::new();
    let state = wait(
        &fake,
        &session,
        |ask| {
            if !detail.is_empty() {
                return None;
            }
            let AskKind::Approve { detail: d, .. } = &ask.kind else {
                panic!("{:?}", ask.kind);
            };
            detail = d.clone();
            Some(Answer {
                id: id.clone(),
                ask: ask.id.clone(),
                choice: "decline".into(),
                ..Default::default()
            })
        },
        turns(1),
    );
    assert!(detail.contains("https://example.com/authorize"), "{detail}");
    assert_eq!(last_reply(&state), "start=decline");
}

/// 用客户端没说支持的模式问：照规范回参数不对（-32602），不列卡片。
#[test]
fn 假_acp_程序_开会话时用没说支持的模式问_回参数不对() {
    let Some(fake) = Fake::new("ask-start-odd", "--ask-at-start-odd") else {
        return;
    };
    let (_, session) = fake.open("started");
    let state = wait(
        &fake,
        &session,
        |ask| panic!("不该有卡片：{ask:?}"),
        turns(1),
    );
    assert_eq!(last_reply(&state), "start=error -32602");
}

/// 新建会话页问模型时没有会话、卡片没处放：程序问的回「取消」，模型照样读得到。
#[test]
fn 假_acp_程序_新建会话页问模型时程序问人_回取消() {
    let Some(fake) = Fake::new("caps-ask", "--ask-at-start") else {
        return;
    };
    let caps = fake
        .agents
        .caps(&CapsAsk {
            agent: Program::ACP,
            command: fake.command.clone(),
            refresh: true,
        })
        .unwrap();
    let models: Vec<&str> = caps.models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(models, ["m1", "m2"]);
    let answers: Vec<Value> = (fake.log().into_iter())
        .filter(|message| message.get("method").is_none() && message["id"] == 1001)
        .collect();
    assert_eq!(answers.len(), 1, "{answers:?}");
    assert_eq!(answers[0]["result"]["action"], "cancel");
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

/// 压缩对话留下的摘要（一块一块来的）跟「对话已压缩」一起显示。
#[test]
fn 假_acp_程序_压缩对话留下的摘要显示出来() {
    let Some(fake) = Fake::new("summary", "") else {
        return;
    };
    let (_, session) = fake.open("compact with summary");
    let state = wait(&fake, &session, |_| None, turns(1));
    print(&state);
    assert_eq!(last_reply(&state), "compacted");
    assert_eq!(
        notices(&state),
        [
            "Context almost full",
            "对话已压缩\nKept the plan and the open questions."
        ]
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
    // 记下要在终端里输入的那一行，命令当作一直没运行完（不自己往下走）
    let opened: Arc<Mutex<Vec<String>>> = Arc::default();
    {
        let opened = opened.clone();
        on_term(&fake, move |line, name| {
            lock(&opened).push(line.to_string());
            Ok(term_of(name, false))
        });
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
                ..
            } = &ask.kind
            else {
                return None;
            };
            cards.push((title.clone(), detail.clone(), choices.clone()));
            // `KUAI_REAL_ACP_METHOD` 指定先选哪个登录方式
            let term = std::env::var("KUAI_REAL_ACP_METHOD").ok().or_else(|| {
                (choices.iter())
                    .find(|choice| choice.label.starts_with("在终端中登录"))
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
    assert!(state.info.error.contains("未登录"), "{}", state.info.error);
}
