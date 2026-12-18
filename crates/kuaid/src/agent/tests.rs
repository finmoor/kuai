//! 会话本身的测试。`真程序_*` 要本机装着、登录了那家程序，默认不跑：
//! `cargo test -p kuaid 真程序_claude -- --ignored --nocapture`（工作目录在 `target/tmp/agent-live/`，
//! 程序那边留下的会话记录要自己清）。

use super::*;
use crate::sync::LockExt as _;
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
            sink.locked().push(line);
        }
    });
    (out, move || got.locked().clone())
}

fn quiet_session() -> Arc<Session> {
    Session::build(
        "a1".into(),
        Program::CLAUDE,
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

#[test]
fn 干活和等你确认的对话会话挡住睡眠() {
    let agents = Agents::new(None);
    let session = quiet_session();
    lock(&agents.0.sessions).insert("a1".into(), session.clone());
    let set = |status| lock(&session.core).state.info.status = status;
    set(Status::Running);
    assert_eq!(agents.working(), 0, "程序没在运行的不算");
    *lock(&session.driver) = Some(Arc::new(Parked));
    assert_eq!(agents.working(), 1);
    set(Status::Waiting);
    assert_eq!(agents.working(), 1, "等你确认时睡了，手机上就批不了");
    set(Status::Idle);
    assert_eq!(agents.working(), 0);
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
        matches!(&last.body, Body::Notice { text, warn: false } if text == "已休眠 · 闲置 30 分钟"),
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

#[test]
fn 马上休眠_开着也休眠_在干活等确认没说过话的回原因() {
    let agents = Agents::new(None);
    let driver = Arc::new(Counted::default());
    let session = idle_session(&agents, driver.clone());
    let edit = |change: &dyn Fn(&mut Core)| change(&mut lock(&session.core));
    let why = |text: &str| Ok(Err(text.to_string()));
    edit(&|core| core.base = Status::Running);
    assert_eq!(
        agents.sleep_now("a1").map_err(|_| ()),
        why("AI 正在工作，无法休眠。")
    );
    edit(&|core| core.base = Status::Idle);
    edit(&|core| core.state.items.clear());
    assert_eq!(
        agents.sleep_now("a1").map_err(|_| ()),
        why("对话尚未开始，无法休眠。")
    );
    assert_eq!(driver.0.load(Ordering::SeqCst), 0);
    let user = Body::User {
        text: "hi".into(),
        images: Vec::new(),
    };
    let sink = session.sink();
    sink.item(sink.new_item("u2", ItemStatus::Done, user));
    // 开着、刚说过话：照样休眠
    let (out, _inbox) = crate::term::tests::mailbox();
    agents.watch(1, 7, "a1", &out).unwrap();
    assert_eq!(agents.sleep_now("a1").map_err(|_| ()), Ok(Ok(())));
    assert_eq!(driver.0.load(Ordering::SeqCst), 1, "程序结束了");
    let core = lock(&session.core);
    assert!(core.state.info.slept);
    let last = core.state.items.last().unwrap();
    assert!(
        matches!(&last.body, Body::Notice { text, .. } if text == "已休眠"),
        "{last:?}"
    );
    drop(core);
    assert_eq!(
        agents.sleep_now("a1").map_err(|_| ()),
        Ok(Ok(())),
        "已经休眠了"
    );
    assert!(agents.sleep_now("nope").is_err(), "没有这个会话");
}

/// 记下交给它的话的驱动。
#[derive(Default)]
struct Recorder(Mutex<Vec<String>>);

impl Driver for Recorder {
    fn send(&self, message: &Message, _: Delivery) -> Result<()> {
        self.0.locked().push(message.text.clone());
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
        Program::CODEX,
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
            Body::Notice { text, .. } if text == "已从 Claude 转交 · 2 条消息"
        ));
        assert_eq!(core.state.info.title, "修合计");
        assert_eq!(core.last_work, None, "转交不算干活");
    }

    // 第一句话垫上原来的对话，显示的只有这句；第二句不再垫
    let recorder = Arc::new(Recorder::default());
    *lock(&new.driver) = Some(recorder.clone());
    new.deliver("接着做".into(), Vec::new()).unwrap();
    {
        let sent = recorder.0.locked();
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
    assert_eq!(recorder.0.locked()[1], "再来");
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

/// 对话里这句话那一条。
fn said(state: &State, text: &str) -> Option<Item> {
    (state.items.iter())
        .find(|item| matches!(&item.body, Body::User { text: said, .. } if said == text))
        .cloned()
}

#[test]
fn 排在程序那边的话_程序退出后留成未送达() {
    let session = quiet_session();
    *lock(&session.driver) = Some(Arc::new(Parked));
    // 干着活、不能插话：这句排队
    lock(&session.core).base = Status::Running;
    session.send("下一句".into(), Vec::new()).unwrap();
    {
        let core = lock(&session.core);
        assert_eq!(core.state.info.queued.len(), 1);
        assert_eq!(core.unsent.len(), 1, "排着的跟着 meta.json 存");
        assert!(said(&core.state, "下一句").is_none());
    }
    session.sink().exited(None);
    let core = lock(&session.core);
    assert!(core.state.info.queued.is_empty());
    assert!(core.unsent.is_empty());
    let item = said(&core.state, "下一句").expect("留在对话里");
    assert_eq!(item.status, ItemStatus::Failed, "标「未送达」");
}

/// 交话就报错的驱动。
struct Refusing;

impl Driver for Refusing {
    fn send(&self, _: &Message, _: Delivery) -> Result<()> {
        bail!("管道断了")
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
fn 交给程序时出错_这句话标未送达_插话不结束这一轮() {
    let session = quiet_session();
    *lock(&session.driver) = Some(Arc::new(Refusing));
    assert!(session.send("第一句".into(), Vec::new()).is_err());
    {
        let core = lock(&session.core);
        assert_eq!(
            said(&core.state, "第一句").unwrap().status,
            ItemStatus::Failed
        );
        assert_eq!(core.state.info.turn, None, "新开的这一轮算失败");
    }
    // 干着活时插话被拒：这句标未送达，在干的这一轮照旧
    {
        let mut core = lock(&session.core);
        core.base = Status::Running;
        core.state.caps.steer = true;
        let mut info = core.state.info.clone();
        info.turn = Some(now_ms());
        session.apply(&mut core, vec![Event::Info(Box::new(info))]);
    }
    assert!(session.send("插一句".into(), Vec::new()).is_err());
    let core = lock(&session.core);
    assert_eq!(
        said(&core.state, "插一句").unwrap().status,
        ItemStatus::Failed
    );
    assert!(core.state.info.turn.is_some(), "这一轮还在干");
}

#[test]
fn 常驻进程重启后_没交出去的话留成未送达() {
    let root = std::env::temp_dir().join(format!("kuai-agents-unsent-{}", now_ms()));
    let agents = Agents::new(Some(root.clone()));
    let cwd = root.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let session = agents
        .create(&Open {
            agent: Program::CODEX,
            key: "k#1".into(),
            cwd: cwd.to_string_lossy().into(),
            ..Default::default()
        })
        .unwrap();
    lock(&agents.0.sessions).insert(session.id.clone(), session.clone());
    *lock(&session.driver) = Some(Arc::new(Parked));
    lock(&session.core).base = Status::Running;
    session.send("排着的".into(), Vec::new()).unwrap();
    let id = session.id.clone();
    // 常驻进程直接没了（不经 `stop_all`）：排着的那句只在 meta.json 里
    drop(session);
    drop(agents);
    let again = Agents::new(Some(root.clone()));
    {
        let loaded = again.get(&id).expect("读回来");
        let core = lock(&loaded.core);
        assert_eq!(
            said(&core.state, "排着的").expect("留在对话里").status,
            ItemStatus::Failed
        );
        assert!(core.state.info.queued.is_empty());
    }
    // 记进了 items.jsonl、meta.json 不再留着：再读一次只有一条
    let third = Agents::new(Some(root.clone()));
    let session = third.get(&id).unwrap();
    let core = lock(&session.core);
    let count = (core.state.items.iter())
        .filter(|item| matches!(&item.body, Body::User { text, .. } if text == "排着的"))
        .count();
    assert_eq!(count, 1);
    let meta: Meta =
        serde_json::from_slice(&std::fs::read(root.join(&id).join("meta.json")).unwrap()).unwrap();
    assert!(meta.unsent.is_empty());
    drop(core);
    let _ = std::fs::remove_dir_all(&root);
}

/// 存在 `root` 里、说过一句话的会话。`busy` 的正在干活：一轮开着，一条回复还在写。
fn saved_session(agents: &Agents, root: &Path, busy: bool) -> Arc<Session> {
    let cwd = root.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let session = agents
        .create(&Open {
            agent: Program::CODEX,
            key: format!("k#{busy}"),
            cwd: cwd.to_string_lossy().into(),
            ..Default::default()
        })
        .unwrap();
    lock(&agents.0.sessions).insert(session.id.clone(), session.clone());
    let sink = session.sink();
    let user = Body::User {
        text: "hi".into(),
        images: Vec::new(),
    };
    sink.item(sink.new_item("u1", ItemStatus::Done, user));
    sink.info(|info| info.session = "thread-1".into());
    if busy {
        {
            let mut core = lock(&session.core);
            core.base = Status::Running;
            let mut info = core.state.info.clone();
            info.turn = Some(now_ms());
            session.apply(&mut core, vec![Event::Info(Box::new(info))]);
        }
        let text = Body::Assistant {
            text: "在改".into(),
        };
        sink.item(sink.new_item("m1", ItemStatus::Running, text));
    } else {
        sink.status(Status::Idle);
    }
    session
}

/// 等到替用户说了「继续」。
fn wait_continue(session: &Arc<Session>) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while said(&lock(&session.core).state, tr("继续")).is_none() {
        assert!(Instant::now() < deadline, "没有自动继续");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// 2.13.0 升级时干到一半的对话：旧程序没结束（结束的线程没跑完就退出了），新程序又起一个，两个
/// 一起干同一件事。
#[test]
fn 升级打断干到一半的会话_这一轮按停下收尾_新程序读回来自动继续() {
    let root = std::env::temp_dir().join(format!("kuai-agents-upgrade-{}", now_ms()));
    let agents = Agents::new(Some(root.clone()));
    let busy = saved_session(&agents, &root, true);
    let idle = saved_session(&agents, &root, false);
    let driver = Arc::new(Counted::default());
    *lock(&busy.driver) = Some(driver.clone());
    let sink = busy.sink();

    agents.stop_for_upgrade();
    assert_eq!(driver.0.load(Ordering::SeqCst), 1, "程序结束了");
    // 程序结束前又吐的：不再记
    let late = Body::Assistant {
        text: "迟到的".into(),
    };
    sink.item(sink.new_item("m2", ItemStatus::Done, late));
    let meta = |id: &str| -> Meta {
        serde_json::from_slice(&std::fs::read(root.join(id).join("meta.json")).unwrap()).unwrap()
    };
    let at = meta(&busy.id).resume.expect("记下马上自动继续");
    assert!(at <= now_ms() / 1000);
    assert_eq!(meta(&idle.id).resume, None, "闲着的不动");

    // 新程序读回来（同 `Agents::new`，程序换成什么也不做的）
    let loaded = Session::load(meta(&busy.id), root.join(&busy.id));
    {
        let core = lock(&loaded.core);
        let items = &core.state.items;
        let reply = items.iter().find(|item| item.id == "m1").unwrap();
        assert_eq!(reply.status, ItemStatus::Stopped);
        assert!(items.iter().any(|item| matches!(
            item.body,
            Body::Turn {
                outcome: TurnEnd::Stopped,
                ..
            }
        )));
        assert!(items.iter().any(|item| matches!(
            &item.body,
            Body::Notice { text, .. } if text == tr("常驻进程已更新，这一轮已中断")
        )));
        assert!(items.iter().all(|item| item.id != "m2"));
        assert_eq!(core.state.info.status, Status::Stopped);
        assert_eq!(core.state.info.resume, Some(at));
    }
    *lock(&loaded.driver) = Some(Arc::new(Parked));
    loaded.arm();
    wait_continue(&loaded);
    assert_eq!(lock(&loaded.core).state.info.resume, None);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn 升级没换成_打断的会话在原程序里接着() {
    let root = std::env::temp_dir().join(format!("kuai-agents-upgrade-failed-{}", now_ms()));
    let agents = Agents::new(Some(root.clone()));
    let busy = saved_session(&agents, &root, true);
    *lock(&busy.driver) = Some(Arc::new(Counted::default()));
    agents.stop_for_upgrade();
    assert!(lock(&busy.core).closed);
    // 程序起来的是什么也不做的
    *lock(&busy.driver) = Some(Arc::new(Parked));
    agents.upgrade_failed();
    assert!(!lock(&busy.core).closed);
    wait_continue(&busy);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn 记录写不进盘时提示一次_写得进了补上() {
    let root = std::env::temp_dir().join(format!("kuai-agents-unsaved-{}", now_ms()));
    // 目录还没建：先写不进去
    let dir = root.join("a1");
    let session = Session::build(
        "a1".into(),
        Program::CLAUDE,
        "claude".into(),
        "/w#1".into(),
        "/w".into(),
        0,
        Some(dir.clone()),
        State::default(),
        Meta::default(),
    );
    let sink = session.sink();
    let user = |id: &str, text: &str| {
        sink.new_item(
            id,
            ItemStatus::Done,
            Body::User {
                text: text.into(),
                images: Vec::new(),
            },
        )
    };
    sink.item(user("u1", "第一句"));
    sink.item(user("u2", "第二句"));
    {
        let core = lock(&session.core);
        let warned = (core.state.items.iter())
            .filter(|item| matches!(item.body, Body::Notice { warn: true, .. }))
            .count();
        assert_eq!(warned, 1, "只提示一次");
        assert_ne!(core.saved, session.meta(&core), "没写成不算存下");
    }
    std::fs::create_dir_all(&dir).unwrap();
    sink.item(user("u3", "第三句"));
    let log = std::fs::read_to_string(dir.join("items.jsonl")).unwrap();
    for text in ["第一句", "第二句", "第三句"] {
        assert!(log.contains(text), "补写了 {text}");
    }
    assert!(dir.join("meta.json").is_file());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn 新建对话附的图坏了_当场报错不建会话() {
    let agents = Agents::new(None);
    let opened = agents.open(
        Open {
            agent: Program::CLAUDE,
            cwd: ".".into(),
            text: "看这张图".into(),
            images: vec![NewImage {
                mime: "image/bmp".into(),
                data: fr_core::b64::encode(b"BM"),
                name: String::new(),
            }],
            ..Default::default()
        },
        None,
    );
    assert!(opened.is_err(), "客户端收到错误，把这句话放回输入框");
    assert!(agents.list().is_empty());
}

#[test]
fn 新建对话存不了图_第一句话留在对话里() {
    let root = std::env::temp_dir().join(format!("kuai-agents-first-{}", now_ms()));
    std::fs::create_dir_all(&root).unwrap();
    // 会话目录的上一级是个文件：图存不进去
    let blocker = root.join("blocker");
    std::fs::write(&blocker, b"x").unwrap();
    let session = Session::build(
        "a1".into(),
        Program::CLAUDE,
        "claude".into(),
        "/w#1".into(),
        "/w".into(),
        0,
        Some(blocker.join("a1")),
        State::default(),
        Meta::default(),
    );
    let image = NewImage {
        mime: "image/png".into(),
        data: fr_core::b64::encode(b"\x89PNG"),
        name: "a.png".into(),
    };
    assert!(
        session
            .first_message("看这张图".into(), vec![image])
            .is_err()
    );
    let core = lock(&session.core);
    let item = said(&core.state, "看这张图").expect("留在对话里");
    assert_eq!(item.status, ItemStatus::Failed);
    assert_eq!(core.state.info.status, Status::Failed);
    assert!(!core.state.info.error.is_empty(), "写着原因");
    // 对话里也写着（写在没送达的那句后面）
    assert!(
        matches!(&core.state.items.last().unwrap().body, Body::Error { text, .. } if *text == core.state.info.error),
        "{:?}",
        core.state.items
    );
    assert_eq!(core.state.info.title, "看这张图");
    drop(core);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn 同时新建的对话编号各不相同() {
    let root = std::env::temp_dir().join(format!("kuai-agents-ids-{}", now_ms()));
    let agents = Agents::new(Some(root.clone()));
    let cwd = root.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let open = Open {
        agent: Program::CLAUDE,
        key: "k#1".into(),
        cwd: cwd.to_string_lossy().into(),
        ..Default::default()
    };
    let made: Vec<_> = (0..8)
        .map(|_| {
            let (agents, open) = (agents.clone(), open.clone());
            std::thread::spawn(move || agents.create(&open).unwrap().id.clone())
        })
        .collect();
    let ids: std::collections::HashSet<String> =
        made.into_iter().map(|made| made.join().unwrap()).collect();
    assert_eq!(ids.len(), 8);
    for id in &ids {
        assert!(fr_core::agent::is_agent_id(id));
        assert!(root.join(id).is_dir());
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// 回答只认选项的驱动（Codex、Antigravity 那样）：记下交给它的话。
#[derive(Default)]
struct OptionsOnly(Mutex<Vec<String>>);

impl Driver for OptionsOnly {
    fn send(&self, message: &Message, _: Delivery) -> Result<()> {
        lock(&self.0).push(message.text.clone());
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
    fn notes(&self) -> bool {
        false
    }
}

#[test]
fn 列表里带上等着回答的_问的那条命令不带输出() {
    let session = quiet_session();
    {
        let mut core = lock(&session.core);
        core.state.items.push(fr_core::agent::Item {
            id: "c1".into(),
            body: fr_core::agent::Body::Command {
                command: "git push".into(),
                cwd: String::new(),
                detail: String::new(),
                output: "x".repeat(5000),
                exit: None,
                background: false,
            },
            ..Default::default()
        });
        core.state.asks.push(Ask {
            id: "q1".into(),
            item: "c1".into(),
            kind: AskKind::Approve {
                title: String::new(),
                detail: String::new(),
                choices: Vec::new(),
                custom: false,
            },
        });
    }
    let ask = session
        .list_info()
        .agent
        .unwrap()
        .ask
        .expect("带上等着回答的");
    assert_eq!(ask.ask.id, "q1");
    let Some(fr_core::agent::Body::Command {
        command, output, ..
    }) = ask.item.map(|item| item.body)
    else {
        panic!("带上问的那条命令");
    };
    assert_eq!((command.as_str(), output.as_str()), ("git push", ""));
    lock(&session.core).state.asks.clear();
    assert!(
        session.list_info().agent.unwrap().ask.is_none(),
        "答了就没有"
    );
}

/// 弹一张批准卡。
fn ask_approve(session: &Arc<Session>, id: &str) {
    session.sink().ask(Ask {
        id: id.into(),
        item: String::new(),
        kind: AskKind::Approve {
            title: "运行命令".into(),
            detail: String::new(),
            choices: vec![fr_core::agent::Choice {
                id: "deny".into(),
                kind: ChoiceKind::Deny,
                label: String::new(),
            }],
            custom: false,
        },
    });
}

#[test]
fn 程序收不了拒绝原因时_原因当下一句话交给它() {
    let agents = Agents::new(None);
    let session = quiet_session();
    lock(&agents.0.sessions).insert("a1".into(), session.clone());
    let driver = Arc::new(OptionsOnly::default());
    *lock(&session.driver) = Some(driver.clone() as Arc<dyn Driver>);
    ask_approve(&session, "q1");
    let answer = |ask: &str, message: &str| Answer {
        id: "a1".into(),
        ask: ask.into(),
        choice: "deny".into(),
        message: message.into(),
        answers: Vec::new(),
    };
    agents.answer(answer("q1", " 换个办法 ")).unwrap();
    assert_eq!(*lock(&driver.0), vec!["换个办法".to_string()]);
    {
        let core = lock(&session.core);
        assert!(core.state.asks.is_empty());
        assert!(said(&core.state, "换个办法").is_some(), "对话里看得见");
    }
    // 没附话的照旧只回选项
    ask_approve(&session, "q2");
    agents.answer(answer("q2", "")).unwrap();
    assert_eq!(lock(&driver.0).len(), 1);
}

#[test]
fn 存下的会话重启后读回来() {
    let root = std::env::temp_dir().join(format!("kuai-agents-{}", now_ms()));
    let agents = Agents::new(Some(root.clone()));
    let cwd = root.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let session = agents
        .create(&Open {
            agent: Program::CODEX,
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
    assert_eq!(archived.agent, Some(Program::CODEX));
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

#[test]
fn 归档条目存不成时会话照旧在线_存成了才结束() {
    let root = std::env::temp_dir().join(format!("kuai-agents-archive-{}", now_ms()));
    let agents = Agents::new(Some(root.clone()));
    let cwd = root.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let session = agents
        .create(&Open {
            agent: Program::CODEX,
            key: "k#1".into(),
            cwd: cwd.to_string_lossy().into(),
            ..Default::default()
        })
        .unwrap();
    let id = session.id.clone();
    lock(&agents.0.sessions).insert(id.clone(), session.clone());
    let sink = session.sink();
    let user = Body::User {
        text: "hi".into(),
        images: Vec::new(),
    };
    sink.item(sink.new_item("u1", ItemStatus::Done, user));
    let driver = Arc::new(Counted::default());
    *lock(&session.driver) = Some(driver.clone());

    let err = agents
        .archive(&id, |_| Err(anyhow::anyhow!("磁盘已满")))
        .unwrap_err();
    assert!(format!("{err:#}").contains("磁盘已满"));
    assert!(agents.get(&id).is_some(), "会话照旧在线");
    assert_eq!(driver.0.load(Ordering::SeqCst), 0, "程序没被结束");
    assert!(!lock(&session.core).closed);
    assert!(
        Agents::new(Some(root.clone())).get(&id).is_some(),
        "没标已归档：重启后照样列出"
    );

    let saved = agents.archive(&id, Ok).unwrap().expect("说过话的存下");
    assert_eq!(saved.term, id);
    assert!(agents.get(&id).is_none(), "存成了才移出在线列表");
    assert_eq!(driver.0.load(Ordering::SeqCst), 1, "存成了才结束程序");
    assert!(Agents::new(Some(root.clone())).get(&id).is_none());
    assert!(root.join(&id).join("items.jsonl").is_file(), "对话记录留着");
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
            agent: Program::CLAUDE,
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
        Program::CLAUDE,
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
                agent: Program::CLAUDE,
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
                agent: Program::CODEX,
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
    // 程序运行的命令带着会话编号（服务几个会话共用，按线程设）
    let echo = match cfg!(windows) {
        true => "echo KT=$env:KUAI_TERM",
        false => "echo KT=$KUAI_TERM",
    };
    agents
        .send(fr_core::agent::Send {
            id: id.clone(),
            text: format!("Run exactly this shell command and reply with its output: {echo}"),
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
                >= 3
                && state.info.status == Status::Idle
        },
        &agents,
    );
    print_items(&state);
    let printed = (state.items.iter()).any(|item| {
        matches!(&item.body, Body::Command { output, .. } if output.contains(&format!("KT={id}")))
    });
    assert!(printed, "命令里没有 KUAI_TERM={id}");
    let thread = state.info.session.clone();
    agents.close(&id, false);
    super::codex::delete_thread("codex", &thread).expect("删掉测试会话");
    agents.stop_all();
    eprintln!("codex thread: {thread}（已删）");
}

/// 真的 Codex：后台跑着命令的会话不休眠；结束会话时它的后台命令跟着结束，服务留着。
#[test]
#[ignore]
fn 真程序_codex_后台命令() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/tmp/agent-live")
        .join(now_ms().to_string());
    let cwd = root.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let agents = Agents::new(Some(root.join("agents")));
    let sleep = match cfg!(windows) {
        true => "Start-Sleep -Seconds 600",
        false => "sleep 600",
    };
    let id = agents
        .open(
            Open {
                agent: Program::CODEX,
                key: "live#3".into(),
                cwd: cwd.to_string_lossy().into(),
                effort: "low".into(),
                mode: "full".into(),
                text: format!(
                    "Run this exact shell command directly with your shell tool (do not use \
                     Start-Process, Start-Job, nohup or any other way to detach it): {sleep}\n\
                     Use a short yield time so the tool returns while it is still running, leave \
                     it running, and then reply with just: started"
                ),
                ..Default::default()
            },
            None,
        )
        .unwrap();
    let session = agents.get(&id).unwrap();
    let state = wait_for(
        &session,
        240,
        |_| None,
        |state| {
            (state.items.iter()).any(|item| matches!(item.body, Body::Turn { .. }))
                && state.info.status == Status::Idle
        },
        &agents,
    );
    print_items(&state);
    let thread = state.info.session.clone();
    let (pid, _) = super::codex::server_state("codex").expect("服务在运行");
    let running = || crate::term::commands_running(&crate::term::Procs::take(), pid);
    assert!(running(), "模型没把命令留在后台，这次测不了");
    assert_eq!(
        agents.sleep_idle(Duration::ZERO, 30, &|_, _| false),
        0,
        "后台有命令，不休眠"
    );
    agents.close(&id, false);
    let deadline = Instant::now() + Duration::from_secs(15);
    while running() {
        assert!(Instant::now() < deadline, "结束会话后后台命令还在");
        std::thread::sleep(Duration::from_millis(200));
    }
    let (still, _) = super::codex::server_state("codex").expect("服务留着");
    assert_eq!(still, pid);
    super::codex::delete_thread("codex", &thread).expect("删掉测试会话");
    agents.stop_all();
    eprintln!("codex thread: {thread}（已删）");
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
            agent: Program::OPENCODE,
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
                agent: Program::OPENCODE,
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
    // 通用的 ACP 程序（`acp`）：命令在 FR_LIVE_COMMAND 里（`qwen --acp`）
    let agent = (std::env::var("FR_LIVE_AGENT").ok())
        .and_then(|id| Program::by_id(&id))
        .unwrap_or(Program::CLAUDE);
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/tmp/agent-live")
        .join(now_ms().to_string());
    let cwd = root.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let agents = Agents::new(Some(root.join("agents")));
    let (model, effort) = match agent.id {
        "claude" => ("haiku", ""),
        "codex" => ("", "low"),
        "opencode" => ("openai/gpt-6.2-sol", "low"),
        "agy" => ("gemini-4-hydrogen", "low"),
        _ => ("", ""),
    };
    let opened = Instant::now();
    let id = agents
        .open(
            Open {
                agent,
                command: std::env::var("FR_LIVE_COMMAND").unwrap_or_default(),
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
    eprintln!("第一轮（含启动程序）做完用了 {:?}", opened.elapsed());
    print_items(&state);
    let pid = lock(&session.driver).as_ref().and_then(|d| d.process());
    eprintln!("process: {pid:?}");
    assert_eq!(
        agents.sleep_idle(Duration::ZERO, 30, &|_, _| false),
        1,
        "休眠"
    );
    // 几个会话共用的服务（Codex、OpenCode）休眠后还在
    if let Some((server, false)) = pid {
        let procs = crate::term::Procs::take();
        assert!(
            crate::term::tree_memory(&procs, server).is_some(),
            "休眠后服务还在"
        );
    }
    let state = lock(&session.core).state.clone();
    assert!(state.info.slept);
    assert_eq!(state.info.status, Status::Stopped);
    let notice = state.items.last().unwrap();
    eprintln!("notice: {:?}", notice.body);
    let woken = Instant::now();
    agents
        .send(fr_core::agent::Send {
            id: id.clone(),
            text: "What word did I ask you to remember? Reply with just the word.".into(),
            ..Default::default()
        })
        .unwrap();
    eprintln!("休眠后交出这句话用了 {:?}", woken.elapsed());
    let state = wait_for(&session, 180, |_| None, |s| turns(s, 2), &agents);
    eprintln!("休眠后这一轮做完用了 {:?}", woken.elapsed());
    print_items(&state);
    let after = lock(&session.driver).as_ref().and_then(|d| d.process());
    if let Some((server, false)) = pid {
        assert_eq!(after.map(|(pid, _)| pid), Some(server), "接着用原来的服务");
    }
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
    let note = if agent == Program::OPENCODE {
        super::opencode::delete_session("opencode", &program_session).expect("删掉测试会话");
        "已删"
    } else if agent == Program::CODEX {
        super::codex::delete_thread("codex", &program_session).expect("删掉测试会话");
        "已删"
    } else {
        "要自己清"
    };
    agents.stop_all();
    eprintln!("{} session: {program_session}（{note}）", agent.bin());
}

/// 真程序：新建会话页问一个 ACP 程序的模型和模式（命令在 `FR_LIVE_COMMAND` 里，如 `qwen --acp`），
/// 打出来看；要登录的打出 kuaid 给的提示。
/// `FR_LIVE_COMMAND="opencode acp" cargo test -p kuaid --bin kuaid 真程序_acp_列模型 -- --ignored --nocapture`
#[test]
#[ignore]
fn 真程序_acp_列模型() {
    let command = std::env::var("FR_LIVE_COMMAND").expect("FR_LIVE_COMMAND");
    let agents = Agents::new(None);
    let ask = fr_core::agent::CapsAsk {
        agent: Program::ACP,
        command,
        refresh: true,
    };
    match agents.caps(&ask) {
        Ok(caps) => {
            let models: Vec<String> = (caps.models.iter())
                .map(|model| {
                    format!(
                        "{}{:?}{}",
                        model.id,
                        model.efforts,
                        if model.default { "*" } else { "" }
                    )
                })
                .collect();
            let modes: Vec<String> = (caps.modes.iter())
                .map(|mode| format!("{}{}", mode.id, if mode.default { "*" } else { "" }))
                .collect();
            // 头几个，加上现在用的和标了思考深度的（深度只标给现在的模型，程序列了很多模型时不在头几个里）
            let shown: Vec<String> = (models.iter().enumerate())
                .filter(|(i, model)| *i < 8 || model.ends_with('*') || !model.contains("[]"))
                .map(|(_, model)| model.clone())
                .collect();
            eprintln!("模型 {}：{}", models.len(), shown.join(", "));
            eprintln!("模式：{}", modes.join(", "));
        }
        Err(err) => eprintln!("读不到：{err:#}"),
    }
}

/// 真程序：ACP 程序要跑命令，问批准，批准后跑完。命令在 `FR_LIVE_COMMAND` 里；模型要会在话里有
/// `RUNTOOL` 时调 shell 工具（测的时候接一个这样的假模型服务）。
#[test]
#[ignore]
fn 真程序_acp_工具要批准() {
    let command = std::env::var("FR_LIVE_COMMAND").expect("FR_LIVE_COMMAND");
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/tmp/agent-live")
        .join(now_ms().to_string());
    let cwd = root.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let agents = Agents::new(Some(root.join("agents")));
    let id = agents
        .open(
            Open {
                agent: Program::ACP,
                command,
                key: "live#9".into(),
                cwd: cwd.to_string_lossy().into(),
                mode: "supervised".into(),
                text: "RUNTOOL please".into(),
                ..Default::default()
            },
            None,
        )
        .unwrap();
    let session = agents.get(&id).unwrap();
    let mut asked = Vec::new();
    let state = wait_for(
        &session,
        120,
        |ask| {
            asked.push(ask.clone());
            let AskKind::Approve { choices, .. } = &ask.kind else {
                return None;
            };
            let allow = choices
                .iter()
                .find(|choice| choice.kind == ChoiceKind::Allow)?;
            Some(Answer {
                id: id.clone(),
                ask: ask.id.clone(),
                choice: allow.id.clone(),
                ..Default::default()
            })
        },
        |state| {
            state.info.status == Status::Idle
                && state
                    .items
                    .iter()
                    .any(|item| matches!(item.body, Body::Turn { .. }))
        },
        &agents,
    );
    print_items(&state);
    eprintln!("asked: {asked:?}");
    assert!(!asked.is_empty(), "没问批准");
    let reply = (state.items.iter().rev())
        .find_map(|item| match &item.body {
            Body::Assistant { text } => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_default();
    assert!(reply.contains("kuai-tool-ok"), "{reply}");
    agents.stop_all();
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
                agent: Program::CLAUDE,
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
                agent: Program::CODEX,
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

#[test]
fn 说的话回编号_排队交出去以后还是这个编号() {
    let session = quiet_session();
    *lock(&session.driver) = Some(Arc::new(Parked));
    let agents = Agents::new(None);
    lock(&agents.0.sessions).insert("a1".into(), session.clone());
    let sink = session.sink();
    sink.status(Status::Idle);
    let send = |text: &str| {
        let send = fr_core::agent::Send {
            id: "a1".into(),
            text: text.into(),
            ..Default::default()
        };
        agents.send(send).unwrap()
    };
    let item_of = |id: &str| {
        let core = lock(&session.core);
        core.state.items.iter().find(|item| item.id == id).cloned()
    };
    // 闲着：直接交给程序，成为新一轮的第一句
    let first = send("一");
    let item = item_of(&first).expect("说的话在对话里");
    assert!(matches!(&item.body, Body::User { text, .. } if text == "一"));
    // 正在干（Claude 不插话）：排着，编号在排队的里
    let second = send("二");
    assert_ne!(first, second);
    assert!(item_of(&second).is_none());
    let queued = lock(&session.core).state.info.queued.clone();
    assert!(queued.iter().any(|queued| queued.id == second));
    // 程序接过去了：成为下一轮的第一句，编号不变
    sink.end_turn(TurnEnd::Done);
    sink.delivered(&second);
    let item = item_of(&second).expect("交出去以后在对话里");
    assert!(matches!(&item.body, Body::User { text, .. } if text == "二"));
    assert_eq!(item.turn, item_of(&first).unwrap().turn + 1);
}

#[test]
fn 到点自动继续_他先说了话或取消了就不替他说() {
    let session = quiet_session();
    *lock(&session.driver) = Some(Arc::new(Parked));
    let plan = |at: u64| {
        let mut core = lock(&session.core);
        core.base = Status::Idle;
        let mut info = core.state.info.clone();
        info.resume = Some(at);
        session.apply(&mut core, vec![Event::Info(Box::new(info))]);
    };
    let count = |text: &str| {
        (lock(&session.core).state.items.iter())
            .filter(|item| matches!(&item.body, Body::User { text: said, .. } if said == text))
            .count()
    };
    // 他先自己说了话：计划跟着清掉，到点不再说
    plan(5);
    session.send("我自己来".into(), Vec::new()).unwrap();
    session.send_as("继续".into(), Vec::new(), Some(5)).unwrap();
    assert_eq!(count("继续"), 0);
    // 取消了计划
    plan(6);
    session.sink().info(|info| info.resume = None);
    session.send_as("继续".into(), Vec::new(), Some(6)).unwrap();
    assert_eq!(count("继续"), 0);
    // 计划还在：说一次，记下时清掉计划；同一次计划再来不再说
    plan(7);
    session.send_as("继续".into(), Vec::new(), Some(7)).unwrap();
    assert_eq!(count("继续"), 1);
    assert_eq!(lock(&session.core).state.info.resume, None);
    lock(&session.core).base = Status::Idle;
    session.send_as("继续".into(), Vec::new(), Some(7)).unwrap();
    assert_eq!(count("继续"), 1);
}

/// 留在驱动这边、这一轮完了才发的驱动（Antigravity 那样）：记着排着的。
#[derive(Default)]
struct Queues(Mutex<Vec<String>>);

impl Driver for Queues {
    fn send(&self, message: &Message, how: Delivery) -> Result<()> {
        if how == Delivery::Queue {
            lock(&self.0).push(message.id.clone());
        }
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
    fn queues(&self) -> bool {
        true
    }
    fn unqueue(&self, id: &str) -> bool {
        let mut queue = lock(&self.0);
        let before = queue.len();
        queue.retain(|queued| queued != id);
        queue.len() != before
    }
}

#[test]
fn 排着没发的话能撤回_交给程序的撤回不了() {
    let session = quiet_session();
    let driver = Arc::new(Queues::default());
    *lock(&session.driver) = Some(driver.clone() as Arc<dyn Driver>);
    lock(&session.core).base = Status::Running;
    session.send("先别发".into(), Vec::new()).unwrap();
    let queued = lock(&session.core).state.info.queued[0].clone();
    assert!(!queued.sent, "留在驱动这边，能撤回");
    let (text, images) = session.unqueue(&queued.id).unwrap();
    assert_eq!((text.as_str(), images.len()), ("先别发", 0));
    {
        let core = lock(&session.core);
        assert!(core.state.info.queued.is_empty());
        assert!(core.unsent.is_empty());
    }
    assert!(lock(&driver.0).is_empty());
    // 收下就交给程序的（Claude 那样）
    *lock(&session.driver) = Some(Arc::new(Parked));
    session.send("已经交了".into(), Vec::new()).unwrap();
    let queued = lock(&session.core).state.info.queued[0].clone();
    assert!(queued.sent);
    assert!(session.unqueue(&queued.id).is_err());
    assert_eq!(lock(&session.core).state.info.queued.len(), 1);
}

// ---------- 对话可靠性：恢复长对话前问压缩、强制结束、停止未生效、未响应、重试 ----------

/// 记下交给它的话、叫它压缩了几次的驱动。
#[derive(Default)]
struct Compacting {
    said: Mutex<Vec<String>>,
    compacted: AtomicU64,
    killed: AtomicU64,
}

impl Driver for Compacting {
    fn send(&self, message: &Message, _: Delivery) -> Result<()> {
        self.said.locked().push(message.text.clone());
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
        self.killed.fetch_add(1, Ordering::SeqCst);
    }
    fn compact(&self) -> Result<()> {
        self.compacted.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

/// 闲置了两小时、上下文 300k 的 Codex 会话，设置是每次询问。
fn long_idle(agents: &Agents, driver: Arc<dyn Driver>) -> Arc<Session> {
    let session = Session::build(
        "a1".into(),
        Program::CODEX,
        "codex".into(),
        "/w#1".into(),
        "/w".into(),
        0,
        None,
        State::default(),
        Meta::default(),
    );
    let sink = session.sink();
    let mut old = sink.new_item(
        "u1",
        ItemStatus::Done,
        Body::User {
            text: "hi".into(),
            images: Vec::new(),
        },
    );
    old.at = now_ms() - 2 * 3600 * 1000;
    old.end = Some(old.at);
    sink.item(old);
    sink.info(|info| {
        info.context = Some(fr_core::agent::Context {
            used: 300_000,
            max: 1_000_000,
        })
    });
    sink.status(Status::Idle);
    lock(&session.core).prefs = Prefs::default().with(Some(Idle::Ask), None);
    *lock(&session.driver) = Some(driver);
    lock(&agents.0.sessions).insert("a1".into(), session.clone());
    session
}

fn wait_said(driver: &Compacting, text: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !driver.said.locked().iter().any(|said| said == text) {
        assert!(Instant::now() < deadline, "没交给程序：{text}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn 恢复闲置的长对话前问要不要压缩_答了再交() {
    // 保留全部：直接交
    let agents = Agents::new(None);
    let driver = Arc::new(Compacting::default());
    let session = long_idle(&agents, driver.clone());
    session.send("接着".into(), Vec::new()).unwrap();
    let state = lock(&session.core).state.clone();
    let ask = state.asks.first().expect("问了").clone();
    assert!(matches!(
        ask.kind,
        AskKind::Compact {
            idle: 120..,
            tokens: 300_000
        }
    ));
    assert_eq!(state.info.queued.len(), 1, "这句话先排着");
    assert!(driver.said.locked().is_empty());
    agents
        .answer(Answer {
            id: "a1".into(),
            ask: ask.id.clone(),
            choice: fr_core::agent::KEEP.into(),
            ..Default::default()
        })
        .unwrap();
    wait_said(&driver, "接着");
    assert_eq!(driver.compacted.load(Ordering::SeqCst), 0);
    assert!(lock(&session.core).state.asks.is_empty());

    // 压缩后继续：先压，这一轮（压缩）结束后再交
    let agents = Agents::new(None);
    let driver = Arc::new(Compacting::default());
    let session = long_idle(&agents, driver.clone());
    session.send("接着".into(), Vec::new()).unwrap();
    let ask = lock(&session.core).state.asks[0].clone();
    agents
        .answer(Answer {
            id: "a1".into(),
            ask: ask.id,
            choice: fr_core::agent::COMPACT.into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(driver.compacted.load(Ordering::SeqCst), 1);
    assert!(driver.said.locked().is_empty(), "压完才交");
    let sink = session.sink();
    sink.begin_turn();
    sink.compacting(true);
    sink.compacting(false);
    sink.end_turn(TurnEnd::Done);
    wait_said(&driver, "接着");

    // 设置是压缩后继续：不问，直接压；保留全部的不问不压
    let agents = Agents::new(None);
    let driver = Arc::new(Compacting::default());
    let session = long_idle(&agents, driver.clone());
    lock(&session.core).prefs = Prefs::default().with(Some(Idle::Compact), None);
    session.send("接着".into(), Vec::new()).unwrap();
    assert!(lock(&session.core).state.asks.is_empty());
    assert_eq!(driver.compacted.load(Ordering::SeqCst), 1);
    let agents = Agents::new(None);
    let driver = Arc::new(Compacting::default());
    let session = long_idle(&agents, driver.clone());
    lock(&session.core).prefs = Prefs::default();
    session.send("接着".into(), Vec::new()).unwrap();
    assert_eq!(driver.said.locked().as_slice(), ["接着"]);
}

#[test]
fn 强制结束_这一轮按停下收尾_会话留着() {
    let agents = Agents::new(None);
    let driver = Arc::new(Compacting::default());
    let session = idle_session(&agents, driver.clone());
    session.send("做点事".into(), Vec::new()).unwrap();
    assert_eq!(lock(&session.core).base, Status::Running);
    agents.stop("a1").unwrap();
    assert!(lock(&session.core).state.info.stopping.is_some());
    agents.kill("a1").unwrap();
    let core = lock(&session.core);
    assert_eq!(core.base, Status::Stopped);
    assert_eq!(core.state.info.turn, None);
    assert_eq!(core.state.info.stopping, None);
    assert!(core.state.items.iter().any(|item| matches!(
        item.body,
        Body::Turn {
            outcome: TurnEnd::Stopped,
            ..
        }
    )));
    assert!(lock(&session.driver).is_none());
    assert_eq!(driver.killed.load(Ordering::SeqCst), 1);
}

#[test]
fn 停止没生效_未响应_都标出来() {
    let agents = Agents::new(None);
    let driver = Arc::new(Compacting::default());
    let session = idle_session(&agents, driver);
    session.send("做点事".into(), Vec::new()).unwrap();
    // 三分钟没有输出：未响应；有了输出就去掉
    lock(&session.core).last_output = Instant::now() - Duration::from_secs(181);
    agents.watch_stalls();
    assert!(lock(&session.core).state.info.silent.is_some());
    session.sink().alive();
    assert_eq!(lock(&session.core).state.info.silent, None);
    // 点了停止十秒没停下：停止未生效
    session.mark_stopping();
    {
        let mut core = lock(&session.core);
        let mut info = core.state.info.clone();
        info.stopping = Some(now_ms() - fr_core::agent::STOP_GRACE - 1);
        core.state.info = info;
    }
    agents.watch_stalls();
    assert!(lock(&session.core).state.info.stuck);
    session.sink().end_turn(TurnEnd::Stopped);
    let info = lock(&session.core).state.info.clone();
    assert!(!info.stuck && info.stopping.is_none());
}

#[test]
fn 重试_把出错那一轮说的话再发一遍() {
    let agents = Agents::new(None);
    let driver = Arc::new(Compacting::default());
    let session = idle_session(&agents, driver.clone());
    session.send("跑一下测试".into(), Vec::new()).unwrap();
    let sink = session.sink();
    let mut failed = sink.new_item(
        "e1",
        ItemStatus::Failed,
        Body::failure("API Error: 529", fr_core::agent::Fail::Overloaded),
    );
    failed.end = Some(failed.at);
    sink.item(failed);
    sink.end_turn(TurnEnd::Failed);
    agents.retry("a1", "e1").unwrap();
    assert_eq!(
        driver.said.locked().as_slice(),
        ["跑一下测试", "跑一下测试"]
    );
    assert!(agents.retry("a1", "nope").is_err());
}
