//! 会话本身的测试。`真程序_*` 要本机装着、登录了那家程序，默认不跑：
//! `cargo test -p kuaid 真程序_claude -- --ignored --nocapture`（工作目录在 `target/tmp/agent-live/`，
//! 程序那边留下的会话记录要自己清）。

use super::*;
use fr_core::agent::{AskKind, ChoiceKind};

/// 推给客户端的：一行一条。
fn capture() -> (Outbox, impl Fn() -> Vec<String>) {
    let (reader, writer) = std::io::pipe().unwrap();
    let out = Outbox::new(writer);
    let got = Arc::new(Mutex::new(Vec::new()));
    let sink = got.clone();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(reader)
            .lines()
            .map_while(Result::ok)
        {
            sink.lock().unwrap().push(line);
        }
    });
    (out, move || got.lock().unwrap().clone())
}

fn quiet_session() -> Arc<Session> {
    Session::build(
        "a1".into(),
        Agent::Claude,
        "claude".into(),
        "/w#1".into(),
        "/w".into(),
        0,
        None,
        State::default(),
        Meta::default(),
    )
}

/// 什么也不做的驱动：只表示程序在运行。
struct Parked;

impl Driver for Parked {
    fn send(&self, _: &Message, _: Delivery) -> Result<()> {
        Ok(())
    }
    fn answer(&self, _: &Ask, _: &Answer) -> Result<()> {
        Ok(())
    }
    fn interrupt(&self) -> Result<()> {
        Ok(())
    }
    fn set(&self, _: &Set) -> Result<()> {
        Ok(())
    }
    fn kill(&self) {}
}

#[test]
fn 干活和等回答的会话不让常驻进程闲着退出() {
    let agents = Agents::new(None);
    let session = quiet_session();
    lock(&agents.0.sessions).insert("a1".into(), session.clone());
    let set = |status| lock(&session.core).state.info.status = status;
    set(Status::Running);
    assert!(!agents.busy(), "程序没在运行的不算");
    *lock(&session.driver) = Some(Arc::new(Parked));
    assert!(agents.busy());
    set(Status::Waiting);
    assert!(agents.busy());
    set(Status::Idle);
    assert!(!agents.busy());
}

/// 记着结束了几次的驱动。
#[derive(Default)]
struct Counted(std::sync::atomic::AtomicUsize);

impl Driver for Counted {
    fn send(&self, _: &Message, _: Delivery) -> Result<()> {
        Ok(())
    }
    fn answer(&self, _: &Ask, _: &Answer) -> Result<()> {
        Ok(())
    }
    fn interrupt(&self) -> Result<()> {
        Ok(())
    }
    fn set(&self, _: &Set) -> Result<()> {
        Ok(())
    }
    fn kill(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// 说过一句话、回答完、闲着的会话，程序在运行（`driver`）。
fn idle_session(agents: &Agents, driver: Arc<dyn Driver>) -> Arc<Session> {
    let session = quiet_session();
    let sink = session.sink();
    let user = Body::User {
        text: "hi".into(),
        images: Vec::new(),
    };
    sink.item(sink.new_item("u1", ItemStatus::Done, user));
    sink.info(|info| info.session = "s1".into());
    sink.status(Status::Idle);
    lock(&session.core).started = Some(Instant::now());
    *lock(&session.driver) = Some(driver);
    lock(&agents.0.sessions).insert("a1".into(), session.clone());
    session
}

#[test]
fn 闲置够久的会话休眠_结束程序_写一条提示_不算干活() {
    let agents = Agents::new(None);
    let driver = Arc::new(Counted::default());
    let session = idle_session(&agents, driver.clone());
    let work = lock(&session.core).last_work;
    assert_eq!(
        agents.sleep_idle(Duration::from_secs(3600), 30, &|_, _| false),
        0,
        "还没闲置够"
    );
    assert_eq!(agents.sleep_idle(Duration::ZERO, 30, &|_, _| false), 1);
    assert_eq!(driver.0.load(Ordering::SeqCst), 1, "程序结束了");
    assert!(lock(&session.driver).is_none());
    let core = lock(&session.core);
    assert_eq!(core.state.info.status, Status::Stopped);
    assert!(core.state.info.slept && core.state.info.brief().slept);
    let last = core.state.items.last().unwrap();
    assert!(
        matches!(&last.body, Body::Notice { text, warn: false } if text == "闲置 30 分钟，已休眠"),
        "{last:?}"
    );
    assert_eq!(core.last_work, work, "休眠不算干活");
    drop(core);
    assert_eq!(
        agents.sleep_idle(Duration::ZERO, 30, &|_, _| false),
        0,
        "已经休眠了"
    );
}

#[test]
fn 标了不自动休眠的_开着的_刚看过的不休眠() {
    let agents = Agents::new(None);
    let driver = Arc::new(Counted::default());
    let session = idle_session(&agents, driver.clone());
    // 两分钟前就闲着了
    lock(&session.core).started = Instant::now().checked_sub(Duration::from_secs(120));
    let try_sleep = |after: u64| agents.sleep_idle(Duration::from_secs(after), 30, &|_, _| false);
    assert_eq!(
        agents.sleep_idle(Duration::ZERO, 30, &|id, _| id == "a1"),
        0,
        "标了不自动休眠"
    );
    let (out, _inbox) = crate::term::tests::mailbox();
    agents.watch(1, 7, "a1", &out).unwrap();
    assert_eq!(try_sleep(0), 0, "开着");
    agents.unwatch(1, None);
    assert_eq!(try_sleep(60), 0, "刚看过");
    assert_eq!(driver.0.load(Ordering::SeqCst), 0);
    assert_eq!(try_sleep(0), 1, "看过一阵了");
}

#[test]
fn 干活_等回答_排着话_没说过话_接不上的会话不休眠() {
    let agents = Agents::new(None);
    let driver = Arc::new(Counted::default());
    let session = idle_session(&agents, driver.clone());
    let try_sleep = || agents.sleep_idle(Duration::ZERO, 30, &|_, _| false);
    let edit = |change: &dyn Fn(&mut Core)| change(&mut lock(&session.core));
    edit(&|core| core.base = Status::Running);
    assert_eq!(try_sleep(), 0, "在干活");
    edit(&|core| core.base = Status::Idle);
    edit(&|core| core.state.info.queued.push(Queued::default()));
    assert_eq!(try_sleep(), 0, "有排着的话");
    edit(&|core| core.state.info.queued.clear());
    edit(&|core| core.state.info.session.clear());
    assert_eq!(try_sleep(), 0, "没有程序那边的会话号，接不上");
    edit(&|core| core.state.info.session = "s1".into());
    edit(&|core| core.state.items.clear());
    assert_eq!(try_sleep(), 0, "没说过话");
    assert_eq!(driver.0.load(Ordering::SeqCst), 0);
    lock(&session.held).busy = true;
    assert_eq!(try_sleep(), 0, "在等代理");
}

/// 记下交给它的话的驱动。
#[derive(Default)]
struct Recorder(Mutex<Vec<String>>);

impl Driver for Recorder {
    fn send(&self, message: &Message, _: Delivery) -> Result<()> {
        self.0.lock().unwrap().push(message.text.clone());
        Ok(())
    }
    fn answer(&self, _: &Ask, _: &Answer) -> Result<()> {
        Ok(())
    }
    fn interrupt(&self) -> Result<()> {
        Ok(())
    }
    fn set(&self, _: &Set) -> Result<()> {
        Ok(())
    }
    fn kill(&self) {}
}

#[test]
fn 转交_新会话带上原来的对话_第一句话垫上_原会话结束程序() {
    let agents = Agents::new(None);
    let driver = Arc::new(Counted::default());
    let old = idle_session(&agents, driver.clone());
    let sink = old.sink();
    sink.item(sink.new_item(
        "m1",
        ItemStatus::Done,
        Body::Assistant {
            text: "已修改".into(),
        },
    ));
    sink.info(|info| {
        info.title = "修合计".into();
        info.resume = Some(now_ms() / 1000 + 3600);
    });
    let new = Session::build(
        "a2".into(),
        Agent::Codex,
        "codex".into(),
        "/w#2".into(),
        "/w".into(),
        0,
        None,
        State::default(),
        Meta::default(),
    );
    assert!(agents.hand_over("a2", &new).is_err(), "原会话不在");
    agents.hand_over("a1", &new).unwrap();

    // 原会话：程序结束、标已转交、不再到点自动继续
    assert_eq!(driver.0.load(Ordering::SeqCst), 1);
    {
        let core = lock(&old.core);
        let info = &core.state.info;
        assert!(info.handed && info.brief().handed);
        assert_eq!(info.status, Status::Stopped);
        assert_eq!(info.resume, None);
        let last = core.state.items.last().unwrap();
        assert!(
            matches!(&last.body, Body::Notice { text, .. } if text == "已转交给 Codex"),
            "{last:?}"
        );
    }

    // 新会话：照搬的条目淡着画，后面一条提示；标题照抄
    {
        let core = lock(&new.core);
        let ids: Vec<&str> = core.state.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["h-u1", "h-m1", "k1"]);
        assert!(core.state.items[0].carried() && !core.state.items[2].carried());
        assert!(matches!(
            &core.state.items[2].body,
            Body::Notice { text, .. } if text == "已从 Claude 转交 · 带上 2 条消息"
        ));
        assert_eq!(core.state.info.title, "修合计");
        assert_eq!(core.last_work, None, "转交不算干活");
    }

    // 第一句话垫上原来的对话，显示的只有这句；第二句不再垫
    let recorder = Arc::new(Recorder::default());
    *lock(&new.driver) = Some(recorder.clone());
    new.deliver("接着做".into(), Vec::new()).unwrap();
    {
        let sent = recorder.0.lock().unwrap();
        assert!(
            sent[0].starts_with("以下是此前在 Claude 中的对话（共 2 条消息）"),
            "{}",
            sent[0]
        );
        assert!(
            sent[0].contains("【用户】\nhi\n\n【Claude】\n已修改"),
            "{}",
            sent[0]
        );
        assert!(sent[0].ends_with("新的请求：\n接着做"), "{}", sent[0]);
    }
    {
        let core = lock(&new.core);
        let user = (core.state.items.iter().rev())
            .find(|item| matches!(item.body, Body::User { .. }))
            .unwrap();
        assert!(matches!(&user.body, Body::User { text, .. } if text == "接着做"));
        assert!(core.preface.is_none());
        let carried = (core.state.items.iter().filter(|item| item.carried()))
            .map(|item| item.turn)
            .max();
        assert_eq!(
            Some(user.turn),
            carried.map(|turn| turn + 1),
            "接着原来的轮数"
        );
    }
    new.sink().end_turn(TurnEnd::Done);
    new.deliver("再来".into(), Vec::new()).unwrap();
    assert_eq!(recorder.0.lock().unwrap()[1], "再来");
}

#[test]
fn 订阅时先给整份_之后只给改动() {
    let session = quiet_session();
    let sink = session.sink();
    sink.item(sink.new_item(
        "m1",
        ItemStatus::Running,
        Body::Assistant { text: "a".into() },
    ));
    sink.append("m1", "b");
    // 还没推出去就有人订阅：整份里已经有 "ab"，之后不能再收到这两件
    let (out, rx) = capture();
    {
        let mut core = lock(&session.core);
        flush(&mut core);
        let snapshot = core.state.snapshot();
        out.push(
            &events_chunk(7, &[Event::Snapshot(Box::new(snapshot))]),
            &[],
        );
        core.watchers.push(Watcher {
            conn: 1,
            id: 7,
            out: out.clone(),
        });
    }
    sink.append("m1", "c");
    sink.append("m1", "d");
    std::thread::sleep(FLUSH_DELAY * 3);
    let got = rx();
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(got[0].contains(r#""text":"ab""#), "{}", got[0]);
    // 连着的逐字输出并成一件
    assert!(
        got[1].contains(r#"{"ev":"append","id":"m1","text":"cd"}"#),
        "{}",
        got[1]
    );
}

#[test]
fn 程序退出时收尾() {
    let session = quiet_session();
    let sink = session.sink();
    {
        let mut core = lock(&session.core);
        core.turn = 1;
        core.base = Status::Running;
        let mut info = core.state.info.clone();
        info.turn = Some(now_ms());
        session.apply(&mut core, vec![Event::Info(Box::new(info))]);
    }
    sink.item(sink.new_item(
        "c1",
        ItemStatus::Running,
        Body::Command {
            command: "sleep 9".into(),
            cwd: String::new(),
            detail: String::new(),
            output: String::new(),
            exit: None,
            background: false,
        },
    ));
    sink.exited(Some("boom".into()));
    let core = lock(&session.core);
    assert_eq!(core.state.info.status, Status::Failed);
    assert_eq!(core.state.info.error, "boom");
    assert_eq!(core.state.items[0].status, ItemStatus::Failed);
    assert!(matches!(core.state.items[1].body, Body::Error { .. }));
}

#[test]
fn 存下的会话重启后读回来() {
    let root = std::env::temp_dir().join(format!("kuai-agents-{}", now_ms()));
    let agents = Agents::new(Some(root.clone()));
    let cwd = root.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let session = agents
        .create(&Open {
            agent: Agent::Codex,
            key: "k#1".into(),
            cwd: cwd.to_string_lossy().into(),
            model: "m".into(),
            ..Default::default()
        })
        .unwrap();
    lock(&agents.0.sessions).insert(session.id.clone(), session.clone());
    let sink = session.sink();
    let mut item = sink.new_item(
        "u1",
        ItemStatus::Done,
        Body::User {
            text: "hi".into(),
            images: Vec::new(),
        },
    );
    item.turn = 1;
    sink.item(item);
    sink.info(|info| info.session = "thread-1".into());
    let resume = now_ms() / 1000 + 3600;
    sink.resume_at(resume);
    sink.caps(Caps {
        models: vec![fr_core::agent::Model {
            id: "m".into(),
            ..Default::default()
        }],
        ..Default::default()
    });
    let id = session.id.clone();
    drop(session);
    agents.stop_all();
    let again = Agents::new(Some(root.clone()));
    let loaded = again.get(&id).expect("读回来");
    {
        let core = lock(&loaded.core);
        assert_eq!(core.state.info.status, Status::Stopped);
        assert_eq!(core.state.info.session, "thread-1");
        assert_eq!(core.state.info.model, "m");
        // 等着到点自动继续的接着等
        assert_eq!(core.state.info.resume, Some(resume));
        assert_eq!(core.state.items.len(), 1);
        assert_eq!(core.turn, 1);
        // 程序还没起来，模型列表照样有
        assert_eq!(core.state.caps.models[0].id, "m");
    }
    // 归档：目录留着，下次启动不列
    let archived = again.close(&id, true).expect("说过话的存下");
    assert_eq!(archived.agent, Some(Agent::Codex));
    assert_eq!(archived.resume.as_deref(), Some("thread-1"));
    assert!(Agents::new(Some(root.clone())).get(&id).is_none());
    assert!(root.join(&id).join("items.jsonl").is_file());
    // 「继续」：写回没归档，常驻进程再启动时照样列出来
    let restored = again.restore(&archived, "").expect("恢复");
    assert_eq!(
        lock(&restored.core).state.info.resume,
        None,
        "归档过的不再等"
    );
    assert!(Agents::new(Some(root.clone())).get(&id).is_some());
    let _ = std::fs::remove_dir_all(&root);
}

/// 1.39.0 原样存名字：另一台电脑建的对话会话，在 Windows 主机自己的 Kuai 里另成一组。
#[test]
fn 名字在_windows_上统一成一种写法() {
    let given = "C:/Users/me/Repo\u{1f}4";
    let want = match cfg!(windows) {
        true => "c:/users/me/repo\u{1f}4",
        false => given,
    };
    let root = std::env::temp_dir().join(format!("kuai-agents-key-{}", now_ms()));
    let agents = Agents::new(Some(root.clone()));
    let cwd = root.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let session = agents
        .create(&Open {
            agent: Agent::Claude,
            key: given.into(),
            cwd: cwd.to_string_lossy().into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(session.key, want);
    assert_eq!(session.list_info().key, want);
    // 旧版存在盘上的是原样的（这里写成反斜杠的那种），读回来也统一
    let id = session.id.clone();
    drop(session);
    let path = root.join(&id).join("meta.json");
    let mut meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(meta["key"], want);
    meta["key"] = "C:\\Users\\me\\Repo\u{1f}4".into();
    std::fs::write(&path, serde_json::to_vec(&meta).unwrap()).unwrap();
    let again = Agents::new(Some(root.clone()));
    let loaded = again.get(&id).expect("读回来");
    match cfg!(windows) {
        true => assert_eq!(loaded.key, want),
        false => assert_eq!(loaded.key, "C:\\Users\\me\\Repo\u{1f}4"),
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn 跟着程序实际在改的工作树() {
    let root = std::env::temp_dir().join(format!("kuai-follow-{}", now_ms()));
    let (main, other) = (root.join("main"), root.join("other"));
    std::fs::create_dir_all(&main).unwrap();
    let git = |dir: &Path, args: &[&str]| {
        fr_core::git::run(dir, args).unwrap_or_else(|err| panic!("git {args:?}: {err:#}"))
    };
    git(&main, &["init", "-q", "-b", "main"]);
    std::fs::write(main.join("a.txt"), "a").unwrap();
    git(&main, &["add", "-A"]);
    git(
        &main,
        &[
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-q",
            "-m",
            "init",
        ],
    );
    git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "side",
            other.to_str().unwrap(),
        ],
    );
    let session = Session::build(
        "a1".into(),
        Agent::Claude,
        "claude".into(),
        "k#1".into(),
        crate::dirs::shown(main.to_str().unwrap()),
        0,
        None,
        State::default(),
        Meta::default(),
    );
    let sink = session.sink();
    let edit = |id: &str, path: PathBuf| {
        let file = fr_core::agent::FileEdit::new(
            path.to_string_lossy(),
            fr_core::agent::EditOp::Update,
            Vec::new(),
        );
        let mut item = sink.new_item(
            id,
            ItemStatus::Done,
            Body::Edit {
                files: vec![file],
                output: String::new(),
            },
        );
        item.end = Some(item.at);
        sink.item(item);
    };
    let wait = |want: &dyn Fn(&str) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let work = lock(&session.core).state.info.work.clone();
            if want(&work) {
                return work;
            }
            assert!(Instant::now() < deadline, "没等到：{work:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    // 改了另一个工作树里的文件：跟过去。期望的路径也向 git 取：临时目录可能是 8.3 短名
    // （CI 上的 `RUNNER~1`），git 报长名
    edit("e1", other.join("a.txt"));
    let work = wait(&|work| !work.is_empty());
    let top = String::from_utf8(git(&other, &["rev-parse", "--show-toplevel"])).unwrap();
    assert!(same_path(&work, top.trim()), "{work} {top}");
    assert_eq!(lock(&session.core).state.info.brief().work, work);
    // 仓库外面的不管
    edit("e2", std::env::temp_dir().join("x.txt"));
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(lock(&session.core).state.info.work, work);
    // 回到原来的工作树：清掉
    edit("e3", main.join("a.txt"));
    wait(&|work| work.is_empty());
    git(
        &main,
        &["worktree", "remove", "--force", other.to_str().unwrap()],
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn 用量重置后自动继续() {
    let session = quiet_session();
    *lock(&session.driver) = Some(Arc::new(Parked));
    let agents = Agents::new(None);
    lock(&agents.0.sessions).insert("a1".into(), session.clone());
    let sink = session.sink();
    sink.status(Status::Idle);
    let resume = || lock(&session.core).state.info.resume;
    let now = now_ms() / 1000;
    sink.resume_at(now);
    assert_eq!(resume(), None, "已经过了的不记");
    sink.resume_at(now + 3600);
    assert_eq!(resume(), Some(now + 3600));
    assert!(agents.busy(), "等着的会话不让常驻进程闲着退出");
    // 取消
    agents
        .set(Set {
            id: "a1".into(),
            cancel_resume: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(resume(), None);
    assert!(!agents.busy());
    // 自己先说了话
    sink.resume_at(now + 3600);
    session.send("接着".into(), Vec::new()).unwrap();
    assert_eq!(resume(), None);
    sink.end_turn(TurnEnd::Done);
    // 设置里关了：不记
    agents
        .send(fr_core::agent::Send {
            id: "a1".into(),
            text: "再来".into(),
            no_resume: true,
            ..Default::default()
        })
        .unwrap();
    sink.end_turn(TurnEnd::Done);
    sink.limit_reset(now + 3600);
    assert_eq!(resume(), None);
    session.set_no_resume(false);
    // 到点替他说
    sink.resume_at(now_ms() / 1000 + 1);
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        {
            let core = lock(&session.core);
            let said =
                core.state.items.iter().any(
                    |item| matches!(&item.body, Body::User { text, .. } if text == tr("继续")),
                );
            if said {
                assert_eq!(core.state.info.resume, None);
                assert_eq!(core.state.info.status, Status::Running);
                break;
            }
        }
        assert!(Instant::now() < deadline, "到点没有发");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// 等到 `done` 成立（最多 `secs` 秒），每次看到要回答的事交给 `on_ask`。
fn wait_for(
    session: &Arc<Session>,
    secs: u64,
    mut on_ask: impl FnMut(&Ask) -> Option<Answer>,
    done: impl Fn(&State) -> bool,
    agents: &Agents,
) -> State {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let state = lock(&session.core).state.clone();
        if done(&state) {
            return state;
        }
        if let Some(ask) = state.asks.first()
            && let Some(answer) = on_ask(ask)
        {
            agents.answer(answer).expect("回答");
        }
        assert!(Instant::now() < deadline, "超时：{:#?}", state);
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn print_items(state: &State) {
    for item in &state.items {
        let body = serde_json::to_string(&item.body).unwrap();
        let body: String = body.chars().take(200).collect();
        eprintln!("  [{}] {:?} {}", item.turn, item.status, body);
    }
    eprintln!("  info: {:?}", state.info);
}

#[test]
fn 列表里看一眼的一行去掉_markdown() {
    let cases = [
        (
            "已在 `src/calc.py:9` 新增 `mul(a, b)`，返回 `a * b`。\n\n下一段",
            "已在 src/calc.py:9 新增 mul(a, b)，返回 a * b。",
        ),
        (
            "已在 [calc.py](/tmp/demo/src/calc.py) 添加 `mul`。",
            "已在 calc.py 添加 mul。",
        ),
        ("\n## 改了什么\n- 一条", "改了什么"),
        ("- **加了** `mul` 函数", "加了 mul 函数"),
        ("1. 先读文件", "先读文件"),
        ("> 引用的话", "引用的话"),
        ("```rust\nfn main() {}\n```", "fn main() {}"),
        ("![截图](a.png) 看这里", "截图 看这里"),
        ("数组 a[0] 和 __init__ 照留", "数组 a[0] 和 __init__ 照留"),
    ];
    for (text, want) in cases {
        assert_eq!(glance(text), want, "{text:?}");
    }
}

/// 真的 Claude Code：开会话、批准一次改文件、换模型、排队、停下。
#[test]
#[ignore]
fn 真程序_claude() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/tmp/agent-live")
        .join(now_ms().to_string());
    let cwd = root.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let agents = Agents::new(Some(root.join("agents")));
    let id = agents
        .open(
            Open {
                agent: Agent::Claude,
                key: "live#1".into(),
                cwd: cwd.to_string_lossy().into(),
                model: "haiku".into(),
                mode: "supervised".into(),
                text: "Create a file named hello.txt containing the word hi. Then reply with just: done"
                    .into(),
                ..Default::default()
            },
            None,
        )
        .unwrap();
    let session = agents.get(&id).unwrap();
    let state = wait_for(
        &session,
        120,
        |ask| {
            eprintln!("ask: {ask:?}");
            let AskKind::Approve { choices, .. } = &ask.kind else {
                return None;
            };
            let allow = choices.iter().find(|c| c.kind == ChoiceKind::Allow)?;
            Some(Answer {
                id: id.clone(),
                ask: ask.id.clone(),
                choice: allow.id.clone(),
                ..Default::default()
            })
        },
        |state| {
            state
                .items
                .iter()
                .any(|item| matches!(item.body, Body::Turn { .. }))
        },
        &agents,
    );
    print_items(&state);
    assert!(cwd.join("hello.txt").is_file(), "文件没建出来");
    assert!(!state.caps.models.is_empty());
    assert!(!state.info.session.is_empty());
    // 换模型
    agents
        .set(Set {
            id: id.clone(),
            model: Some("sonnet".into()),
            ..Default::default()
        })
        .unwrap();
    wait_for(
        &session,
        30,
        |_| None,
        |s| s.info.model == "sonnet",
        &agents,
    );
    // 一轮在跑时再说一句：排队，这一轮完了接着
    agents
        .send(fr_core::agent::Send {
            id: id.clone(),
            text: "Count slowly from 1 to 5 using a PowerShell command that sleeps 1 second between numbers.".into(),
            ..Default::default()
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    agents
        .send(fr_core::agent::Send {
            id: id.clone(),
            text: "Now reply with just: second".into(),
            ..Default::default()
        })
        .unwrap();
    eprintln!("queued: {:?}", lock(&session.core).state.info.queued);
    let state = wait_for(
        &session,
        180,
        |ask| {
            let AskKind::Approve { choices, .. } = &ask.kind else {
                return None;
            };
            Some(Answer {
                id: id.clone(),
                ask: ask.id.clone(),
                choice: choices.first()?.id.clone(),
                ..Default::default()
            })
        },
        // 排着的话 Claude Code 在下一次调用工具后就交给它（插进这一轮），不一定另起一轮
        |state| {
            state
                .items
                .iter()
                .filter(|item| matches!(item.body, Body::Turn { .. }))
                .count()
                >= 2
                && state.info.queued.is_empty()
                && state.info.status == Status::Idle
        },
        &agents,
    );
    print_items(&state);
    let session_id = state.info.session.clone();
    agents.close(&id, false);
    eprintln!("claude session: {session_id}");
}

/// 真的 Codex：开会话、批准命令、插话、停下。
#[test]
#[ignore]
fn 真程序_codex() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/tmp/agent-live")
        .join(now_ms().to_string());
    let cwd = root.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let agents = Agents::new(Some(root.join("agents")));
    let id = agents
        .open(
            Open {
                agent: Agent::Codex,
                key: "live#2".into(),
                cwd: cwd.to_string_lossy().into(),
                effort: "low".into(),
                mode: "supervised".into(),
                text: "Using one shell command, create a file named hello.txt containing the word hi. Then reply with just: done"
                    .into(),
                ..Default::default()
            },
            None,
        )
        .unwrap();
    let session = agents.get(&id).unwrap();
    let approve = |ask: &Ask| {
        eprintln!("ask: {ask:?}");
        let AskKind::Approve { choices, .. } = &ask.kind else {
            return None;
        };
        let allow = choices.iter().find(|c| c.kind == ChoiceKind::Allow)?;
        Some(Answer {
            id: id.clone(),
            ask: ask.id.clone(),
            choice: allow.id.clone(),
            ..Default::default()
        })
    };
    let state = wait_for(
        &session,
        240,
        approve,
        |state| {
            state
                .items
                .iter()
                .any(|item| matches!(item.body, Body::Turn { .. }))
        },
        &agents,
    );
    print_items(&state);
    eprintln!("models: {}", state.caps.models.len());
    assert!(!state.info.session.is_empty());
    // 干活时插话
    agents
        .send(fr_core::agent::Send {
            id: id.clone(),
            text: "Run a shell command that prints the numbers 1 to 5 with a 1 second pause between them.".into(),
            ..Default::default()
        })
        .unwrap();
    std::thread::sleep(Duration::from_secs(6));
    agents
        .send(fr_core::agent::Send {
            id: id.clone(),
            text: "After that, end your reply with the word: second".into(),
            ..Default::default()
        })
        .unwrap();
    let state = wait_for(
        &session,
        240,
        approve,
        |state| {
            state
                .items
                .iter()
                .filter(|item| matches!(item.body, Body::Turn { .. }))
                .count()
                >= 2
                && state.info.status == Status::Idle
        },
        &agents,
    );
    print_items(&state);
    let thread = state.info.session.clone();
    agents.close(&id, false);
    eprintln!("codex thread: {thread}");
}

/// 真的 OpenCode：开会话、建文件、插话。
#[test]
#[ignore]
fn 真程序_opencode() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/tmp/agent-live")
        .join(now_ms().to_string());
    let cwd = root.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let agents = Agents::new(Some(root.join("agents")));
    let caps = agents
        .caps(&fr_core::agent::CapsAsk {
            agent: Agent::OpenCode,
            ..Default::default()
        })
        .expect("模型列表");
    eprintln!(
        "models: {} default: {:?} commands: {}",
        caps.models.len(),
        caps.models.iter().find(|m| m.default).map(|m| &m.id),
        caps.commands.len()
    );
    let model = caps
        .models
        .iter()
        .find(|m| m.id == "openai/gpt-6.2-sol")
        .or_else(|| caps.models.iter().find(|m| m.default))
        .map(|m| m.id.clone())
        .unwrap_or_default();
    let id = agents
        .open(
            Open {
                agent: Agent::OpenCode,
                key: "live#3".into(),
                cwd: cwd.to_string_lossy().into(),
                model: model.clone(),
                effort: "low".into(),
                text: "Create a file named hello.txt containing the word hi. Then reply with just: done".into(),
                ..Default::default()
            },
            None,
        )
        .unwrap();
    let session = agents.get(&id).unwrap();
    let approve = |ask: &Ask| {
        eprintln!("ask: {ask:?}");
        let AskKind::Approve { choices, .. } = &ask.kind else {
            return None;
        };
        Some(Answer {
            id: id.clone(),
            ask: ask.id.clone(),
            choice: choices.first()?.id.clone(),
            ..Default::default()
        })
    };
    let state = wait_for(
        &session,
        240,
        approve,
        |state| {
            state
                .items
                .iter()
                .any(|item| matches!(item.body, Body::Turn { .. }))
        },
        &agents,
    );
    print_items(&state);
    let oc_session = state.info.session.clone();
    // 插话
    agents
        .send(fr_core::agent::Send {
            id: id.clone(),
            text: "Run a shell command that prints the numbers 1 to 5 with a 1 second pause between them.".into(),
            ..Default::default()
        })
        .unwrap();
    std::thread::sleep(Duration::from_secs(5));
    agents
        .send(fr_core::agent::Send {
            id: id.clone(),
            text: "After that, end your reply with the word: second".into(),
            ..Default::default()
        })
        .unwrap();
    let state = wait_for(
        &session,
        240,
        approve,
        |state| {
            state
                .items
                .iter()
                .filter(|item| matches!(item.body, Body::Turn { .. }))
                .count()
                >= 2
                && state.info.status == Status::Idle
        },
        &agents,
    );
    print_items(&state);
    agents.close(&id, false);
    super::opencode::delete_session("opencode", &oc_session).expect("删掉测试会话");
    agents.stop_all();
    eprintln!("opencode session: {oc_session} (已删)");
}

/// 真程序：说一句、休眠（结束程序），再问上一句说了什么，程序接着原来的会话答得出。`程序`：claude、
/// codex、opencode、agy（环境变量 `FR_LIVE_AGENT`，默认 claude）。
/// `FR_LIVE_AGENT=codex cargo test -p kuaid 真程序_休眠 -- --ignored --nocapture`
#[test]
#[ignore]
fn 真程序_休眠后发消息接着原来的会话() {
    let agent = match std::env::var("FR_LIVE_AGENT").as_deref() {
        Ok("codex") => Agent::Codex,
        Ok("opencode") => Agent::OpenCode,
        Ok("agy") => Agent::Agy,
        _ => Agent::Claude,
    };
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/tmp/agent-live")
        .join(now_ms().to_string());
    let cwd = root.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let agents = Agents::new(Some(root.join("agents")));
    let (model, effort) = match agent {
        Agent::Claude => ("haiku", ""),
        Agent::Codex => ("", "low"),
        Agent::OpenCode => ("openai/gpt-6.2-sol", "low"),
        Agent::Agy => ("gemini-4-hydrogen", "low"),
    };
    let id = agents
        .open(
            Open {
                agent,
                key: "live#9".into(),
                cwd: cwd.to_string_lossy().into(),
                model: model.into(),
                effort: effort.into(),
                text: "Remember this word: pineapple. Reply with just: ok".into(),
                ..Default::default()
            },
            None,
        )
        .unwrap();
    let session = agents.get(&id).unwrap();
    let turns = |state: &State, n: usize| {
        state
            .items
            .iter()
            .filter(|item| matches!(item.body, Body::Turn { .. }))
            .count()
            >= n
            && state.info.status == Status::Idle
    };
    let state = wait_for(&session, 180, |_| None, |s| turns(s, 1), &agents);
    print_items(&state);
    let pid = lock(&session.driver).as_ref().and_then(|d| d.process());
    eprintln!("process: {pid:?}");
    assert_eq!(
        agents.sleep_idle(Duration::ZERO, 30, &|_, _| false),
        1,
        "休眠"
    );
    let state = lock(&session.core).state.clone();
    assert!(state.info.slept);
    assert_eq!(state.info.status, Status::Stopped);
    let notice = state.items.last().unwrap();
    eprintln!("notice: {:?}", notice.body);
    agents
        .send(fr_core::agent::Send {
            id: id.clone(),
            text: "What word did I ask you to remember? Reply with just the word.".into(),
            ..Default::default()
        })
        .unwrap();
    let state = wait_for(&session, 180, |_| None, |s| turns(s, 2), &agents);
    print_items(&state);
    assert!(!state.info.slept);
    let answer = state
        .items
        .iter()
        .rev()
        .find_map(|item| match &item.body {
            Body::Assistant { text } => Some(text.to_lowercase()),
            _ => None,
        })
        .unwrap_or_default();
    assert!(answer.contains("pineapple"), "没接上原来的会话：{answer}");
    let program_session = state.info.session.clone();
    agents.close(&id, false);
    let note = match agent {
        Agent::OpenCode => {
            super::opencode::delete_session("opencode", &program_session).expect("删掉测试会话");
            "已删"
        }
        _ => "要自己清",
    };
    agents.stop_all();
    eprintln!("{} session: {program_session}（{note}）", agent.program());
}

/// 真程序：Claude 记一个词，转交给 Codex，Codex 从垫上的原对话里答得出。两边留下的会话记录要自己清。
/// `cargo test -p kuaid --bin kuaid 真程序_转交 -- --ignored --nocapture`
#[test]
#[ignore]
fn 真程序_转交给另一家_接得上原来的对话() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/tmp/agent-live")
        .join(now_ms().to_string());
    let cwd = root.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let agents = Agents::new(Some(root.join("agents")));
    let turns = |state: &State, n: usize| {
        state
            .items
            .iter()
            .filter(|item| matches!(item.body, Body::Turn { .. }) && !item.carried())
            .count()
            >= n
            && state.info.status == Status::Idle
    };
    let from = agents
        .open(
            Open {
                agent: Agent::Claude,
                key: "live#10".into(),
                cwd: cwd.to_string_lossy().into(),
                model: "haiku".into(),
                text: "Remember this word: pineapple. Reply with just: ok".into(),
                ..Default::default()
            },
            None,
        )
        .unwrap();
    let old = agents.get(&from).unwrap();
    wait_for(&old, 180, |_| None, |s| turns(s, 1), &agents);
    let claude_session = lock(&old.core).state.info.session.clone();
    let id = agents
        .open(
            Open {
                agent: Agent::Codex,
                key: "live#11".into(),
                cwd: cwd.to_string_lossy().into(),
                effort: "low".into(),
                from: from.clone(),
                ..Default::default()
            },
            None,
        )
        .unwrap();
    {
        let core = lock(&old.core);
        assert!(core.state.info.handed);
        assert!(lock(&old.driver).is_none(), "原会话的程序结束了");
    }
    let session = agents.get(&id).unwrap();
    agents
        .send(fr_core::agent::Send {
            id: id.clone(),
            text: "What word did the user ask you to remember? Reply with just the word.".into(),
            ..Default::default()
        })
        .unwrap();
    let state = wait_for(&session, 240, |_| None, |s| turns(s, 1), &agents);
    print_items(&state);
    let answer = (state.items.iter().rev())
        .find_map(|item| match &item.body {
            Body::Assistant { text } if !item.carried() => Some(text.to_lowercase()),
            _ => None,
        })
        .unwrap_or_default();
    assert!(answer.contains("pineapple"), "没接上原来的对话：{answer}");
    let codex_thread = state.info.session.clone();
    agents.close(&id, false);
    agents.close(&from, false);
    agents.stop_all();
    eprintln!("claude session: {claude_session}，codex thread: {codex_thread}（要自己清）");
}
