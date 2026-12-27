//! 整个插件的：启动、会话、列表、搜索、画面和记录对上。记录的写法照真的 pi。

use std::path::Path;

use fr_plugin::manifest::Group;
use fr_plugin::run::Output;
use serde_json::{Value, json};

use super::*;

pub fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("agent-pi-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // 照真实的路径：临时目录在有的电脑上写的是短文件名
    let dir = std::fs::canonicalize(dir).unwrap();
    PathBuf::from(dir.to_string_lossy().trim_start_matches(r"\\?\"))
}

pub fn ms(seconds: u64) -> u64 {
    1_767_225_600_000 + seconds * 1000
}

pub fn at(seconds: u64) -> String {
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    format!(
        "2026-01-01T{hours:02}:{minutes:02}:{:02}.000Z",
        seconds % 60
    )
}

/// `parent` 空着是头一条。
fn message(id: &str, parent: &str, seconds: u64, message: Value) -> Value {
    let parent = (!parent.is_empty()).then_some(parent);
    json!({ "type": "message", "id": id, "parentId": parent, "timestamp": at(seconds),
        "message": message })
}

pub fn user(id: &str, parent: &str, text: &str, seconds: u64) -> Value {
    let content = json!([{ "type": "text", "text": text }]);
    message(
        id,
        parent,
        seconds,
        json!({ "role": "user", "content": content }),
    )
}

pub fn assistant(id: &str, parent: &str, content: Value, stop: &str, seconds: u64) -> Value {
    let said = json!({ "role": "assistant", "content": content, "stopReason": stop,
        "usage": { "totalTokens": 1200 } });
    message(id, parent, seconds, said)
}

pub fn say(id: &str, parent: &str, text: &str, seconds: u64) -> Value {
    let content = json!([{ "type": "text", "text": text }]);
    assistant(id, parent, content, "stop", seconds)
}

pub fn failed(id: &str, parent: &str, error: &str, seconds: u64) -> Value {
    let said = json!({ "role": "assistant", "content": [], "stopReason": "error",
        "errorMessage": error });
    message(id, parent, seconds, said)
}

/// 程序去掉了 `target` 那条回答，要再来一次。
pub fn redo(id: &str, parent: &str, target: &str, seconds: u64) -> Value {
    json!({ "type": "context_edit", "id": id, "parentId": parent, "timestamp": at(seconds),
        "targetId": target, "replacement": null })
}

pub fn tool(id: &str, name: &str, args: Value) -> Value {
    json!({ "type": "toolCall", "id": id, "name": name, "arguments": args })
}

pub fn result(id: &str, parent: &str, call: &str, text: &str, error: bool, seconds: u64) -> Value {
    let content = json!([{ "type": "text", "text": text }]);
    let back = json!({ "role": "toolResult", "toolCallId": call, "content": content,
        "isError": error });
    message(id, parent, seconds, back)
}

pub fn append(file: &Path, entries: &[Value]) {
    use std::io::Write as _;
    let lines: String = entries.iter().map(|entry| format!("{entry}\n")).collect();
    let mut file = (std::fs::OpenOptions::new().create(true).append(true))
        .open(file)
        .unwrap();
    file.write_all(lines.as_bytes()).unwrap();
}

/// 写一份会话文件：`entries` 接在头后面。`created` 是毫秒。
pub fn write(dir: &Path, id: &str, cwd: &str, created: u64, entries: &[Value]) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let file = dir.join(format!("{created}_{id}.jsonl"));
    let _ = std::fs::remove_file(&file);
    // 毫秒的零头照写：比先后用
    let stamp = format!("{}.{:03}Z", stamp(created / 1000), created % 1000);
    let head = json!({ "type": "session", "version": 3, "id": id, "timestamp": stamp, "cwd": cwd });
    append(&file, &[head]);
    append(&file, entries);
    file
}

/// `2026-01-01T00:00:00` 这样。
fn stamp(seconds: u64) -> String {
    let (days, rest) = (seconds / 86400, seconds % 86400);
    // 儒略日的算法
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, (mp + 2) % 12 + 1);
    let year = yoe + era * 400 + u64::from(month <= 2);
    let (hour, minute) = (rest / 3600, rest / 60 % 60);
    format!(
        "{year}-{month:02}-{day:02}T{hour:02}:{minute:02}:{:02}",
        rest % 60
    )
}

/// 单独一份会话文件。
pub fn fresh(name: &str, entries: &[Value]) -> PathBuf {
    write(&temp(name), "s1", "/work/demo", ms(0), entries)
}

/// 人说的几句。
pub fn asked(items: &[Value]) -> Vec<&str> {
    let said = items.iter().filter(|item| item["kind"] == "user");
    said.map(|item| item["text"].as_str().unwrap()).collect()
}

fn touch(file: &Path, at: u64) {
    let file = std::fs::OpenOptions::new().append(true).open(file).unwrap();
    file.set_modified(UNIX_EPOCH + Duration::from_millis(at))
        .unwrap();
}

fn words(argv: &[&str]) -> Vec<String> {
    argv.iter().map(|arg| arg.to_string()).collect()
}

const CWD: &str = if cfg!(windows) {
    r"C:\work\demo"
} else {
    "/work/demo"
};

/// 照这套配置、在 `cwd` 里、命令后面跟着 `more`。
fn ctx(home: &Path, cwd: &str, more: &[&str]) -> Ctx {
    Ctx {
        program: PROGRAM.into(),
        cwd: cwd.into(),
        argv: words(&[&["pi"], more].concat()),
        env: [("PI_CODING_AGENT_DIR".into(), home.to_string_lossy().into())].into(),
        ..Ctx::default()
    }
}

fn here(session: &str, run: u64) -> At {
    At {
        session: session.into(),
        run,
        ..At::default()
    }
}

fn open(pi: &Pi, at: &At, ctx: &Ctx, started: u64, id: Option<&str>) {
    let open = |group: Group, ctx: Ctx| SessionOpen {
        at: at.clone(),
        group,
        argv: ctx.argv.clone(),
        ctx,
        pid: None,
        started,
        title: String::new(),
        conversation: id.map(str::to_string),
        runner: None,
    };
    pi.session_open(open(Group::Session, ctx.clone())).unwrap();
    // 画面组的没有变量
    let bare = Ctx {
        env: Default::default(),
        ..ctx.clone()
    };
    pi.session_open(open(Group::Screen, bare)).unwrap();
}

fn close(pi: &Pi, at: &At) {
    pi.session_close(SessionClose {
        at: at.clone(),
        group: Group::Session,
    });
}

fn located(pi: &Pi, at: &At) -> Option<String> {
    let ask = LocateAsk {
        at: at.clone(),
        ..LocateAsk::default()
    };
    pi.locate(ask).unwrap().conversation
}

fn read(pi: &Pi, at: Option<&At>, reference: Option<&Ref>) -> Reply<Records> {
    pi.records_read(RecordsAsk {
        at: at.cloned(),
        reference: reference.cloned(),
        ..RecordsAsk::default()
    })
}

fn kinds(records: &Records) -> Vec<String> {
    let items = records.items.iter().map(|item| json!(item));
    items
        .map(|item| item["kind"].as_str().unwrap().into())
        .collect()
}

fn spoken(records: &Records) -> String {
    let items: Vec<Value> = records.items.iter().map(|item| json!(item)).collect();
    asked(&items).join("|")
}

fn screen(name: &str) -> Screen {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../official/plugins/pi-agent/samples/1.2.0")
        .join(format!("{name}.json"));
    let text = std::fs::read_to_string(&file).unwrap_or_else(|err| panic!("{file:?}：{err}"));
    let sample: Value = serde_json::from_str(&text).unwrap();
    serde_json::from_value(sample["screen"].clone()).unwrap()
}

fn look(pi: &Pi, at: &At, screen: Screen) {
    let at = at.clone();
    pi.view(ViewAsk { at, screen }).unwrap();
}

fn asking(value: Value) -> LaunchAsk {
    serde_json::from_value(value).unwrap()
}

fn refused(plan: &Plan) -> Vec<&str> {
    plan.refused.iter().map(|one| &*one.option).collect()
}

#[test]
fn 启动_恢复的参数表() {
    let options = json!({ "model": "acme/big", "effort": "low", "mode": "plan", "tier": "" });
    let made = launch::plan(&asking(json!({ "ctx": {}, "options": options })), false).unwrap();
    assert_eq!(made.argv[..2], ["pi", "--session-id"]);
    assert_eq!(made.conversation.as_ref(), Some(&made.argv[2]));
    assert_eq!(made.argv[2].len(), 36);
    assert_eq!(made.argv[3..], ["--thinking", "low", "--model", "acme/big"]);
    let prompt = made.with_prompt.as_ref().unwrap();
    assert_eq!(prompt.argv[7..], ["--", "{prompt}"]);
    assert_eq!(refused(&made), ["mode"]);
    let again = launch::plan(&asking(json!({ "ctx": {} })), false).unwrap();
    assert_ne!(again.conversation, made.conversation);

    let home = temp("resume");
    let file = write(&home, "s9", "/work/demo", ms(0), &[]);
    let file = file.to_string_lossy();
    let mut back = asking(json!({ "ctx": { "argv": ["pi", "--no-mcp"] },
        "ref": { "program": "pi", "conversation": "s9", "records": { "file": file } } }));
    let made = launch::plan(&back, true).unwrap();
    assert_eq!(made.argv, ["pi", "--no-mcp", "--session", &*file]);
    assert_eq!(made.conversation.as_deref(), Some("s9"));
    assert!(made.env.set.is_empty());
    // 当初用的是另一套配置
    back.reference.as_mut().unwrap().origin.config_dir = home.to_string_lossy().into();
    let made = launch::plan(&back, true).unwrap();
    assert_eq!(made.env.set["PI_CODING_AGENT_DIR"], home.to_string_lossy());
    back.reference.as_mut().unwrap().records = Value::Null;
    back.reference.as_mut().unwrap().conversation = "none".into();
    assert!(launch::plan(&back, true).unwrap_err().is(RpcError::MISSING));
}

#[test]
fn 在运行环境里起_指定会话号_带上配置目录_命令里写着接哪个对话的不再指定() {
    let dir = temp("runner").join("own");
    let ask = |conversation: Option<&str>, argv: &[&str], runner: bool| LaunchAsk {
        ctx: ctx(&dir, "/work/demo", argv),
        conversation: conversation.map(str::to_string),
        runner: runner.then(|| Inside {
            key: "k1".into(),
            cwd: "/work/demo".into(),
        }),
        ..LaunchAsk::default()
    };
    let made = launch::plan(&ask(Some("c1"), &[], true), false).unwrap();
    assert_eq!(made.argv, ["pi", "--session-id", "c1"]);
    assert_eq!(made.conversation.as_deref(), Some("c1"));
    assert_eq!(made.mounts, [Mount::rw("config", dir.to_string_lossy())]);
    assert!(dir.is_dir());
    let again = launch::plan(&ask(None, &["--continue"], true), false).unwrap();
    assert_eq!(again.argv, ["pi", "--continue"]);
    assert_eq!(again.conversation, None);
    assert_eq!(
        launch::plan(&ask(None, &[], false), false).unwrap().mounts,
        []
    );
    // 会话另放在别处的一起带上
    let flat = dir.join("flat");
    let moved = ask(None, &["--session-dir", &flat.to_string_lossy()], true);
    let mounts = launch::plan(&moved, false).unwrap().mounts;
    assert_eq!(mounts[1], Mount::rw("config", flat.to_string_lossy()));
}

#[test]
fn 会话存在哪_这次运行连着哪个() {
    let home = temp("where");
    let name = if cfg!(windows) {
        "--C--work-demo--"
    } else {
        "--work-demo--"
    };
    let at_home = |cwd: &str, more: &[&str]| ctx(&home, cwd, more);
    let dir = home.join("sessions").join(name);
    assert_eq!(sessions::session_dir(&at_home(CWD, &[])), dir);
    assert_eq!(sessions::moved_to(&at_home(CWD, &[])), None);
    // 参数里另指的配置目录在前
    let other = temp("where-other");
    let own = at_home(CWD, &["--agent-dir", &other.to_string_lossy()]);
    assert_eq!(sessions::agent_dir(&own), other);
    // 另指了会话目录的：参数、变量、工作目录里的设置、配置目录里的设置，先写的优先
    let work = temp("where-work");
    let cwd = work.to_string_lossy();
    let user = PathBuf::from(fr_core::dir::home());
    let setting = |dir: &Path, moved: &str| {
        std::fs::create_dir_all(dir).unwrap();
        let text = json!({ "sessionDir": moved }).to_string();
        std::fs::write(dir.join("settings.json"), text).unwrap();
    };
    setting(&home, "~/talks");
    let moved = |more: &[&str]| sessions::session_dir(&at_home(&cwd, more));
    assert_eq!(moved(&[]), user.join("talks"));
    setting(&work.join(".pi"), "talks");
    assert_eq!(moved(&[]), work.join("talks"));
    let mut set = at_home(&cwd, &[]);
    let elsewhere = home.join("moved").to_string_lossy().into_owned();
    (set.env).insert("PI_CODING_AGENT_SESSION_DIR".into(), elsewhere);
    assert_eq!(sessions::session_dir(&set), home.join("moved"));
    set.argv = words(&["pi", "--session-dir", "~/flat"]);
    assert_eq!(sessions::session_dir(&set), user.join("flat"));
    // 后面是说的话
    set.argv = words(&["pi", "--", "--session-dir", "~/flat"]);
    assert_eq!(sessions::session_dir(&set), home.join("moved"));
    std::fs::remove_file(home.join("settings.json")).unwrap();

    let started = ms(86400);
    let run = |more: &[&str], moved: Moved| Trace {
        ctx: at_home(CWD, more),
        started,
        moved,
        ..Trace::default()
    };
    let found = |trace: &Trace| trace.locate(&Default::default(), &[], None);
    let is = |file: Option<&PathBuf>, id: &str| {
        Some(Found {
            file: file.cloned(),
            id: id.into(),
            sure: true,
        })
    };
    // 以前的对话不是这次运行的
    touch(
        &write(&dir, "old", CWD, started - 60_000, &[]),
        started - 50_000,
    );
    assert_eq!(found(&run(&[], Moved::Never)), None);
    // 启动时指定了会话号、还没说话：认得，文件还没有
    let named = run(&["--session-id", "mine"], Moved::Never);
    assert_eq!(found(&named), is(None, "mine"));
    let mine = write(&dir, "mine", CWD, started + 1000, &[]);
    assert_eq!(found(&named), is(Some(&mine), "mine"));
    // 没指定的：进程起来以后建的那个
    assert_eq!(found(&run(&[], Moved::Never)), is(Some(&mine), "mine"));
    // 在程序里新开了对话：说第一句话之前没有文件，之后是新的那个
    let turned = Trace {
        moved: Moved::Fresh(started + 30_000),
        ..named
    };
    assert_eq!(found(&turned), None);
    let next = write(&dir, "next", CWD, started + 31_000, &[]);
    assert_eq!(found(&turned), is(Some(&next), "next"));
}

#[test]
fn 同一个目录里开着几个_各认各的对话() {
    let home = temp("many");
    let at_home = |more: &[&str]| ctx(&home, CWD, more);
    let dir = sessions::session_dir(&at_home(&[]));
    let pi = Pi::new();
    let t = ms(86400);
    let now = |session: &str, run: u64| located(&pi, &here(session, run));
    let all = |sessions: &[&str]| -> Vec<String> {
        let ids = sessions.iter().map(|session| now(session, 1));
        ids.map(Option::unwrap_or_default).collect()
    };
    // 甲、乙从 Kuai 开，指定了会话号；丙、丁是在终端里敲的
    open(&pi, &here("甲", 1), &at_home(&[]), t, Some("aaa"));
    open(&pi, &here("乙", 1), &at_home(&[]), t + 20_000, Some("bbb"));
    open(&pi, &here("丙", 1), &at_home(&[]), t + 40_000, None);
    open(&pi, &here("丁", 1), &at_home(&[]), t + 60_000, None);
    let old = write(&dir, "fff-old", CWD, t - 900_000, &[]);
    touch(&old, t - 800_000);
    let say = |id: &str, created: u64, spoken: u64| {
        let file = write(&dir, id, CWD, created, &[]);
        touch(&file, spoken);
        file.to_string_lossy().into_owned()
    };
    // 说话的先后和开的先后不一样
    say("ddd", t + 61_000, t + 70_000);
    assert_eq!(all(&["甲", "乙", "丙", "丁"]), ["aaa", "bbb", "", "ddd"]);
    say("aaa", t + 1000, t + 71_000);
    let third = say("ccc", t + 41_000, t + 72_000);
    say("bbb", t + 21_000, t + 73_000);
    assert_eq!(all(&["甲", "乙", "丙", "丁"]), ["aaa", "bbb", "ccc", "ddd"]);
    // 乙在里面新开了对话，说第一句话以前、以后都不归甲
    let turned = screen("idle-new-session");
    let mut blank = turned.clone();
    (blank.lines).retain(|line| !line.text.contains("New session started"));
    look(&pi, &here("乙", 1), blank);
    look(&pi, &here("乙", 1), turned);
    assert_eq!(now("乙", 1), None);
    say("eee", super::now(), super::now());
    assert_eq!(all(&["甲", "丁", "乙", "甲"]), ["aaa", "ddd", "eee", "aaa"]);
    // 丁休眠了，它的对话也不归别人；恢复后还是它的
    close(&pi, &here("丁", 1));
    let fourth = say("ddd", t + 61_000, t + 80_000);
    assert_eq!(all(&["甲", "乙", "丙"]), ["aaa", "eee", "ccc"]);
    let back = at_home(&["--session", &fourth]);
    open(&pi, &here("丁", 2), &back, t + 90_000, None);
    assert_eq!(now("甲", 1).as_deref(), Some("aaa"));
    assert_eq!(now("丁", 2).as_deref(), Some("ddd"));
    // 别的终端用过的，指定了恢复它就是它：写会话号、号的开头、文件都行
    let ways = [
        ("戊0", ["--session-id", "ccc"]),
        ("戊1", ["--session", "cc"]),
        ("戊2", ["--session", &third]),
    ];
    for (nth, (session, argv)) in ways.iter().enumerate() {
        let started = t + 100_000 + nth as u64 * 20_000;
        open(&pi, &here(session, 1), &at_home(argv), started, None);
        assert_eq!(now(session, 1).as_deref(), Some("ccc"), "{argv:?}");
    }
    // 指定了、还没轮到认的，也不归别人
    open(&pi, &here("己", 1), &at_home(&[]), t + 200_000, None);
    let named = at_home(&["--session", &old.to_string_lossy()]);
    open(&pi, &here("庚", 1), &named, t + 201_000, None);
    touch(&old, t + 210_000);
    assert_eq!(now("己", 1), None);
    assert_eq!(now("庚", 1).as_deref(), Some("fff-old"));
}

#[test]
fn 另一个刚起来就写了记录_先起来的不抢_认错了的还回去() {
    let home = temp("early");
    let dir = sessions::session_dir(&ctx(&home, CWD, &[]));
    let pi = Pi::new();
    let now = |session: &str| located(&pi, &here(session, 1)).unwrap_or_default();
    let start = |session: &str, at: u64| {
        open(&pi, &here(session, 1), &ctx(&home, CWD, &[]), at, None);
    };
    let t = super::now() - 60_000;
    start("甲", t);
    write(&dir, "aaa", CWD, t + 1000, &[]);
    assert_eq!(now("甲"), "aaa");
    // 乙起来就写了记录，kuaid 还没告诉这里
    let early = super::now();
    write(&dir, "bbb", CWD, early, &[]);
    assert_eq!(now("甲"), "aaa");
    start("乙", early - 500);
    assert_eq!([now("甲"), now("乙")], ["aaa", "bbb"]);
    // 晚得多才告诉的：甲先认错，之后还回去
    write(&dir, "ccc", CWD, t + 30_000, &[]);
    assert_eq!(now("甲"), "ccc");
    start("丙", t + 29_000);
    assert_eq!([now("甲"), now("丙")], ["aaa", "ccc"]);
}

#[test]
fn 在同一个终端里退出再启动_上一次的关闭晚到_不动新的() {
    let home = temp("again");
    let dir = sessions::session_dir(&ctx(&home, CWD, &[]));
    write(&dir, "one", CWD, ms(0), &[user("u1", "", "第一次", 1)]);
    write(&dir, "two", CWD, ms(9), &[user("u1", "", "第二次", 1)]);
    let pi = Pi::new();
    let start = |run: u64, id: &str| {
        open(
            &pi,
            &here("t1", run),
            &ctx(&home, CWD, &["--session-id", id]),
            0,
            None,
        );
    };
    let said = |run: u64| read(&pi, Some(&here("t1", run)), None).map(|records| spoken(&records));
    start(1, "one");
    assert_eq!(said(1).unwrap(), "第一次");
    start(2, "two");
    close(&pi, &here("t1", 1));
    assert_eq!(said(2).unwrap(), "第二次");
    // 过期的、关了的都回「过期」
    assert!(said(1).unwrap_err().is(RpcError::STALE));
    start(1, "one");
    assert_eq!(said(2).unwrap(), "第二次");
    close(&pi, &here("t1", 2));
    assert!(said(2).unwrap_err().is(RpcError::STALE));
}

#[test]
fn 预设用了另一套配置_没在跑的对话照那一套找() {
    let home = temp("config");
    let pi = Pi::new();
    let own = ctx(&home, CWD, &[]);
    let dir = sessions::session_dir(&own);
    let file = write(&dir, "s9", CWD, ms(0), &[user("u1", "", "在另一套里", 1)]);
    let resolved = |ctx: Ctx| pi.config_resolve(ConfigAsk { ctx }).unwrap();
    let ConfigResolved { origin, records } = resolved(own.clone());
    assert_eq!(origin.config_dir, home.to_string_lossy());
    assert_eq!((&*origin.cwd, &records), (CWD, &Value::Null));
    let reference = |id: &str, origin: &Origin, records: &Value| Ref {
        program: PROGRAM.into(),
        conversation: id.into(),
        origin: origin.clone(),
        records: records.clone(),
    };
    let path = |reference: &Ref| {
        let ask = HandoffAsk {
            reference: reference.clone(),
        };
        pi.handoff_path(ask).map(|found| PathBuf::from(found.path))
    };
    let one = reference("s9", &origin, &records);
    assert_eq!(path(&one).unwrap(), file);
    assert_eq!(spoken(&read(&pi, None, Some(&one)).unwrap()), "在另一套里");

    // 会话另放在别处的预设：在哪也记进引用
    let flat = temp("config-flat");
    let other = write(&flat, "s8", CWD, ms(0), &[user("u1", "", "另放的", 1)]);
    let moved = ctx(&home, CWD, &["--session-dir", &flat.to_string_lossy()]);
    let ConfigResolved { origin, records } = resolved(moved.clone());
    assert_eq!(records, json!({ "dir": flat.to_string_lossy() }));
    assert_eq!(path(&reference("s8", &origin, &records)).unwrap(), other);
    let none = path(&reference("s9", &origin, &records));
    assert!(none.unwrap_err().is(RpcError::MISSING));
    let gone = read(&pi, None, Some(&reference("s9", &origin, &records)));
    assert_eq!(gone.unwrap().state, RecordsState::Gone);

    write(&flat, "s7", CWD, ms(5), &[user("u1", "", "再早的", 1)]);
    touch(&flat.join(format!("{}_s7.jsonl", ms(5))), ms(1));
    write(
        &flat,
        "s6",
        "/别处",
        ms(6),
        &[user("u1", "", "别的目录", 1)],
    );
    let list = |after: Option<&str>| {
        let ask = SessionsAsk {
            ctx: moved.clone(),
            limit: 1,
            after: after.map(str::to_string),
        };
        let page = pi.sessions_list(ask).unwrap();
        let one = &page.sessions[0];
        (
            (one.reference.conversation.clone(), one.title.clone()),
            page.next,
        )
    };
    assert_eq!(
        list(None),
        (("s8".into(), "另放的".into()), Some("1".into()))
    );
    assert_eq!(list(Some("1")), (("s7".into(), "再早的".into()), None));
}

#[test]
fn 在存着的全部对话里找字_几套配置存在同一处的只看一遍() {
    let home = temp("search");
    let dir = home.join("sessions").join("--work-demo--");
    let one = write(
        &dir,
        "s1",
        "/work/demo",
        ms(0),
        &[
            user("u1", "", "修登录\n失败要重试", 1),
            say("a1", "u1", "加了 Retry，重试 2 次", 2),
        ],
    );
    // 另放在别处的那一套；只有工具里有的不算
    let flat = home.join("flat");
    let entries = [
        user("u1", "", "看看", 1),
        result("r1", "u1", "c1", "重试", false, 2),
    ];
    write(&flat, "s2", "/work/demo", ms(9), &entries);
    let ctxs = [
        ctx(&home, "", &[]),
        ctx(&home, "", &["--session-dir", &flat.to_string_lossy()]),
    ];
    let find = |query: &str| {
        let ask = SearchAsk {
            ctxs: ctxs.to_vec(),
            query: query.into(),
            limit: 10,
            ms: 60_000,
            ..SearchAsk::default()
        };
        Pi::new().sessions_search(ask).unwrap()
    };
    let Searched { sessions, until } = find("重试");
    assert_eq!((sessions.len(), until), (1, None));
    assert_eq!(sessions[0].title, "修登录");
    let reference = &sessions[0].reference;
    assert_eq!(
        (&*reference.conversation, &*reference.origin.cwd),
        ("s1", "/work/demo")
    );
    assert_eq!(reference.origin.config_dir, home.to_string_lossy());
    let records = json!({ "file": one.to_string_lossy(), "dir": dir.to_string_lossy() });
    assert_eq!(reference.records, records);
    let hits: Vec<_> = sessions[0].hits.iter().map(|hit| &*hit.item).collect();
    assert_eq!(hits, ["u1", "a1.0"]);
    assert_eq!(find("RETRY").sessions[0].hits.len(), 1);
    let found = find("看看").sessions;
    let found: Vec<_> = found
        .iter()
        .map(|one| &*one.reference.conversation)
        .collect();
    assert_eq!(found, ["s2"]);
}

#[test]
fn 在程序里换到别的对话_照屏幕上重画的那几句认是哪个() {
    let shot = screen("idle-resumed");
    let (_, above) = view::turned(&shot, &view::view(&shot)).unwrap();
    let dir = temp("shown");
    let word = |word: &str| format!("reply with the single word: {word}");
    let one = write(
        &dir,
        "one",
        "/work/demo",
        ms(0),
        &[user("u1", "", &word("alpha"), 1)],
    );
    let entries = [
        user("u1", "", "先说一句", 1),
        user("u2", "u1", &word("beta"), 2),
    ];
    let two = write(&dir, "two", "/work/demo", ms(86400), &entries);
    let said = |file: &Path| records::said(file, 3);
    assert_eq!(said(&two), ["先说一句".to_string(), word("beta")]);
    let all = [one.clone(), two.clone()];
    assert_eq!(sessions::shown(&all, &above, said), Some(two.clone()));
    // 屏幕上没有哪个对话的话、两个对话最后一句一样：认不出
    assert_eq!(sessions::shown(&all, &[" 别的"], said), None);
    assert_eq!(
        sessions::shown(&all, &[" same"], |_| vec!["same".into()]),
        None
    );

    // 认出来的照它；认不出的等它被写
    let switched = now() + 60_000;
    let flat = ctx(
        &dir,
        "/work/demo",
        &["--session-dir", &dir.to_string_lossy()],
    );
    let trace = |guess: Option<&PathBuf>| Trace {
        ctx: flat.clone(),
        started: ms(2 * 86400),
        moved: Moved::Switched(switched),
        guess: guess.cloned(),
        ..Trace::default()
    };
    let found = |trace: &Trace| trace.locate(&Default::default(), &[], None);
    let is = |file: &PathBuf, id: &str, sure: bool| {
        let (file, id) = (Some(file.clone()), id.into());
        Some(Found { file, id, sure })
    };
    assert_eq!(found(&trace(Some(&two))), is(&two, "two", false));
    assert_eq!(found(&trace(None)), None);
    touch(&one, switched + 1000);
    assert_eq!(found(&trace(None)), is(&one, "one", true));

    // 整个走一遍：换过去以后认出来，别的对话后来被写了也不换
    let pi = Pi::new();
    let at = here("t1", 1);
    open(&pi, &at, &flat, 0, Some("one"));
    assert_eq!(located(&pi, &at).as_deref(), Some("one"));
    look(&pi, &at, screen("panel-resume"));
    look(&pi, &at, shot.clone());
    assert_eq!(located(&pi, &at).as_deref(), Some("two"));
    touch(&one, switched + 9000);
    assert_eq!(located(&pi, &at).as_deref(), Some("two"));
}

/// 干活时（`doing`）、停着的一屏。
fn shot(doing: &str) -> Screen {
    let more = 60 - doing.chars().count();
    let top = format!("{doing}{}", "─".repeat(more));
    let rows = [
        &*top,
        "",
        &"─".repeat(60),
        "~/work/demo",
        "3.5%/200k (auto)  m1 • medium",
    ];
    let line = |text: &str| Line {
        text: text.into(),
        ..Line::default()
    };
    Screen {
        cols: 60,
        rows: 40,
        lines: rows.map(line).into(),
        ..Screen::default()
    }
}

#[test]
fn 上下文一共多大从屏幕上补进会话信息_停稳了的才当停着() {
    let home = temp("room");
    let own = ctx(&home, CWD, &["--session-id", "one"]);
    let entries = [
        user("u1", "", "跑一下", 1),
        failed("a1", "u1", "fetch failed", 2),
        redo("e1", "a1", "a1", 2),
    ];
    let file = write(&sessions::session_dir(&own), "one", CWD, ms(0), &entries);
    let pi = Pi::new();
    let at = here("t9", 1);
    open(&pi, &at, &own, 0, None);
    let now = || read(&pi, Some(&at), None).unwrap();
    look(
        &pi,
        &at,
        shot("── ⠙ Retrying (1/3) in 2s... (escape to cancel) "),
    );
    assert_eq!(kinds(&now()), ["user"]);
    // 刚空下来，多半是转圈在换写法
    look(&pi, &at, shot(""));
    assert_eq!(kinds(&now()), ["user"]);
    std::thread::sleep(RESTED + Duration::from_millis(100));
    look(&pi, &at, shot(""));
    assert_eq!(kinds(&now()), ["user", "error", "turn"]);
    // 有用量的回答：补上一共多大
    append(
        &file,
        &[user("u2", "e1", "再来", 9), say("a2", "u2", "好", 10)],
    );
    let got = now();
    let room = |used: u64, max: u64| Some(ContextUse { used, max });
    assert_eq!(got.info.unwrap().context, room(1200, 200_000));
    // 换了模型，记录没变：再给一次
    let tail = RecordsAsk {
        at: Some(at.clone()),
        mode: ReadMode::Tail,
        r#gen: Some(got.r#gen),
        tail: Some(got.tail),
        ..RecordsAsk::default()
    };
    assert_eq!(pi.records_read(tail.clone()).unwrap().info, None);
    let mut wide = shot("");
    wide.lines[4].text = "3.5%/1.0M (auto)  m2 • medium".into();
    look(&pi, &at, wide);
    let info = pi.records_read(tail).unwrap().info.unwrap();
    assert_eq!(info.context, room(1200, 1_000_000));
}

#[test]
fn 清单读得成() {
    let manifest = fr_plugin::manifest::Manifest::parse(MANIFEST).unwrap();
    assert_eq!(manifest.name, "pi-agent");
    assert_eq!(manifest.agent.unwrap().program, PROGRAM);
}

/// 跑完了的 pi。
pub fn ran(code: i32, stdout: &str, stderr: &str) -> Output {
    Output {
        code: Some(code),
        stdout: stdout.into(),
        stderr: stderr.into(),
    }
}

#[test]
fn 没登录的当成要到终端里办的框_登录了照常收话() {
    let seen = |last: &str| {
        let mut shot = screen("idle-fresh");
        let foot = shot
            .lines
            .iter_mut()
            .rfind(|line| !line.text.trim().is_empty());
        foot.unwrap().text = last.into();
        crate::view::view(&shot)
    };
    let out = seen("0.0%/0 (auto)                                      unknown");
    assert_eq!(out.screen, ScreenKind::Terminal);
    assert!(!out.can_send && out.ask.kind == "dialog" && out.ask.choices.is_empty());
    assert!(out.ask.title.starts_with("No models available. Use /login"));
    // 关了自动压缩的不写「(auto)」
    assert_eq!(seen("0.0%/0     unknown").screen, ScreenKind::Terminal);
    for fine in [
        "0.0%/272k (auto)     gpt-6.1-sol • low",
        "0.0%/8.0k (auto)     unknown",
    ] {
        let view = seen(fine);
        assert_eq!(view.screen, ScreenKind::Input, "{fine}");
        assert!(view.can_send);
    }
}
