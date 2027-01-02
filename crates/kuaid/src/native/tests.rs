use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use fr_core::agent::{Ask, AskKind, Body, ChoiceKind, Event, State, Status};
use fr_core::protocol::TermOpen;
use serde_json::json;

use super::talk::now_ms;
use super::*;
use crate::term::tests::{Fake, Inbox, fake_registry, mailbox};
use crate::term::{Caller, Registry};

const RULE: &str = "────────────────────────────────────────────────────────────";
const FIRST: &str = "c323b398-7bc2-40fc-9210-a4de57fa9f5e";
const SECOND: &str = "0f0f0f0f-7bc2-40fc-9210-a4de57fa9f5e";
/// 两个系统上都不会有这个进程
const PID: u32 = 4_194_321;

/// 一个假终端，里面「跑着」Claude Code：它的配置目录是个临时目录，登记文件、记录由测试自己写，
/// 屏幕由测试自己画。agent 实现是真的那一份（进程里起）。
struct Stage {
    dir: PathBuf,
    registry: Registry,
    session: Arc<Session>,
    talk: Arc<Talk>,
    inbox: Inbox,
    /// 假终端：写给程序的字节记在它身上
    fake: Arc<Fake>,
    time: u64,
}

impl Stage {
    fn new(name: &str) -> Stage {
        // 同时跑的测试名字写重了也各用各的
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let own = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("kuaid-native-{name}-{}-{own}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        let (registry, fakes) = fake_registry();
        let (term_out, mut term_inbox) = mailbox();
        let params = TermOpen {
            key: "/repo".into(),
            cwd: "/work/repo".into(),
            cols: 100,
            rows: 30,
            ..TermOpen::default()
        };
        let caller = Caller {
            conn: 1,
            request: 10,
        };
        registry
            .open(&params, Vec::new(), caller, &term_out)
            .unwrap();
        let term = term_inbox.opened().term;
        let session = registry.get(&term).unwrap();
        // 配置目录用命令行里的 `--settings` 指过去
        let settings = json!({"env": {"CLAUDE_CONFIG_DIR": dir.to_string_lossy()}}).to_string();
        let argv = vec!["claude".to_string(), "--settings".to_string(), settings];
        let plugins = Arc::new(Plugins::default());
        let found = super::Found {
            program: Program::CLAUDE,
            pid: PID,
            argv,
            wrapped: None,
        };
        let talk = Talk::new(&session, found, 1, plugins);
        let (out, inbox) = mailbox();
        talk.watch(2, 7, &out);
        // 假终端、它的收件箱留着不放，不然会话就结束了
        let fake = fakes.lock().unwrap()[0].clone();
        std::mem::forget((registry.clone(), term_out, term_inbox, fakes));
        Stage {
            fake,
            registry,
            dir,
            session,
            talk,
            inbox,
            time: 0,
        }
    }

    /// Claude Code 登记这个进程现在的会话号。
    fn register(&self, conversation: &str) {
        let text = json!({"pid": PID, "sessionId": conversation, "cwd": "/work/repo",
            "status": "idle", "version": "2.1.353"});
        let file = self.dir.join("sessions").join(format!("{PID}.json"));
        std::fs::write(file, text.to_string()).unwrap();
    }

    /// 往记录里加一行。
    fn record(&mut self, conversation: &str, value: serde_json::Value) {
        self.time += 1;
        let at = format!("2026-12-19T10:00:{:02}.000Z", self.time);
        self.record_at(conversation, &at, value);
    }

    /// 同 [`Self::record`]，写上是什么时候的。
    fn record_at(&self, conversation: &str, at: &str, mut value: serde_json::Value) {
        value["timestamp"] = at.into();
        let project = self.dir.join("projects").join("-work-repo");
        std::fs::create_dir_all(&project).unwrap();
        let mut file = (std::fs::OpenOptions::new().create(true).append(true))
            .open(project.join(format!("{conversation}.jsonl")))
            .unwrap();
        writeln!(file, "{value}").unwrap();
    }

    /// 把屏幕画成这几行。
    fn draw(&self, lines: &[&str]) {
        let text = format!("\x1b[2J\x1b[H{}", lines.join("\r\n"));
        self.session.output(text.as_bytes());
    }

    /// 走一步（不等各种间隔）。
    fn step(&self) -> State {
        self.talk.rush();
        self.talk.step(&self.session);
        self.talk.state()
    }

    fn inspect(&self) -> serde_json::Value {
        self.talk.inspect()
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn kinds(state: &State) -> Vec<&'static str> {
    (state.items.iter())
        .map(|item| match &item.body {
            Body::User { .. } => "user",
            Body::Assistant { .. } => "assistant",
            Body::Command { .. } => "command",
            Body::Turn { .. } => "turn",
            _ => "other",
        })
        .collect()
}

#[test]
fn 终端里的_claude_code_看成对话_认会话_读屏_读记录_换对话() {
    let mut stage = Stage::new("talk");
    // 还没登记：认不出是哪个对话，列表里不带
    stage.draw(&["Claude Code", ""]);
    let state = stage.step();
    assert_eq!(state.info.status, Status::Starting);
    assert!(stage.talk.brief().is_none());
    assert_eq!(stage.inspect()["bound"], "pending");

    // 登记了、输入框出来了：认领，闲着
    stage.register(FIRST);
    stage.draw(&[
        "",
        RULE,
        "❯ ",
        RULE,
        "  ⏵⏵ auto mode on (shift+tab to cycle)",
    ]);
    let state = stage.step();
    assert_eq!(state.info.status, Status::Idle);
    assert_eq!(state.info.session, FIRST);
    assert_eq!(
        (state.info.mode.as_str(), state.info.version.as_str()),
        ("auto", "2.1.353")
    );
    assert!(state.items.is_empty());
    let inspect = stage.inspect();
    assert_eq!(
        (&inspect["bound"], &inspect["bind"]),
        (&json!("bound"), &json!(1))
    );
    assert_eq!(inspect["screen"]["draft"], "empty");
    assert!(stage.talk.brief().is_some());

    let last = |stage: &Stage| stage.session.last_work();
    assert_eq!(last(&stage), None);

    // 说了一句，在干活：记录里写一行出一条
    stage.record(
        FIRST,
        json!({"type": "user", "uuid": "u1", "parentUuid": null,
        "message": {"role": "user", "content": "跑一下测试"}}),
    );
    stage.record(FIRST, json!({"type": "assistant", "uuid": "a1", "parentUuid": "u1",
        "message": {"role": "assistant", "model": "claude-opus-5-5", "content": [
            {"type": "text", "text": "先跑一遍"},
            {"type": "tool_use", "id": "toolu_1", "name": "Bash", "input": {"command": "cargo test"}}]}}));
    stage.draw(&[
        "❯ 跑一下测试",
        "",
        "● 先跑一遍",
        "",
        "✻ Running… (3s · ↓ 120 tokens)",
        "",
        RULE,
        "❯ ",
        RULE,
        "  ⏵⏵ auto mode on · esc to interrupt",
    ]);
    let state = stage.step();
    assert_eq!(kinds(&state), ["user", "assistant", "command"]);
    assert_eq!(state.info.status, Status::Running);
    assert_eq!(state.info.model, "claude-opus-5-5");
    assert!(state.info.turn.is_some());
    assert!(state.items[2].running());
    assert_eq!(stage.inspect()["open_turn"], true);

    // 弹出确认框：等人回答，看得到在问什么
    stage.draw(&[
        "● 先跑一遍",
        "",
        RULE,
        " Bash command",
        "",
        "   cargo test",
        "",
        " Do you want to proceed?",
        " ❯ 1. Yes",
        "   2. No",
        "",
        " Esc to cancel · Tab to amend",
    ]);
    let state = stage.step();
    assert_eq!(state.info.status, Status::Waiting);
    assert_eq!(state.asks.len(), 1);
    let asked = stage.talk.brief().unwrap().ask.unwrap();
    assert!(matches!(
        &asked.ask.kind,
        fr_core::agent::AskKind::Approve { title, detail, choices, .. }
            if title == "Bash command" && detail == "cargo test" && choices.len() == 2
    ));

    // 批了、做完了：结果放回那一条，一轮结束
    stage.record(
        FIRST,
        json!({"type": "user", "uuid": "r1", "parentUuid": "a1",
        "toolUseResult": {"stdout": "12 passed", "stderr": ""},
        "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "toolu_1", "content": "12 passed"}]}}),
    );
    stage.record(
        FIRST,
        json!({"type": "assistant", "uuid": "a2", "parentUuid": "r1",
        "message": {"role": "assistant", "model": "claude-opus-5-5", "content": [
            {"type": "text", "text": "都过了"}]}}),
    );
    stage.record(
        FIRST,
        json!({"type": "system", "subtype": "turn_duration", "uuid": "d1",
        "parentUuid": "a2", "durationMs": 5000}),
    );
    stage.draw(&[
        "● 都过了",
        "",
        RULE,
        "❯ ",
        RULE,
        "  ⏵⏵ auto mode on (shift+tab to cycle)",
    ]);
    let state = stage.step();
    assert_eq!(
        kinds(&state),
        ["user", "assistant", "command", "assistant", "turn"]
    );
    assert!(matches!(&state.items[2].body, Body::Command { output, .. } if output == "12 passed"));
    assert!(state.asks.is_empty());
    assert_eq!(state.info.status, Status::Idle);
    assert!(state.info.turn.is_none());
    assert_eq!(stage.inspect()["open_turn"], false);

    // 最近一次干活照对话的：停下那一刻定住，屏幕再重画也不算
    let stopped = last(&stage).unwrap();
    stage.session.typed(b"\r".to_vec());
    stage.draw(&[
        "● 都过了",
        "",
        RULE,
        "❯ 重画",
        RULE,
        "  ⏵⏵ auto mode on (shift+tab to cycle)",
    ]);
    stage.step();
    assert_eq!(last(&stage), Some(stopped));
    // 一下就问完答完，没赶上看它干活：也算
    stage.record_at(
        FIRST,
        "2099-01-01T00:00:00.000Z",
        json!({"type": "user", "uuid": "u2", "parentUuid": "d1",
        "message": {"role": "user", "content": "好"}}),
    );
    stage.record(
        FIRST,
        json!({"type": "assistant", "uuid": "a3", "parentUuid": "u2",
        "message": {"role": "assistant", "model": "claude-opus-5-5", "content": [
            {"type": "text", "text": "嗯"}]}}),
    );
    stage.record(
        FIRST,
        json!({"type": "system", "subtype": "turn_duration", "uuid": "d2",
        "parentUuid": "a3", "durationMs": 10}),
    );
    let state = stage.step();
    assert_eq!(state.info.status, Status::Idle);
    let quick = last(&stage).unwrap();
    assert_ne!(quick, stopped);
    stage.step();
    assert_eq!(last(&stage), Some(quick));

    // 翻历史：手上有的那一段里的
    let page = stage.talk.history(3, 2).unwrap();
    assert_eq!((page.items.len(), page.first), (2, 1));
    assert_eq!(page.items[1].id, "toolu_1");

    // 用户在终端里 /clear：换了对话，原来的条目不留
    stage.register(SECOND);
    let state = stage.step();
    assert!(state.items.is_empty());
    assert_eq!(state.info.session, SECOND);
    assert_eq!(stage.inspect()["bind"], 2);

    // 这次运行结束：订阅的收到最后的状态，流结束。收到的事件照着改，和 kuaid 手上的一样
    let expected = {
        stage.talk.finish();
        stage.talk.state()
    };
    assert_eq!(expected.info.status, Status::Stopped);
    let mut client = State::default();
    loop {
        let (response, _) = stage.inbox.next();
        if !response.chunk {
            break;
        }
        let events: Vec<Event> =
            serde_json::from_value(response.result.unwrap()["events"].clone()).unwrap();
        for event in events {
            client.apply(event);
        }
    }
    assert_eq!(client, expected);
}

/// 问命令、改文件的确认框，和问着的时候的一屏。`body`：两条虚线中间的。
fn approving(title: &str, lines: &[&str], body: &[&str], question: &str) -> Vec<String> {
    let mut screen = vec!["● 先跑一遍".to_string(), String::new(), RULE.into()];
    screen.push(format!(" {title}"));
    screen.push(String::new());
    screen.extend(lines.iter().map(|line| format!("   {line}")));
    screen.push(String::new());
    if !body.is_empty() {
        let dashed = "╌".repeat(60);
        screen.push(dashed.clone());
        screen.extend(body.iter().map(|line| format!(" {line}")));
        screen.extend([dashed, String::new()]);
    }
    for line in [question, "❯ 1. Yes", "  2. No"] {
        screen.push(format!(" {line}"));
    }
    screen.extend([String::new(), " Esc to cancel · Tab to amend".into()]);
    screen
}

#[test]
fn 在等人批准什么_照记录里的那一条_对不上的说不准() {
    let mut stage = Stage::new("pending");
    stage.register(FIRST);
    stage.record(
        FIRST,
        json!({"type": "user", "uuid": "u1", "parentUuid": null,
        "message": {"role": "user", "content": "跑一下测试"}}),
    );
    let calls = json!([
        {"type": "tool_use", "id": "t1", "name": "Bash",
            "input": {"command": "cargo test\n--workspace", "description": "Run tests"}},
        {"type": "tool_use", "id": "t2", "name": "Edit",
            "input": {"file_path": "/work/repo/src/main.rs", "old_string": "a", "new_string": "b"}}]);
    stage.record(
        FIRST,
        json!({"type": "assistant", "uuid": "a1", "parentUuid": "u1",
        "message": {"role": "assistant", "model": "claude-opus-5-5", "content": calls}}),
    );
    let ask = |stage: &Stage, title: &str, lines: &[&str], body: &[&str]| {
        let screen = approving(title, lines, body, "Do you want to proceed?");
        stage.draw(&screen.iter().map(String::as_str).collect::<Vec<_>>());
        stage.step();
        stage.talk.pending().unwrap()
    };
    let line = |line: &str| Wanted::Command {
        line: line.into(),
        cwd: String::new(),
    };

    // 屏幕上折了行、带着说明的，照记录里的原文
    stage.talk.guard(true);
    let one = ask(
        &stage,
        "Bash command",
        &["cargo test", "--workspace", "Run tests"],
        &[],
    );
    assert_eq!(one.what, line("cargo test\n--workspace"));
    // 自动回答还没说答不答得了：列表里还在干活
    let brief = stage.talk.brief().unwrap();
    assert!(brief.ask.is_none());
    assert_eq!(brief.status, Status::Running);
    stage.talk.show("q9");
    assert!(stage.talk.brief().unwrap().ask.is_none());
    stage.talk.show(&one.ask.id);
    let brief = stage.talk.brief().unwrap();
    assert!(brief.ask.is_some());
    assert_eq!(brief.status, Status::Waiting);
    stage.talk.guard(false);

    // 记录里还没有的那一条，照屏幕上的；和说明混在一起的、省略了的说不准
    let one = ask(&stage, "Bash command", &["Run benches"], &["cargo bench"]);
    assert_eq!(one.what, line("cargo bench"));
    assert!(stage.talk.brief().unwrap().ask.is_some());
    let one = ask(&stage, "Bash command", &["cargo clippy", "Lint"], &[]);
    assert_eq!(one.what, Wanted::Unclear);
    let one = ask(&stage, "Bash command", &["Build"], &["cargo build", "…"]);
    assert_eq!(one.what, Wanted::Unclear);
    // 一个词折成两截的，也可能是它自己在那里换了行：说不准。记录里写了就照原文
    let cut = [
        format!("curl -sO https://example.com/{}", "a".repeat(67)),
        "b".repeat(12),
    ];
    let lines: Vec<&str> = cut.iter().map(String::as_str).collect();
    let one = ask(&stage, "Bash command", &["Download"], &lines);
    assert_eq!(one.what, Wanted::Unclear);
    stage.record(
        FIRST,
        json!({"type": "assistant", "uuid": "a2", "parentUuid": "a1",
        "message": {"role": "assistant", "model": "claude-opus-5-5", "content": [
            {"type": "tool_use", "id": "t3", "name": "Bash",
                "input": {"command": cut.concat(), "description": "Download"}}]}}),
    );
    let one = ask(&stage, "Bash command", &["Download"], &lines);
    assert_eq!(one.what, line(&cut.concat()));

    // 改文件只认记录里的
    let one = ask(&stage, "Edit file", &["src/main.rs"], &["1 -a", "1 +b"]);
    let Wanted::Edit(files) = one.what else {
        panic!("{:?}", one.what);
    };
    assert_eq!(files[0].path, "/work/repo/src/main.rs");
    let one = ask(&stage, "Edit file", &["src/other.rs"], &["1 -a"]);
    assert_eq!(one.what, Wanted::Unclear);
    // 别的工具不知道要做什么
    let one = ask(&stage, "Tool use", &["mcp - deploy()"], &[]);
    assert_eq!(one.what, Wanted::Unclear);
}

#[test]
fn 要批准的事记录里还没有_先照屏幕上的写_写进去了换成那一条() {
    let mut stage = Stage::new("later");
    stage.register(FIRST);
    stage.record(
        FIRST,
        json!({"type": "user", "uuid": "u1", "parentUuid": null,
        "message": {"role": "user", "content": "发布"}}),
    );
    let draw = |stage: &Stage, title: &str, lines: &[&str], body: &[&str]| {
        let screen = approving(title, lines, body, "Do you want to proceed?");
        stage.draw(&screen.iter().map(String::as_str).collect::<Vec<_>>());
        let mut asks = stage.step().asks;
        assert_eq!(asks.len(), 1, "{asks:?}");
        asks.remove(0)
    };
    let bash = |stage: &Stage| {
        let lines = ["npm publish --tag", "  next"];
        draw(stage, "Bash command", &["Publish"], &lines)
    };
    let command = bash(&stage);
    let Some(Body::Command { command: text, .. }) = command.what.as_deref() else {
        panic!("{command:?}");
    };
    assert_eq!(text, "npm publish --tag\n  next");
    let AskKind::Approve { detail, code, .. } = &command.kind else {
        panic!("{command:?}");
    };
    assert_eq!((detail.as_str(), *code), ("Publish", false));

    // MCP 工具：写服务、工具和参数
    let args = ["table: \"users\"", "limit: 3"];
    let head = ["fake — Delete Rows Tool: (MCP)"];
    let mcp = draw(&stage, "Tool use", &head, &args);
    let Some(Body::Tool { name, input, .. }) = mcp.what.as_deref() else {
        panic!("{mcp:?}");
    };
    assert_eq!(name, "mcp__fake__Delete Rows");
    assert_eq!(input, "table: \"users\"\nlimit: 3");
    assert_ne!(mcp.id, command.id);

    // 写进记录了：还是同一个提问，指到那一条上
    let calls = json!([
        {"type": "tool_use", "id": "t1", "name": "Bash",
            "input": {"command": "npm publish --tag next", "description": "Publish"}},
        {"type": "tool_use", "id": "t2", "name": "mcp__fake__delete_rows",
            "input": {"limit": 3, "table": "users"}}]);
    let record = json!({"type": "assistant", "uuid": "a1", "parentUuid": "u1",
        "message": {"role": "assistant", "model": "claude-opus-5-5", "content": calls}});
    stage.record(FIRST, record);
    let again = stage.step().asks;
    assert_eq!(again.len(), 1);
    assert_eq!((&again[0].id, &again[0].item), (&mcp.id, &"t2".to_string()));
    assert!(again[0].what.is_none());
    let first = bash(&stage);
    assert_eq!((first.item.as_str(), first.what), ("t1", None));
}

#[test]
fn 要批准的是哪一条_命令比全文_改文件比路径和改的几行_工具比参数() {
    use super::talk::subject;
    use fr_core::agent::{EditOp, FileEdit, Hunk, Item, ItemStatus, ToolClass};
    use fr_plugin::proto::AskView;
    let item = |id: &str, body: Body| Item {
        id: id.into(),
        status: ItemStatus::Running,
        body,
        ..Item::default()
    };
    let command = |text: &str| Body::Command {
        command: text.into(),
        cwd: String::new(),
        detail: String::new(),
        output: String::new(),
        exit: None,
        background: false,
    };
    let edit = |path: &str, line: &str| Body::Edit {
        files: vec![FileEdit::new(
            path,
            EditOp::Update,
            vec![Hunk {
                old_start: 1,
                new_start: 1,
                lines: vec![" same".into(), format!("+{line}")],
            }],
        )],
        output: String::new(),
    };
    let tool = |name: &str, input: &str| Body::Tool {
        class: ToolClass::Mcp,
        name: name.into(),
        target: String::new(),
        detail: String::new(),
        input: input.into(),
        output: String::new(),
        images: Vec::new(),
        sub: None,
    };
    let items = [
        item("c1", command("git push\n  origin main")),
        item("e1", edit("/work/src/a.rs", "let a = 1;")),
        item("e2", edit("/work/src/a.rs", "let b = 2;")),
        item(
            "m1",
            tool("mcp__my-db__drop_rows", "{\"table\": \"users\", \"n\": 3}"),
        ),
        item(
            "m2",
            tool(
                "mcp__my-db__drop_rows",
                "{\"where\": {\"any\": [1, {\"b\": \"x\\ny\"}]}, \"why\": \"one\\ntwo\"}",
            ),
        ),
        item(
            "a1",
            Body::Tool {
                class: ToolClass::Agent,
                name: "Agent".into(),
                target: "Look around".into(),
                detail: String::new(),
                input: String::new(),
                output: String::new(),
                images: Vec::new(),
                sub: None,
            },
        ),
    ];
    let ask = |about: &str, title: &str, detail: &str, body: &[&str]| AskView {
        kind: "approve".into(),
        complete: true,
        about: about.into(),
        title: title.into(),
        detail: detail.into(),
        body: body.iter().map(|line| line.to_string()).collect(),
        ..AskView::default()
    };
    let which = |view: &AskView| subject(view, &items).0;

    // 折行、缩进不一样也是它
    assert_eq!(
        which(&ask("command", "", "", &["git push origin", "main"])),
        "c1"
    );
    assert_eq!(which(&ask("command", "", "", &["git push origin dev"])), "");
    // 屏幕上省略了一截的：两头对得上，而且只有一条对得上
    assert_eq!(which(&ask("command", "", "", &["git pu…"])), "c1");
    assert_eq!(which(&ask("command", "", "", &["git…", "main"])), "c1");
    assert_eq!(which(&ask("command", "", "", &["git…dev"])), "");
    assert_eq!(which(&ask("command", "", "", &["…main"])), "", "没有开头");
    let twins = [
        item("c1", command("git push origin main")),
        item("c2", command("git push origin dev")),
    ];
    let cut = ask("command", "", "", &["git push…"]);
    assert_eq!(subject(&cut, &twins), (String::new(), None), "说不准");
    // 访问网址：屏幕上没写网址的照提示词认，也只认一条
    let fetch = |target: &str, detail: &str| Body::Tool {
        class: ToolClass::Fetch,
        name: "WebFetch".into(),
        target: target.into(),
        detail: detail.into(),
        input: String::new(),
        output: String::new(),
        images: Vec::new(),
        sub: None,
    };
    let pages = [
        item("w1", fetch("https://a.example/x", "找出价格")),
        item("w2", fetch("https://b.example/y", "找出价格")),
        item("w3", fetch("https://c.example/z", "总结")),
    ];
    let web = |body: &[&str]| subject(&ask("web", "", "", body), &pages).0;
    assert_eq!(web(&["https://b.example/y"]), "w2");
    assert_eq!(web(&["总结"]), "w3");
    assert_eq!(web(&["找出价格"]), "");
    // 同一个文件改两次的，看画着哪几行
    let second = ask("edit", "", "src/a.rs", &["1  same", "2 +let b = 2;"]);
    assert_eq!(which(&second), "e2");
    assert_eq!(which(&ask("edit", "", "src/b.rs", &["1  same"])), "");
    // 参数的先后、写法不一样也是它；别的服务的不是
    let args = ["n: 3", "table: \"users\""];
    assert_eq!(
        which(&ask("tool", "mcp__my-db__Drop Rows", "", &args)),
        "m1"
    );
    assert_eq!(which(&ask("tool", "mcp__other__Drop Rows", "", &args)), "");
    // 值里有换行的，屏幕上另起几行
    let deep = [
        "where:",
        "  │ { any: [1, { b: \"x",
        "  │ y\" }] }",
        "why:",
        "  │ one",
        "  │ two",
    ];
    assert_eq!(
        which(&ask("tool", "mcp__my-db__Drop Rows", "", &deep)),
        "m2"
    );
    // 程序自己的工具照名字认；记录里没有的，照屏幕上的写
    assert_eq!(which(&ask("tool", "Agent", "", &["Look"])), "a1");
    let (_, what) = subject(&ask("tool", "Skill", "", &["review"]), &items);
    assert!(
        matches!(&what, Some(Body::Tool { class: ToolClass::Other, name, input, .. })
            if name == "Skill" && input == "review"),
        "{what:?}"
    );
    // 没读全的、不是批准的不认
    let mut half = ask("command", "", "", &["git push origin main"]);
    half.complete = false;
    assert_eq!(which(&half), "");

    // 插件找来了改动：照它写
    let mut found = ask("edit", "", "", &[]);
    found.files = vec![FileEdit::new("C:\\work\\new.md", EditOp::Add, Vec::new())];
    let (item, what) = subject(&found, &items);
    assert!(item.is_empty());
    assert!(matches!(what, Some(Body::Edit { files, .. }) if files == found.files));
}

#[test]
fn 停在用量上限上_接着说了就不算() {
    let mut stage = Stage::new("limited");
    assert_eq!(stage.talk.limited(), None);
    stage.register(FIRST);
    let idle = [RULE, "❯ ", RULE, "  ⏵⏵ auto mode on (shift+tab to cycle)"];
    let say = |stage: &mut Stage, id: &str, after: Option<&str>| {
        stage.record(
            FIRST,
            json!({"type": "user", "uuid": id, "parentUuid": after,
            "message": {"role": "user", "content": "继续"}}),
        );
    };
    say(&mut stage, "u1", None);
    stage.draw(&idle);
    stage.step();
    assert_eq!(stage.talk.limited(), Some(None));
    let full = |stage: &mut Stage, id: &str, after: &str| {
        stage.record(
            FIRST,
            json!({"type": "assistant", "uuid": id, "parentUuid": after,
            "isApiErrorMessage": true, "message": {"role": "assistant", "model": "<synthetic>",
            "content": [{"type": "text", "text": "You've hit your session limit · resets 5pm"}]}}),
        );
    };
    full(&mut stage, "e1", "u1");
    stage.step();
    let first = stage.talk.limited().unwrap().unwrap();
    assert_eq!(first.resets, None);
    // 会话列表里带着；没写什么时候重置的当是 5 小时那一档
    let brief = stage.talk.brief().unwrap();
    assert_eq!(brief.capped, Some(first.at + 5 * 3600));

    say(&mut stage, "u2", Some("e1"));
    stage.step();
    assert_eq!(stage.talk.limited(), Some(None));
    assert_eq!(stage.talk.brief().unwrap().capped, None);
    // 又撞上一次：是另一条
    full(&mut stage, "e2", "u2");
    stage.step();
    assert_ne!(stage.talk.limited().unwrap().unwrap().item, first.item);
}

#[test]
fn 界面认不出一阵才说_认出来就撤_发不出去怪提供方_列表里带着由谁提供() {
    let stage = Stage::new("unseen");
    stage.register(FIRST);
    let input = [
        "",
        RULE,
        "❯ ",
        RULE,
        "  ⏵⏵ auto mode on (shift+tab to cycle)",
    ];
    stage.draw(&input);
    let state = stage.step();
    assert!(!state.info.unseen && !state.info.swap);
    let by = stage.talk.brief().unwrap().by;
    let groups: Vec<&str> = by.iter().map(|one| one.group.as_str()).collect();
    assert_eq!(groups, ["session", "screen"]);
    assert!(by.iter().all(|one| one.builtin && !one.version.is_empty()));

    // 刚认不出（一闪而过）：不说
    stage.draw(&["something new", "that nobody has seen"]);
    assert!(!stage.step().info.unseen);
    stage.talk.age_unseen();
    assert!(stage.step().info.unseen);
    // 这时发话：怪做「画面和操作」的插件（没有别的插件能做，就不给「更换提供方」）
    let err = stage.talk.send("你好").unwrap_err();
    assert!(talk::blamed(&err), "{err:#}");
    assert!(!stage.talk.can_swap());

    stage.draw(&input);
    assert!(!stage.step().info.unseen);
}

#[test]
fn 画面没问出来_屏幕不再变也再问_连着几次越歇越久_有人要用时马上问() {
    let stage = Stage::new("deaf");
    stage.register(FIRST);
    let idle = ["", RULE, "❯ ", RULE, "  ⏵⏵ auto mode on"];
    stage.draw(&idle);
    assert_eq!(stage.step().info.status, Status::Idle);
    // 弹出确认框的那一下没等到：框不会再变，过一会照样认出来
    let ask = [
        RULE,
        " Bash command",
        "",
        "   cargo test",
        "",
        " Do you want to proceed?",
        " ❯ 1. Yes",
        "   2. No",
        "",
        " Esc to cancel · Tab to amend",
    ];
    stage.draw(&ask);
    stage.talk.deafen(5);
    assert!(stage.step().asks.is_empty());
    for wait in [1, 2, 4, 8, 10] {
        // 歇着的时候不问
        assert!(stage.step().asks.is_empty());
        let left = stage.talk.rested().unwrap().as_millis();
        assert!(
            left <= wait * 1000 && left > wait * 1000 - 900,
            "{left} {wait}"
        );
        stage.step();
    }
    assert_eq!(stage.talk.state().info.status, Status::Waiting);
    assert!(stage.talk.rested().is_none());

    // 正歇着时有人发话：马上再问一次
    stage.draw(&["something new"]);
    stage.talk.deafen(1);
    stage.step();
    stage.draw(&ask);
    let err = stage.talk.send("你好").unwrap_err();
    assert!(!talk::blamed(&err), "{err:#}");
    assert!(stage.talk.rested().is_none());
}

/// 渲染这类放到后台的命令：这一轮答完了，命令没跑完以前不算完。
#[test]
fn 后台命令没跑完_答完了也还没完() {
    let mut stage = Stage::new("behind");
    stage.register(FIRST);
    let input = [RULE, "❯ ", RULE, "  ⏵⏵ auto mode on (shift+tab to cycle)"];
    let rows = [
        json!({"type": "user", "uuid": "u1", "parentUuid": null,
            "message": {"role": "user", "content": "渲成片"}}),
        json!({"type": "assistant", "uuid": "a1", "parentUuid": "u1",
            "message": {"role": "assistant", "model": "claude-opus-5-5", "content": [
                {"type": "tool_use", "id": "t1", "name": "Bash",
                 "input": {"command": "npm run build", "run_in_background": true}}]}}),
        json!({"type": "user", "uuid": "r1", "parentUuid": "a1",
            "toolUseResult": {"backgroundTaskId": "b1"}, "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "t1", "content": "running in background"}]}}),
        json!({"type": "assistant", "uuid": "a2", "parentUuid": "r1",
            "message": {"role": "assistant", "model": "claude-opus-5-5", "content": [
                {"type": "text", "text": "正在渲成片"}]}}),
        json!({"type": "system", "subtype": "turn_duration", "uuid": "d1",
            "parentUuid": "a2", "durationMs": 5000}),
    ];
    for row in rows {
        stage.record(FIRST, row);
    }
    stage.draw(&input);
    assert_eq!(stage.step().info.status, Status::Idle);
    assert!(stage.talk.turned().is_some(), "这一轮答完了");
    assert!(stage.talk.behind(), "还在渲");
    assert!(stage.talk.brief().unwrap().jobs);

    let told = "<task-notification>\n<task-id>b1</task-id>\n<tool-use-id>t1</tool-use-id>\n<status>completed</status>\n<summary>好了</summary>\n</task-notification>";
    let rows = [
        json!({"type": "user", "uuid": "n1", "parentUuid": "d1",
            "origin": {"kind": "task-notification"},
            "message": {"role": "user", "content": told}}),
        json!({"type": "assistant", "uuid": "a3", "parentUuid": "n1",
            "message": {"role": "assistant", "model": "claude-opus-5-5", "content": [
                {"type": "text", "text": "渲好了"}]}}),
        json!({"type": "system", "subtype": "turn_duration", "uuid": "d2",
            "parentUuid": "a3", "durationMs": 10}),
    ];
    for row in rows {
        stage.record(FIRST, row);
    }
    assert_eq!(stage.step().info.status, Status::Idle);
    assert!(!stage.talk.behind(), "渲完了");
    assert!(!stage.talk.brief().unwrap().jobs);
}

#[test]
fn 接续_在跑的对话给得出记录的路径_找不到记录的给不出() {
    let mut stage = Stage::new("handoff");
    stage.register(FIRST);
    stage.record(
        FIRST,
        json!({"type": "user", "uuid": "u1", "parentUuid": null,
            "message": {"role": "user", "content": "你好"}}),
    );
    stage.draw(&[
        "",
        RULE,
        "❯ ",
        RULE,
        "  ⏵⏵ auto mode on (shift+tab to cycle)",
    ]);
    stage.step();
    let reference = stage.talk.reference().unwrap();
    assert_eq!(
        (reference.program.as_str(), reference.conversation.as_str()),
        ("claude", FIRST)
    );
    let native = Native::default();
    let found = native.handoff_path(&reference).unwrap();
    assert!(found.path.ends_with(&format!("{FIRST}.jsonl")));
    assert!(std::path::Path::new(&found.path).is_file());
    let mut gone = reference.clone();
    gone.records = json!({ "path": "/nowhere/x.jsonl" });
    assert!(native.handoff_path(&gone).is_err());
    // 没有 agent 实现的程序
    gone.program = "gemini".into();
    assert!(native.handoff_path(&gone).is_err());
    native.stop_all();
}

#[test]
fn 休眠归档的_codex_对话_照起它的命令找到记录() {
    let home = std::env::temp_dir().join(format!("kuaid-native-codex-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let day = home.join("sessions").join("2026").join("12").join("20");
    std::fs::create_dir_all(&day).unwrap();
    let id = "01900000-aaaa-7000-8000-000000000001";
    let line = |kind: &str, payload: serde_json::Value| json!({"timestamp": "2026-12-20T09:00:00.000Z", "type": kind, "payload": payload});
    let lines = [
        line(
            "session_meta",
            json!({"id": id, "cwd": "/work/repo", "source": "cli"}),
        ),
        line(
            "event_msg",
            json!({"type": "task_started", "turn_id": "t1"}),
        ),
        line(
            "event_msg",
            json!({"type": "item_completed", "item": {"type": "UserMessage", "id": "u1",
                "content": [{"type": "text", "text": "你好"}]}}),
        ),
        line(
            "event_msg",
            json!({"type": "item_completed", "item": {"type": "AgentMessage", "id": "m1",
                "content": [{"type": "Text", "text": "你好。"}]}}),
        ),
        line(
            "event_msg",
            json!({"type": "task_complete", "turn_id": "t1", "duration_ms": 900}),
        ),
    ];
    let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
    std::fs::write(
        day.join(format!("rollout-2026-12-20T17-00-00-{id}.jsonl")),
        text,
    )
    .unwrap();

    let native = Native::default();
    let command = format!("CODEX_HOME=\"{}\" codex --no-alt-screen", home.display());
    let reference = native
        .reference("codex", &command, "/work/repo", id)
        .unwrap();
    assert_eq!(reference.origin.config_dir, home.to_string_lossy());
    let page = native.page("t1", &reference, "", 0, 50).unwrap();
    assert_eq!(page.first, 0);
    assert!(matches!(&page.items[0].body, Body::User { text, .. } if text == "你好"));
    assert!(matches!(&page.items[1].body, Body::Assistant { text } if text == "你好。"));
    assert_eq!(page.items.len(), 3);
    // 没有这个会话号的记录
    let other = "01900000-bbbb-7000-8000-000000000002";
    let missing = native
        .reference("codex", &command, "/work/repo", other)
        .unwrap();
    assert!(native.page("t2", &missing, "", 0, 50).is_err());

    // 整段读（定时任务的一次运行、会话里提到的文件）：长的分几页读完，顺序不乱
    let long = "01900000-cccc-7000-8000-000000000003";
    let mut lines = vec![line(
        "session_meta",
        json!({"id": long, "cwd": "/work/repo", "source": "cli"}),
    )];
    for turn in 0..400 {
        lines.push(line(
            "event_msg",
            json!({"type": "task_started", "turn_id": format!("t{turn}")}),
        ));
        lines.push(line(
            "event_msg",
            json!({"type": "item_completed", "item": {"type": "UserMessage", "id": format!("u{turn}"),
                "content": [{"type": "text", "text": format!("第 {turn} 句")}]}}),
        ));
        lines.push(line(
            "event_msg",
            json!({"type": "task_complete", "turn_id": format!("t{turn}"), "duration_ms": 1}),
        ));
    }
    let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
    std::fs::write(
        day.join(format!("rollout-2026-12-20T18-00-00-{long}.jsonl")),
        text,
    )
    .unwrap();
    let all = native
        .items(Program::CODEX, &command, "/work/repo", long)
        .unwrap();
    assert_eq!(all.len(), 800);
    let said: Vec<String> = (all.iter())
        .filter_map(|item| match &item.body {
            Body::User { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect();
    let want: Vec<String> = (0..400).map(|turn| format!("第 {turn} 句")).collect();
    assert_eq!(said, want);
    assert!(
        native
            .items(Program::CODEX, &command, "/work/repo", other)
            .is_err()
    );
    // 没有 agent 实现的程序
    assert!(
        native
            .reference("gemini", "gemini", "/work/repo", "x")
            .is_none()
    );

    native.stop_all();
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn 往回读记录_插件一直说前面还有_读过的那一页又来了就停() {
    use fr_plugin::proto::{RecItem, Records};
    let asked = std::cell::Cell::new(0);
    let page = |head: String, more_before: bool| {
        asked.set(asked.get() + 1);
        Ok(Records {
            items: vec![RecItem::default(); 2],
            head,
            more_before,
            ..Records::default()
        })
    };
    let read = |most, at: &dyn Fn(usize) -> (String, bool)| {
        asked.set(0);
        let next = |_| {
            let (head, more) = at(asked.get());
            page(head, more)
        };
        let (items, _) = super::read_back(|all| all.len() >= most, next).unwrap();
        (items.len(), asked.get())
    };
    // 平常的：三页到头；要得少的够了就停
    let good = |at: usize| ((9 - at).to_string(), at < 2);
    assert_eq!(read(usize::MAX, &good), (6, 3));
    assert_eq!(read(3, &good), (4, 2));
    // 游标不动的：重复的那一页不要
    assert_eq!(read(usize::MAX, &|_| ("7".into(), true)), (2, 2));
    // 游标一直变的：也有个头
    let (_, pages) = read(usize::MAX, &|at| (at.to_string(), true));
    assert_eq!(pages, super::PAGES);
}

#[test]
fn 休眠归档的对话_一页一页往回翻_到头为零_认不得的游标报错() {
    let dir = std::env::temp_dir().join(format!("kuaid-native-page-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{FIRST}.jsonl"));
    // 五轮，每轮三条：一句话、一句回答、一轮结束
    let mut text = String::new();
    let mut parent = serde_json::Value::Null;
    for turn in 0..5 {
        let lines = [
            json!({"type": "user", "uuid": format!("u{turn}"), "parentUuid": parent,
                "message": {"role": "user", "content": format!("第 {turn} 句")}}),
            json!({"type": "assistant", "uuid": format!("a{turn}"), "parentUuid": format!("u{turn}"),
                "message": {"role": "assistant", "content": [{"type": "text", "text": "好"}]}}),
            json!({"type": "system", "subtype": "turn_duration", "uuid": format!("d{turn}"),
                "parentUuid": format!("a{turn}"), "durationMs": 1000}),
        ];
        for line in lines {
            text.push_str(&format!("{line}\n"));
        }
        parent = format!("d{turn}").into();
    }
    std::fs::write(&path, text).unwrap();
    let reference = Ref {
        program: "claude".into(),
        conversation: FIRST.into(),
        records: json!({ "path": path }),
        ..Ref::default()
    };
    let native = Native::default();
    assert!(native.reads("claude"));
    assert!(native.reads("codex") && native.reads("opencode") && !native.reads("gemini"));

    let said = |page: &History| -> Vec<String> {
        (page.items.iter())
            .filter_map(|item| match &item.body {
                Body::User { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    };
    let last = native.page("t1", &reference, "", 0, 6).unwrap();
    assert_eq!(
        (last.items.len(), said(&last)),
        (6, vec!["第 3 句".to_string(), "第 4 句".into()])
    );
    assert!(last.first > 0);
    let middle = native.page("t1", &reference, "", last.first, 6).unwrap();
    assert_eq!(said(&middle), vec!["第 1 句".to_string(), "第 2 句".into()]);
    assert!(middle.first > 0 && middle.first < last.first);
    let head = native.page("t1", &reference, "", middle.first, 6).unwrap();
    assert_eq!(
        (head.items.len(), said(&head), head.first),
        (3, vec!["第 0 句".to_string()], 0)
    );

    // 一页装得下的：到头了
    assert_eq!(native.page("t2", &reference, "", 0, 50).unwrap().first, 0);
    // 别的终端的游标、没翻过的终端：不认
    assert!(native.page("t2", &reference, "", last.first, 6).is_err());
    // 几端各要各的条数：都接得上，谁也不影响谁
    let other = native.page("t1", &reference, "", 0, 3).unwrap();
    assert_eq!(said(&other), ["第 4 句"]);
    let before = native.page("t1", &reference, "", other.first, 9).unwrap();
    assert_eq!(said(&before), ["第 1 句", "第 2 句", "第 3 句"]);
    let again = native.page("t1", &reference, "", last.first, 6).unwrap();
    assert_eq!((said(&again), again.first), (said(&middle), middle.first));
    // 后面又写了：重新打开以后，原来的游标作废
    let more = json!({"type": "user", "uuid": "u5", "parentUuid": parent,
        "message": {"role": "user", "content": "第 5 句"}});
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    std::io::Write::write_all(&mut file, format!("{more}\n").as_bytes()).unwrap();
    drop(file);
    let newer = native.page("t1", &reference, "", 0, 4).unwrap();
    assert_eq!(said(&newer), ["第 4 句", "第 5 句"]);
    assert!(native.page("t1", &reference, "", middle.first, 6).is_err());
    // 记录没了
    std::fs::remove_file(&path).unwrap();
    assert!(native.page("t1", &reference, "", 0, 6).is_err());

    native.stop_all();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn 记录里写的模型对到清单里的编号() {
    use fr_core::agent::{Caps, Model};
    let caps = Caps {
        models: ["default", "opus", "claude-fable-5-2[1m]", "sonnet"]
            .iter()
            .map(|id| Model {
                id: id.to_string(),
                ..Model::default()
            })
            .collect(),
        ..Caps::default()
    };
    for (recorded, listed) in [
        ("claude-fable-5-2", "claude-fable-5-2[1m]"),
        ("claude-sonnet-5-5", "sonnet"),
        ("claude-opus-5-5", "opus"),
        ("sonnet", "sonnet"),
        // 清单里没有的、还没有清单时：照原样
        ("claude-haiku-5-5", "claude-haiku-5-5"),
        ("", ""),
    ] {
        assert_eq!(talk::listed_model(&caps, recorded), listed);
    }
    assert_eq!(
        talk::listed_model(&Caps::default(), "claude-fable-5-2"),
        "claude-fable-5-2"
    );
}

/// 假的 Claude Code：照写进终端的字节改自己的输入框、状态，重画屏幕。
#[derive(Default)]
struct Mock {
    /// 输入框里的字（一行一项）
    draft: Vec<String>,
    busy: bool,
    asking: bool,
    /// 交上来的话、按的选项
    sent: Vec<String>,
    answered: Vec<char>,
    interrupted: u32,
    /// 干活时按 Esc，头这么多下不停
    stubborn: u32,
    /// 停下时把这些字放回输入框（装作排着的话退了回来）
    back: Option<&'static str>,
    /// 每画一次变一下，装作用户的 mod 画的那一行
    ticks: u32,
    /// 下一次写进来的过这么久才收（装作电脑忙）
    late: Option<Duration>,
    /// 开着这个面板、对话框时，敲的键都过这么久才收
    lag: Option<(&'static str, Duration)>,
    /// 吞掉回车（装作程序没收下）
    deaf: bool,
    /// 接下来几次贴进来的字丢掉最后一个（装作没贴全）
    lossy: usize,
    /// 权限模式转到第几个（Shift+Tab 换下一个）
    mode: usize,
    /// 开着的菜单、面板（`export`、`model`、`effort`）和指着第几项
    overlay: Option<(&'static str, usize)>,
    model: usize,
    effort: usize,
    /// 菜单里选的、面板里生效的（`model:Sonnet:s`）
    chosen: Vec<String>,
    cancelled: u32,
    /// 方向键没反应
    stuck: bool,
    /// 菜单、面板只画得出头两行（装作屏幕太矮）
    cut: bool,
    /// 换成别的模型前再问一句（`switch`），要换成第几个
    confirm: bool,
    /// 「Switch model?」接下来这么多次只画得出开头两行
    half: u32,
    target: usize,
    /// 正在问的提问
    quiz: Option<Quiz>,
    /// 完整的对话记录（Ctrl+O）盖着整个屏幕，按 Esc 关
    record: bool,
    /// 按 Shift+Tab 轮到的几种权限模式；空的是 [`MODES`]
    modes: &'static [&'static str],
    /// 置上就弹出确认框，盖掉别的
    pop: Arc<AtomicBool>,
    /// 轮到这个模式时也弹出确认框（装作正好碰上）
    pop_at: Option<&'static str>,
    /// 轮到这个模式以后按键没反应
    sticks_at: Option<&'static str>,
    /// 轮到过的权限模式
    passed: Vec<&'static str>,
    /// 弹出的确认框过这么久由人答掉
    closes: Option<Duration>,
    asked: Option<Instant>,
    /// 答完确认框，画面换成插件认不出的一屏（[`STRANGE`]）
    lost: bool,
    /// 状态行上写的思考深度（干活时换了，要等下一次请求才变）
    level: Option<&'static str>,
}

/// 插件没见过的一屏。
const STRANGE: [&str; 2] = ["How is it going so far?", "[1] Good  [2] Fine  [0] Skip"];

/// 假程序的提问：一题一页，几题的最后一页问交不交。
#[derive(Default)]
struct Quiz {
    pages: Vec<Page>,
    page: usize,
    at: usize,
}

#[derive(Default)]
struct Page {
    text: &'static str,
    options: Vec<&'static str>,
    /// 多选的：各项勾没勾（末尾一项是自己写的）
    checked: Option<Vec<bool>>,
    own: String,
    answer: Option<String>,
}

impl Quiz {
    fn new(pages: &[(&'static str, bool, &[&'static str])]) -> Option<Quiz> {
        let pages = (pages.iter())
            .map(|(text, multi, options)| Page {
                text,
                options: options.to_vec(),
                checked: multi.then(|| vec![false; options.len() + 1]),
                ..Page::default()
            })
            .collect();
        Some(Quiz {
            pages,
            ..Quiz::default()
        })
    }

    fn lines(&self) -> Vec<String> {
        let mut lines = vec![RULE.to_string()];
        let tab = |page: &Page| match page.answer {
            Some(_) => format!("{} ✔", page.text),
            None => page.text.to_string(),
        };
        lines.push(match self.pages.as_slice() {
            [one] => format!("  Ask · {}", one.text),
            more => {
                let tabs: Vec<String> = more.iter().map(tab).collect();
                format!("  Ask  {}   Submit", tabs.join("   "))
            }
        });
        lines.push(String::new());
        let pointer = |index: usize| match index == self.at {
            true => "  ❯ ",
            false => "    ",
        };
        let Some(page) = self.pages.get(self.page) else {
            lines.extend((self.pages.iter()).map(|page| {
                format!(
                    "  {}:  {}",
                    page.text,
                    page.answer.as_deref().unwrap_or("-")
                )
            }));
            lines.extend([
                String::new(),
                format!("{}1. Submit answers", pointer(0)),
                format!("{}2. Cancel", pointer(1)),
                String::new(),
                "  ↑/↓ to navigate · enter to select · esc to cancel".into(),
            ]);
            return lines;
        };
        lines.push(format!("  Which {}?", page.text));
        let own = match page.own.is_empty() {
            true => "Type something else",
            false => &page.own,
        };
        for (index, name) in page.options.iter().copied().chain([own]).enumerate() {
            let box_ = match page.checked.as_ref().map(|on| on[index]) {
                Some(true) => "[✔] ",
                Some(false) => "[ ] ",
                None => "",
            };
            lines.push(format!("{}{}. {box_}{name}", pointer(index), index + 1));
            if index < page.options.len() {
                lines.push(format!("           About {name}"));
            }
        }
        if page.checked.is_some() {
            lines.push(format!("{}   Submit", pointer(page.options.len() + 1)));
        }
        lines.push(String::new());
        lines.push("  ↑/↓ to navigate · enter to select · esc to cancel".into());
        lines
    }

    /// 按了一个键（`up`、`down`、别的照字符）；问完了返回 true。
    fn key(&mut self, key: &str) -> bool {
        let Some(page) = self.pages.get_mut(self.page) else {
            match key {
                "up" => self.at = 0,
                "down" => self.at = 1,
                "\r" => return true,
                _ => {}
            }
            return false;
        };
        let own = page.options.len();
        let last = own + usize::from(page.checked.is_some());
        match key {
            "up" => self.at = self.at.saturating_sub(1),
            "down" => self.at = (self.at + 1).min(last),
            "\x15" if self.at == own => {
                page.own.clear();
                if let Some(on) = &mut page.checked {
                    on[own] = false;
                }
            }
            "\r" => {
                let picked: Vec<&str> = match &page.checked {
                    // 多选的只有指着「交」时回车才交
                    Some(_) if self.at != last => return false,
                    Some(on) => (page
                        .options
                        .iter()
                        .copied()
                        .chain([page.own.as_str()])
                        .zip(on))
                    .filter(|(_, on)| **on)
                    .map(|(name, _)| name)
                    .collect(),
                    None if self.at == own => vec![page.own.as_str()],
                    None => vec![page.options[self.at]],
                };
                page.answer = Some(picked.join(","));
                self.page += 1;
                self.at = 0;
                return self.pages.len() == 1;
            }
            " " if self.at < own => {
                if let Some(on) = &mut page.checked {
                    on[self.at] = !on[self.at];
                }
            }
            key if self.at == own && !key.starts_with(char::is_control) => {
                page.own.push_str(key);
                if let Some(on) = &mut page.checked {
                    on[own] = true;
                }
            }
            _ => {}
        }
        false
    }
}

const TEACH: [&str; 3] = ["Yes", "Not now", "Don't show again"];
const EXPORTS: [&str; 2] = ["Copy to clipboard", "Save to file"];
const MODELS: [&str; 3] = ["Default (recommended)", "Fable", "Sonnet"];
/// 思考深度的各档，和滑条上 `▲` 画在第几格
const EFFORTS: [(&str, usize); 3] = [("low", 1), ("medium", 10), ("high", 19)];

/// 假程序的权限模式，照 Shift+Tab 轮换的次序。
const MODES: [&str; 3] = ["auto mode on", "accept edits on", "plan mode on"];

/// 这次运行有「完全访问」时的次序。
const MODES_FULL: [&str; 5] = [
    "default",
    "accept edits on",
    "plan mode on",
    "bypass permissions on",
    "auto mode on",
];

impl Mock {
    fn modes(&self) -> &'static [&'static str] {
        match self.modes.is_empty() {
            true => &MODES,
            false => self.modes,
        }
    }

    fn mode(&self) -> &'static str {
        self.modes()[self.mode]
    }

    fn typed(&mut self, bytes: &[u8]) {
        let text = String::from_utf8_lossy(bytes).into_owned();
        let mut rest = text.as_str();
        while !rest.is_empty() {
            if let Some(after) = rest.strip_prefix("\x1b[Z") {
                rest = after;
                if self.asking || self.stuck || self.sticks_at == Some(self.mode()) {
                    continue;
                }
                self.mode = (self.mode + 1) % self.modes().len();
                self.passed.push(self.mode());
                self.asking |= self.pop_at == Some(self.mode());
                continue;
            }
            if let Some(after) = rest.strip_prefix("\x1b[200~") {
                let (pasted, tail) = after.split_once("\x1b[201~").unwrap();
                let cut = pasted.char_indices().last().map_or(0, |(at, _)| at);
                let pasted = match self.lossy {
                    0 => pasted,
                    _ => &pasted[..cut],
                };
                self.lossy = self.lossy.saturating_sub(1);
                // 键盘归上面的框
                if matches!(self.overlay, Some(("share", _))) {
                    rest = tail;
                    continue;
                }
                let mut lines = pasted.split(['\r', '\n']).map(str::to_string);
                match self.draft.last_mut() {
                    Some(last) => last.push_str(&lines.next().unwrap()),
                    None => self.draft.push(lines.next().unwrap()),
                }
                self.draft.extend(lines);
                rest = tail;
                continue;
            }
            // 方向键：只有菜单、面板开着时管用
            let arrow = [("A", -1), ("B", 1), ("D", -1), ("C", 1)]
                .iter()
                .find_map(|(last, by)| {
                    let after =
                        (rest.strip_prefix("\x1b[")).or_else(|| rest.strip_prefix("\x1bO"))?;
                    Some((*last, *by, after.strip_prefix(last)?))
                });
            if let Some((last, by, after)) = arrow {
                rest = after;
                if let Some(quiz) = &mut self.quiz {
                    quiz.key(if by < 0 { "up" } else { "down" });
                    continue;
                }
                if let (Some((kind, at)), false) = (self.overlay, self.stuck) {
                    let (len, sideways) = match kind {
                        "export" => (EXPORTS.len(), false),
                        "switch" => (2, false),
                        "teach" => (TEACH.len(), false),
                        "share" => (TEACH.len(), true),
                        "odd" => (EXPORTS.len(), false),
                        "model" => (MODELS.len(), false),
                        _ => (EFFORTS.len(), true),
                    };
                    if sideways == matches!(last, "C" | "D") {
                        let to = (at as i32 + by).clamp(0, len as i32 - 1) as usize;
                        self.overlay = Some((kind, to));
                    }
                }
                continue;
            }
            let key = rest.chars().next().unwrap();
            rest = &rest[key.len_utf8()..];
            if self.record {
                self.record = key != '\x1b';
                continue;
            }
            if let Some(quiz) = &mut self.quiz {
                if key == '\x1b' {
                    self.cancelled += 1;
                    self.quiz = None;
                } else if quiz.key(&key.to_string()) {
                    self.chosen = (quiz.pages.iter())
                        .map(|page| page.answer.clone().unwrap_or_default())
                        .collect();
                    self.quiz = None;
                }
                continue;
            }
            if let Some((kind, at)) = self.overlay {
                match (kind, key) {
                    ("model", 's' | '\r') if self.confirm && at != self.model => {
                        self.target = at;
                        self.overlay = Some(("switch", 0));
                        continue;
                    }
                    ("switch", '\r') if at == 0 => {
                        self.model = self.target;
                        self.chosen
                            .push(format!("switched:{}", MODELS[self.target]));
                    }
                    // 不换、Esc：回到选模型的面板
                    ("switch", '\r' | '\x1b') => {
                        self.overlay = Some(("model", self.model));
                        continue;
                    }
                    ("config", '\x1b') if at == 0 => {
                        self.overlay = Some(("config", 1));
                        continue;
                    }
                    (_, '\x1b') => self.cancelled += 1,
                    ("export", '\r') => self.chosen.push(EXPORTS[at].to_string()),
                    ("teach" | "share", '\r') => self.chosen.push(TEACH[at].to_string()),
                    ("odd", '\r') => self.chosen.push(EXPORTS[at].to_string()),
                    ("model", 's' | '\r') => {
                        self.model = at;
                        self.chosen
                            .push(format!("model:{}:{}", MODELS[at], key.escape_default()));
                    }
                    // 最高那一档只有回车
                    ("effort", 's') if at == EFFORTS.len() - 1 => continue,
                    ("effort", 's' | '\r') => {
                        self.effort = at;
                        self.chosen.push(format!(
                            "effort:{}:{}",
                            EFFORTS[at].0,
                            key.escape_default()
                        ));
                    }
                    _ => continue,
                }
                self.overlay = None;
                continue;
            }
            match key {
                // Ctrl+U：这一行有字清这一行，没字删掉这一行
                '\x15' => match self.draft.last_mut() {
                    Some(last) if !last.is_empty() => last.clear(),
                    Some(_) => drop(self.draft.pop()),
                    None => {}
                },
                '\r' if self.deaf => {}
                // 干活时这两条照样马上开面板，别的命令排着
                '\r' if !self.asking
                    && (!self.busy
                        || matches!(self.draft.join("\n").as_str(), "/model" | "/effort"))
                    && self.draft.len() == 1
                    && self.draft[0].starts_with('/') =>
                {
                    self.overlay = match self.draft[0].as_str() {
                        "/export" => Some(("export", 0)),
                        "/model" => Some(("model", self.model)),
                        "/effort" => Some(("effort", self.effort)),
                        _ => None,
                    };
                    self.draft.clear();
                }
                '\r' if !self.asking => {
                    let said = self.draft.join("\n");
                    if !said.is_empty() {
                        self.sent.push(said);
                        self.busy = true;
                    }
                    self.draft.clear();
                }
                '\x1b' if self.asking => {
                    self.answered.push(key);
                    self.asking = false;
                }
                '\x1b' if self.busy => {
                    self.interrupted += 1;
                    self.busy = self.stubborn > 0;
                    self.stubborn = self.stubborn.saturating_sub(1);
                    if !self.busy
                        && let Some(back) = self.back.take()
                    {
                        self.draft.extend(back.lines().map(str::to_string));
                    }
                }
                '1'..='9' if self.asking => {
                    self.answered.push(key);
                    self.asking = false;
                }
                other if !other.is_control() && !self.asking => match self.draft.last_mut() {
                    Some(last) => last.push(other),
                    None => self.draft.push(other.to_string()),
                },
                _ => {}
            }
        }
    }

    fn lines(&mut self) -> Vec<String> {
        self.ticks += 1;
        if self.pop.swap(false, Ordering::SeqCst) {
            (self.asking, self.record) = (true, false);
            (self.quiz, self.overlay) = (None, None);
        }
        if self.asking
            && let Some(closes) = self.closes
            && self.asked.get_or_insert_with(Instant::now).elapsed() >= closes
        {
            (self.asking, self.asked) = (false, None);
        }
        if self.lost && !self.asking {
            return STRANGE.map(String::from).to_vec();
        }
        let mut lines = vec!["● 好".to_string(), String::new()];
        if self.record {
            let hint = "ctrl+o to toggle · ↑/↓ to scroll · ? for shortcuts";
            let waiting = if self.asking {
                "dialog waiting · "
            } else {
                ""
            };
            lines.push(RULE.to_string());
            lines.push(format!(
                "  {waiting}Showing detailed transcript · {hint}   verbose"
            ));
            return lines;
        }
        if let Some(quiz) = &self.quiz {
            lines.extend(quiz.lines());
            return lines;
        }
        // 画在输入框上方，输入框还在
        if let Some(("teach", at)) = self.overlay {
            lines.push("─".repeat(100));
            lines.extend(["  Teach auto mode about your environment?", ""].map(String::from));
            lines.extend((TEACH.iter().enumerate()).map(|(index, name)| {
                let pointer = if index == at { "❯" } else { " " };
                format!("  {pointer} {}. {name}", index + 1)
            }));
            lines.extend(["", "  enter to confirm · esc to cancel"].map(String::from));
        } else if let Some(("share", at)) = self.overlay {
            // 横着排的，底下只写着按键
            let one = |(index, name): (usize, &&str)| match index == at {
                true => format!("[ {name} ]"),
                false => format!("  {name}  "),
            };
            let line: Vec<String> = TEACH.iter().enumerate().map(one).collect();
            lines.extend(["  Help improve this feature?".into(), String::new()]);
            lines.push(format!("  {}", line.join(" ")));
            lines.extend([String::new(), "  ←/→ · enter".into()]);
        } else if let Some((kind, at)) = self.overlay {
            let pointer = |index: usize| match index == at {
                true => "❯ ",
                false => "  ",
            };
            lines.push(RULE.to_string());
            match kind {
                // 没见过的提示
                "odd" => {
                    lines.extend(["  Where to?".to_string(), String::new()]);
                    lines.extend(
                        (EXPORTS.iter().enumerate())
                            .map(|(index, name)| format!("  {}{name}", pointer(index))),
                    );
                    lines.extend([String::new(), "  press enter to go on".to_string()]);
                }
                "export" => {
                    lines.extend(["  Export conversation".to_string(), String::new()]);
                    lines.extend((EXPORTS.iter().enumerate()).map(|(index, name)| {
                        format!("  {}{name:<17}  About {index}", pointer(index))
                    }));
                    lines.push(String::new());
                    lines.push("  ↑/↓ to navigate · enter to select · esc to cancel".into());
                }
                // 设置：先离开搜索，再按一次才关
                "config" => lines.extend(
                    [
                        "  Settings  Status   Config   Usage   Stats",
                        "",
                        "  ⌕ Search settings…",
                        "",
                        "  ❯ Auto-compact                                on",
                        "    Verbose output                              off",
                        "",
                        match at {
                            0 => "  ↓ to navigate · ↑ to switch tabs · esc to go back",
                            _ => "  ↑/↓ to navigate · space to toggle · / to search · esc to close",
                        },
                    ]
                    .map(str::to_string),
                ),
                "switch" => {
                    lines.extend([
                        "  Switch model?".to_string(),
                        "  The full history gets re-read.".to_string(),
                        String::new(),
                    ]);
                    if self.half > 0 {
                        self.half -= 1;
                        return lines;
                    }
                    lines.extend([
                        format!("  {}1. Yes, switch to {}", pointer(0), MODELS[self.target]),
                        format!("  {}2. No, go back", pointer(1)),
                        String::new(),
                        "  enter to confirm · esc to cancel".to_string(),
                    ]);
                }
                "model" => {
                    lines.extend([
                        "  Select model".to_string(),
                        "  Your pick is the default for new sessions.".to_string(),
                        String::new(),
                    ]);
                    lines.extend((MODELS.iter().enumerate()).map(|(index, name)| {
                        let tick = match index == self.model {
                            true => " ✔",
                            false => "",
                        };
                        let name = format!("{name}{tick}");
                        format!(
                            "  {}{}. {name:<24}  Model {index}",
                            pointer(index),
                            index + 1
                        )
                    }));
                    lines.extend([
                        String::new(),
                        "  ● High effort ←/→ to adjust".to_string(),
                        String::new(),
                        "  ↑/↓ to navigate · s to use this session only · enter to save · esc to cancel"
                            .to_string(),
                    ]);
                }
                _ => {
                    let line: String = (0..22)
                        .map(|col| match col == EFFORTS[at].1 {
                            true => '▲',
                            false => '─',
                        })
                        .collect();
                    lines.extend([
                        "  Effort".to_string(),
                        String::new(),
                        format!("      {line}      Ultracode  off"),
                        "      low     medium     high      tab to toggle".to_string(),
                        String::new(),
                        match at == EFFORTS.len() - 1 {
                            true => "  ←/→ to adjust · enter to use this session only · esc to cancel",
                            false => "  ←/→ to adjust · s to use this session only · enter to save · esc to cancel",
                        }
                        .to_string(),
                    ]);
                }
            }
            if self.cut {
                lines.truncate(5);
            }
            return lines;
        }
        if self.asking {
            lines.extend(
                [
                    RULE,
                    " Bash command",
                    "",
                    "   cargo test",
                    "",
                    " Do you want to proceed?",
                    " ❯ 1. Yes",
                    "   2. No",
                    "",
                    " Esc to cancel · Tab to amend",
                ]
                .map(str::to_string),
            );
            return lines;
        }
        if self.busy {
            lines.push(format!("✻ Working… ({}s · ↓ 10 tokens)", self.ticks));
        }
        lines.push(format!("Model X · {} tok/s · 5h 10%", self.ticks));
        lines.push(String::new());
        lines.push(RULE.to_string());
        match self.draft.split_first() {
            None => lines.push("❯ ".to_string()),
            Some((first, more)) => {
                lines.push(format!("❯ {first}"));
                lines.extend(more.iter().map(|line| format!("  {line}")));
            }
        }
        lines.push(RULE.to_string());
        lines.push(match (self.busy, self.mode()) {
            (true, "default") => "  esc to interrupt".to_string(),
            (false, "default") => "  ? for shortcuts".to_string(),
            (true, mode) => format!("  ⏵⏵ {mode} · esc to interrupt"),
            (false, mode) => format!("  ⏵⏵ {mode} (shift+tab to cycle)"),
        });
        if let Some(level) = self.level {
            lines
                .last_mut()
                .unwrap()
                .push_str(&format!("    ◉ {level} · /effort"));
        }
        lines
    }
}

impl Stage {
    /// 屏幕照假程序现在的样子画（开着括号粘贴）。
    fn show(&self, program: &mut Mock) {
        let text = format!("\x1b[?2004h\x1b[2J\x1b[H{}", program.lines().join("\r\n"));
        self.session.output(text.as_bytes());
    }

    /// 做一个动作；它写进终端的字节交给假程序，假程序照着重画，直到动作做完。
    fn act<T: Send + 'static>(
        &self,
        program: &mut Mock,
        action: impl FnOnce(&Talk) -> T + Send + 'static,
    ) -> T {
        let talk = self.talk.clone();
        let doing = std::thread::spawn(move || action(&talk));
        let (mut held, mut since) = (Vec::new(), Instant::now());
        loop {
            let done = doing.is_finished();
            let bytes = std::mem::take(&mut *self.fake.written.lock().unwrap());
            if held.is_empty() && !bytes.is_empty() {
                since = Instant::now();
            }
            held.extend(bytes);
            let lag =
                (program.lag).filter(|(kind, _)| program.overlay.is_some_and(|on| on.0 == *kind));
            let late = program.late.or(lag.map(|(_, lag)| lag));
            if !held.is_empty() && late.is_none_or(|late| since.elapsed() >= late) {
                program.late = None;
                program.typed(&std::mem::take(&mut held));
            }
            // 没人写时也重画：mod 画的那一行、转圈的计时一直在变
            self.show(program);
            if done {
                return doing.join().unwrap();
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    }
}

#[test]
fn 发话_打断_回答_照屏幕上的判断往终端里写() {
    let stage = Stage::new("act");
    let mut program = Mock::default();
    stage.register(FIRST);
    stage.show(&mut program);
    assert_eq!(stage.step().info.status, Status::Idle);
    stage.fake.written.lock().unwrap().clear();

    // 输入框空着：贴进去、核对、回车
    stage
        .act(&mut program, |talk| talk.send("跑一下测试"))
        .unwrap();
    assert_eq!(program.sent, ["跑一下测试"]);
    assert!(program.draft.is_empty());

    // 干活时：闲着才能做的不受影响，发的话照样交给程序（它自己排着）；能打断
    assert!(program.busy);
    stage
        .act(&mut program, |talk| talk.send("第二句\n分两行"))
        .unwrap();
    assert_eq!(program.sent[1], "第二句\n分两行");
    stage.act(&mut program, |talk| talk.interrupt()).unwrap();
    assert_eq!((program.interrupted, program.busy), (1, false));
    // 没在干活：不按
    let idle = stage.act(&mut program, |talk| talk.interrupt());
    assert!(idle.is_err());
    assert_eq!(program.interrupted, 1);
    // 按一下没停的再按；怎么按都不停的报错，不当成停了
    (program.busy, program.stubborn) = (true, 1);
    stage.show(&mut program);
    stage.act(&mut program, |talk| talk.interrupt()).unwrap();
    assert_eq!((program.interrupted, program.busy), (3, false));
    (program.busy, program.stubborn) = (true, 99);
    stage.show(&mut program);
    let going = stage.act(&mut program, |talk| talk.interrupt());
    assert_eq!(going.unwrap_err().to_string(), "程序未停止，请到终端查看");
    assert_eq!((program.interrupted, program.busy), (6, true));
    (program.busy, program.stubborn, program.interrupted) = (false, 0, 1);
    stage.show(&mut program);

    // 终端输入框里有没发的字（三行）：清掉再发，不拼在后面
    program.draft = vec!["敲了一半".into(), "第二行".into(), "第三行".into()];
    stage.show(&mut program);
    stage
        .act(&mut program, |talk| talk.send("对话框里的这一句"))
        .unwrap();
    assert_eq!(program.sent[2], "对话框里的这一句");
    program.busy = false;

    // 末尾是 0～3 的补一个空格：不会被满意度调查收去当评分
    stage.act(&mut program, |talk| talk.send("选 2")).unwrap();
    assert_eq!(program.sent.pop().unwrap(), "选 2 ");
    program.busy = false;
    stage.show(&mut program);

    // 程序没收下回车：字留在框里，报「未能确认已发送」，不再按
    program.deaf = true;
    let unsure = stage.act(&mut program, |talk| talk.send("没收下的"));
    assert!(unsure.is_err());
    assert_eq!(
        (program.sent.len(), program.draft.join("")),
        (3, "没收下的".into())
    );
    program.deaf = false;
    program.draft.clear();

    // 电脑忙，程序过了好一会儿才收：接着等，不把话丢在框里
    program.late = Some(Duration::from_secs(4));
    stage
        .act(&mut program, |talk| talk.send("晚一点才收下"))
        .unwrap();
    assert_eq!(program.sent[3], "晚一点才收下");
    program.busy = false;

    // 贴进去的和交的不一样：清掉再贴一次，还不一样就不按回车
    program.lossy = 1;
    stage
        .act(&mut program, |talk| talk.send("头一次没贴全"))
        .unwrap();
    assert_eq!(program.sent.pop().unwrap(), "头一次没贴全");
    program.busy = false;
    stage.show(&mut program);
    program.lossy = 2;
    let garbled = stage.act(&mut program, |talk| talk.send("没贴全的"));
    assert!(garbled.is_err());
    assert_eq!(
        (program.sent.len(), program.draft.join("")),
        (4, "没贴全".into())
    );
    program.draft.clear();
    stage.show(&mut program);

    // 权限模式：按轮换的键，按到是要的那个为止；转一圈没有的不再按
    stage
        .act(&mut program, |talk| talk.set_mode("plan"))
        .unwrap();
    assert_eq!(program.mode(), "plan mode on");
    assert_eq!(stage.step().info.mode, "plan");
    assert!(
        stage
            .act(&mut program, |talk| talk.set_mode("full"))
            .is_err()
    );
    assert_eq!(program.mode(), "plan mode on");
    stage
        .act(&mut program, |talk| talk.set_mode("auto"))
        .unwrap();
    assert_eq!(program.mode(), "auto mode on");

    // 确认框：发话、打断都不写；回答照选项的键写，过期的编号、没有的选项不写
    program.asking = true;
    stage.show(&mut program);
    let state = stage.step();
    assert_eq!(state.info.status, Status::Waiting);
    let ask = state.asks[0].id.clone();
    let before = program.sent.len();
    assert!(
        stage
            .act(&mut program, |talk| talk.send("这时发话"))
            .is_err()
    );
    assert!(stage.act(&mut program, |talk| talk.interrupt()).is_err());
    assert!(
        stage
            .act(&mut program, |talk| talk.answer("q99", "allow", "", &[]))
            .is_err()
    );
    let asked = ask.clone();
    assert!(
        stage
            .act(&mut program, move |talk| talk.answer(
                &asked,
                "nope",
                "",
                &[]
            ))
            .is_err()
    );
    assert_eq!((program.sent.len(), program.asking), (before, true));
    assert!(program.answered.is_empty());
    stage
        .act(&mut program, move |talk| talk.answer(&ask, "deny", "", &[]))
        .unwrap();
    assert_eq!(
        (program.answered.as_slice(), program.asking),
        (&['2'][..], false)
    );
    assert!(stage.step().asks.is_empty());
}

#[test]
fn 答完以后画面认不出_不留着卡片_其实还在的再给一张() {
    let stage = Stage::new("lost");
    let mut program = Mock {
        asking: true,
        lost: true,
        ..Mock::default()
    };
    stage.register(FIRST);
    stage.show(&mut program);
    let ask = stage.step().asks[0].id.clone();
    // 没答、画面变得认不出：说不准还在不在，留着
    stage.draw(&STRANGE);
    assert_eq!(stage.step().asks[0].id, ask);
    stage.show(&mut program);
    assert_eq!(stage.step().asks[0].id, ask);

    let asked = ask.clone();
    stage
        .act(&mut program, move |talk| {
            talk.answer(&asked, "deny", "", &[])
        })
        .unwrap();
    assert_eq!(program.answered, ['2']);
    let state = stage.step();
    assert!(state.asks.is_empty(), "{:?}", state.asks);
    assert_eq!(state.info.status, Status::Idle);

    program.asking = true;
    stage.show(&mut program);
    let state = stage.step();
    assert_eq!(state.info.status, Status::Waiting);
    assert_ne!(state.asks[0].id, ask);
}

#[test]
fn 换程序前_正在发的话发完() {
    let stage = Stage::new("halt");
    let mut program = Mock::default();
    stage.register(FIRST);
    stage.show(&mut program);
    stage.step();
    // 正要写的时候要换程序：等它发完
    let (halted, turn) = std::sync::mpsc::channel();
    let (early, registry) = (Arc::new(AtomicBool::new(false)), stage.registry.clone());
    let seen = early.clone();
    stage.talk.disturb_after(0, move || {
        let (tell, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let done = registry.starts().halt(Duration::from_secs(20));
            let _ = tell.send(());
            halted.send(done).unwrap();
        });
        let now = told.recv_timeout(Duration::from_millis(200));
        seen.store(now.is_ok(), Ordering::SeqCst);
    });
    stage
        .act(&mut program, |talk| talk.send("跑一下测试"))
        .unwrap();
    assert_eq!(program.sent, ["跑一下测试"]);
    assert!(turn.recv_timeout(Duration::from_secs(20)).unwrap());
    assert!(!early.load(Ordering::SeqCst), "没等它发完");
    // 停手以后来的一个键也不写，没换成再接着
    stage.fake.written.lock().unwrap().clear();
    let (registry, fake) = (stage.registry.clone(), stage.fake.clone());
    let going = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        let wrote = fake.written.lock().unwrap().len();
        registry.starts().go();
        wrote
    });
    stage.act(&mut program, |talk| talk.interrupt()).unwrap();
    assert_eq!((going.join().unwrap(), program.interrupted), (0, 1));
}

impl Stage {
    /// 做一个动作，第 `after` 次正要写键的时候弹出确认框。回做成没有、那时有没有写到第 `after` 次。
    fn upset(
        &self,
        program: &mut Mock,
        after: usize,
        action: impl FnOnce(&Talk) -> anyhow::Result<()> + Send + 'static,
    ) -> (anyhow::Result<()>, bool) {
        let (pop, session) = (program.pop.clone(), self.session.clone());
        self.talk.disturb_after(after, move || {
            pop.store(true, Ordering::SeqCst);
            // 画出来了才接着写
            let since = Instant::now();
            while !session.tail_text(usize::MAX).contains("Do you want") {
                assert!(since.elapsed() < Duration::from_secs(10), "没画出来");
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        let done = self.act(program, action);
        (done, !self.talk.undisturbed())
    }
}

/// 看清了到写下去的那一会儿里弹出确认框：一个键也不往里写。
#[test]
fn 正要写键时弹出确认框_不写() {
    let stage = Stage::new("upset");
    stage.register(FIRST);
    type Act = Box<dyn FnOnce(&Talk) -> anyhow::Result<()> + Send>;
    let send = || -> Act { Box::new(|talk| talk.send("跑一下测试")) };
    // 各个动作、做它以前程序是什么样、一共写几次键
    let cases: Vec<(&str, fn(&mut Mock), Box<dyn Fn() -> Act>, usize)> = vec![
        ("发话", |_| {}, Box::new(send), 2),
        (
            "清掉框里的字再发",
            |program| program.draft = vec!["敲了一半".into()],
            Box::new(send),
            3,
        ),
        (
            "先关掉盖着的一屏",
            |program| program.record = true,
            Box::new(send),
            3,
        ),
        (
            "打断",
            |program| program.busy = true,
            Box::new(|| Box::new(|talk| talk.interrupt())),
            1,
        ),
        (
            "换权限模式",
            |_| {},
            Box::new(|| Box::new(|talk| talk.set_mode("plan"))),
            2,
        ),
        // 输入 /model、回车、挪两下、生效
        (
            "换模型",
            |_| {},
            Box::new(|| Box::new(|talk| talk.set_option("model", "sonnet"))),
            5,
        ),
        // 挪一下、确认
        (
            "答单选",
            |program| program.quiz = Quiz::new(&[("color", false, &["Red", "Blue"])]),
            Box::new(|| answering(&["Blue"])),
            2,
        ),
        // 挪、勾，挪到自己写的、写，挪到交、交
        (
            "答多选",
            |program| program.quiz = Quiz::new(&[("extra", true, &["Bag", "Card"])]),
            Box::new(|| answering(&["Card", "a pen"])),
            6,
        ),
    ];
    fn answering(names: &'static [&'static str]) -> Act {
        Box::new(move |talk| {
            let ask = talk.state().asks[0].id.clone();
            let names = vec![names.iter().map(|name| name.to_string()).collect()];
            talk.answer(&ask, "", "", &names).map(drop)
        })
    }
    for (what, set, action, writes) in cases {
        for after in 0..=writes {
            let mut program = Mock::default();
            set(&mut program);
            stage.show(&mut program);
            stage.step();
            stage.fake.written.lock().unwrap().clear();
            let (done, upset) = stage.upset(&mut program, after, action());
            let at = format!("{what}，第 {after} 次");
            assert_eq!(upset, after < writes, "{at}");
            if !upset {
                done.unwrap_or_else(|err| panic!("{at}：{err}"));
                continue;
            }
            let err = done.unwrap_err();
            assert!(program.asking && program.answered.is_empty(), "{at}：{err}");
            assert!(program.sent.is_empty() && program.interrupted == 0, "{at}");
            assert!(program.chosen.is_empty(), "{at}：{:?}", program.chosen);
            assert!(not_ready(&err), "{at}：{err}");
            assert!(!talk::blamed(&err), "{at}：{err}");
        }
    }
}

/// 字写进去了、还没回车就弹出确认框：不算发成，答完再发是整句、只一遍。
#[test]
fn 回车以前弹出确认框_没发成_再发只有一遍() {
    let stage = Stage::new("upset-send");
    stage.register(FIRST);
    let mut program = Mock::default();
    stage.show(&mut program);
    stage.step();
    let (sent, upset) = stage.upset(&mut program, 1, |talk| talk.send("跑一下测试"));
    assert!(upset);
    assert_eq!(sent.unwrap_err().to_string(), "程序正在等待回答");
    assert_eq!(program.draft, ["跑一下测试"]);
    let ask = stage.step().asks[0].id.clone();
    stage
        .act(&mut program, move |talk| {
            talk.answer(&ask, "allow", "", &[])
        })
        .unwrap();
    stage
        .act(&mut program, |talk| talk.send("跑一下测试"))
        .unwrap();
    assert_eq!(program.sent, ["跑一下测试"]);
}

/// 程序停在提问、菜单上时替人写的字会落进去：没有钩子报状态的，照对话认出来的、底下的提示拦。
#[test]
fn 停在提问和菜单上算在忙_认不出的看底下的提示() {
    let stage = Stage::new("posing");
    stage.register(FIRST);
    let busy = || (stage.session.posing(), crate::deliver::busy(&stage.session));
    let mut program = Mock::default();
    stage.show(&mut program);
    stage.step();
    assert_eq!(busy(), (Some(false), false));
    program.asking = true;
    stage.show(&mut program);
    stage.step();
    assert_eq!(busy(), (Some(true), true));
    program.asking = false;
    program.record = true;
    stage.show(&mut program);
    stage.step();
    assert_eq!(busy(), (Some(true), true));
    // 结束了：不照旧的判断拦
    stage.talk.finish();
    assert_eq!(busy(), (None, false));

    let draw = |rows: &[&str]| {
        stage.draw(rows);
        busy()
    };
    let foot = "  enter continue · esc back · ctrl+c quit";
    assert_eq!(draw(&["  Folder access", "› 1. Trust", foot]), (None, true));
    let narrow = [
        "› 1. Trust",
        "  enter continue · esc",
        "  back · ctrl+c quit",
    ];
    assert_eq!(draw(&narrow), (None, true));
    // 别处写着的不算
    assert_eq!(
        draw(&[foot, "", "› ", "", "  ? for shortcuts"]),
        (None, false)
    );
}

/// 新对话的第一个确认框比「认出换了对话」先出来：原来的卡片清掉以后，照屏幕上的重新出一张。
#[test]
fn 换了对话时屏幕上正有确认框_卡片重新出来() {
    let stage = Stage::new("switched");
    stage.register(FIRST);
    let mut program = Mock::default();
    stage.show(&mut program);
    stage.step();
    program.asking = true;
    stage.show(&mut program);
    let old = stage.step().asks[0].id.clone();
    stage.register(SECOND);
    stage.step();
    let state = stage.step();
    assert_eq!(state.info.session, SECOND);
    assert_eq!(state.asks.len(), 1, "{:?}", state.info.status);
    assert_ne!(state.asks[0].id, old);
    let ask = state.asks[0].id.clone();
    stage
        .act(&mut program, move |talk| {
            talk.answer(&ask, "allow", "", &[])
        })
        .unwrap();
    assert!(!program.asking);
}

/// 启动时选的权限模式：看到生效了就不再管，之后不一样的是人自己换的；没生效的留到头一次发话时看。
#[test]
fn 选的权限模式_生效了_人换过的_不再看() {
    let stage = Stage::new("vouch");
    stage.register(FIRST);
    let left = |mode: &str, want: &str| {
        let mode = MODES_FULL.iter().position(|one| *one == mode).unwrap();
        let mut program = Mock {
            modes: &MODES_FULL,
            mode,
            ..Mock::default()
        };
        stage.session.prove(want);
        stage.show(&mut program);
        stage.step();
        stage.session.unproven()
    };
    assert_eq!(left("accept edits on", "edits"), None);
    // 更严的也算
    assert_eq!(left("plan mode on", "edits"), None);
    let kept = left("auto mode on", "supervised");
    assert_eq!(kept.as_deref(), Some("supervised"));

    // 人按了别的键不算，按了轮换的键就是自己换的
    stage.session.fingers(b"\x1b[A");
    assert!(stage.session.unproven().is_some());
    // 等对话连上的这一会儿按的也算
    let native = Native::default();
    let mut eye = native.eye(Program::CLAUDE).unwrap();
    let mut loose = |keys: &[u8]| {
        native.too_loose(&stage.session, Some(&mut eye), || {
            stage.session.fingers(keys);
            stage.session.unproven()
        })
    };
    assert!(loose(b""));
    assert!(!loose(b"\x1b[Z"));
    assert_eq!(stage.session.unproven(), None);
}

/// 官方的轮换次序里「规划」和「自动」之间隔着「完全访问」：干活时不途经它，停着时换不下去的不停在它上面。
#[test]
fn 换权限模式_不在完全访问上停留() {
    let stage = Stage::new("full");
    stage.register(FIRST);
    let at = |mode: &str| MODES_FULL.iter().position(|one| *one == mode).unwrap();
    let start = |mode: &str| {
        let mut program = Mock {
            modes: &MODES_FULL,
            mode: at(mode),
            ..Mock::default()
        };
        stage.show(&mut program);
        stage.step();
        program
    };
    let set = |program: &mut Mock, mode: &'static str| {
        stage.act(program, move |talk| talk.set_mode(mode))
    };
    const FULL: &str = "bypass permissions on";

    // 停着：照样途经它换过去
    stage.talk.set_caps(fake::caps());
    let mut program = start("plan mode on");
    assert!(!stage.step().caps.loose);
    set(&mut program, "supervised").unwrap();
    assert_eq!(program.passed, [FULL, "auto mode on", "default"]);
    // 看见过它的，「规划」的说明要写明仍可能不经询问就动手
    assert!(stage.step().caps.loose);

    // 在干活：要途经它的不换，一个键也不按；不途经的、就是要它的、已经在它上面的照换
    let mut program = start("plan mode on");
    program.busy = true;
    stage.show(&mut program);
    let busy = set(&mut program, "supervised").unwrap_err();
    assert_eq!(busy.to_string(), "程序正在工作，请在本轮结束后更换");
    assert!(program.passed.is_empty());
    set(&mut program, "full").unwrap();
    set(&mut program, "plan").unwrap();
    assert_eq!(program.mode(), "plan mode on");
    let mut program = start("default");
    program.busy = true;
    set(&mut program, "plan").unwrap();
    assert_eq!(program.passed, ["accept edits on", "plan mode on"]);

    // 这个会话没有「完全访问」：看不出来，干活时照样不换
    let mut program = Mock {
        busy: true,
        mode: 2,
        ..Mock::default()
    };
    stage.show(&mut program);
    stage.step();
    assert!(set(&mut program, "supervised").is_err());
    assert!(program.passed.is_empty());

    // 换到它、从它换走时弹出了别的框：等人答完，还停在它上面的接着往前按到不是它为止
    for pop_at in [FULL, "auto mode on"] {
        let mut program = start("plan mode on");
        program.pop_at = Some(pop_at);
        program.closes = Some(Duration::from_secs(1));
        let err = set(&mut program, "supervised").unwrap_err();
        assert_eq!(err.to_string(), "程序正在等待回答");
        assert_eq!(program.mode(), "auto mode on");

        // 一直没答：读不到现在是哪个，写明可能停在它上面
        let mut program = start("plan mode on");
        program.pop_at = Some(pop_at);
        let err = set(&mut program, "supervised").unwrap_err().to_string();
        assert!(err.contains("当前可能为「完全访问」"), "{err}");
        assert!(program.asking && program.answered.is_empty());
    }

    // 停在它上面、按键没反应：写明
    let mut program = start("plan mode on");
    program.sticks_at = Some(FULL);
    let err = set(&mut program, "supervised").unwrap_err().to_string();
    assert!(err.contains("当前为「完全访问」"), "{err}");
}

#[test]
fn 程序的提问_单选多选自己写_几题一起交_不回答() {
    let stage = Stage::new("quiz");
    let mut program = Mock::default();
    stage.register(FIRST);
    stage.show(&mut program);
    stage.step();
    stage.fake.written.lock().unwrap().clear();

    let picks = |names: &[&str]| vec![names.iter().map(|name| name.to_string()).collect()];
    let ask = |program: &mut Mock, pages: &[(&'static str, bool, &[&'static str])]| {
        program.quiz = Quiz::new(pages);
        stage.show(program);
        let state = stage.step();
        assert_eq!(state.info.status, Status::Waiting);
        state.asks[0].clone()
    };
    let answer = |program: &mut Mock, id: String, names: &[&str]| {
        let answers: Vec<Vec<String>> = picks(names);
        stage.act(program, move |talk| talk.answer(&id, "", "", &answers))
    };

    // 单选
    let one = ask(&mut program, &[("color", false, &["Red", "Blue"])]);
    let AskKind::Question { questions } = &one.kind else {
        panic!("{one:?}");
    };
    let question = &questions[0];
    assert_eq!(
        (question.header.as_str(), question.text.as_str()),
        ("color", "Which color?")
    );
    assert!(!question.multi && question.other);
    let shown: Vec<(&str, &str)> = (question.options.iter())
        .map(|one| (one.label.as_str(), one.detail.as_str()))
        .collect();
    assert_eq!(shown, [("Red", "About Red"), ("Blue", "About Blue")]);
    answer(&mut program, one.id, &["Blue"]).unwrap();
    assert_eq!(program.chosen, ["Blue"]);
    assert!(stage.step().asks.is_empty());

    // 自己写：打进程序让人写的那一项，换行写成空格
    let one = ask(&mut program, &[("color", false, &["Red", "Blue"])]);
    answer(&mut program, one.id, &["青 色\n偏蓝"]).unwrap();
    assert_eq!(program.chosen, ["青 色 偏蓝"]);

    // 多选：终端里先勾过、写过的也对上
    program.quiz = Quiz::new(&[("extra", true, &["Bag", "Card", "Box"])]);
    let page = &mut program.quiz.as_mut().unwrap().pages[0];
    page.checked = Some(vec![true, false, false, true]);
    page.own = "old".into();
    stage.show(&mut program);
    let many = stage.step().asks[0].clone();
    assert!(matches!(&many.kind, AskKind::Question { questions } if questions[0].multi));
    answer(&mut program, many.id, &["Box", "Card"]).unwrap();
    assert_eq!(program.chosen, ["Card,Box"]);
    let many = ask(&mut program, &[("extra", true, &["Bag", "Card", "Box"])]);
    answer(&mut program, many.id, &["Bag", "a pen"]).unwrap();
    assert_eq!(program.chosen, ["Bag,a pen"]);

    // 几题：一题一张，答完最后一题一起交
    let first = ask(
        &mut program,
        &[
            ("size", false, &["Small", "Large"]),
            ("extra", true, &["Bag", "Card"]),
        ],
    );
    answer(&mut program, first.id.clone(), &["Large"]).unwrap();
    let state = stage.step();
    let second = state.asks[0].clone();
    assert_ne!(second.id, first.id);
    assert!(matches!(&second.kind, AskKind::Question { questions }
        if questions[0].text == "Which extra?"));
    answer(&mut program, second.id, &["Card"]).unwrap();
    assert_eq!(program.chosen, ["Large", "Card"]);
    assert!(program.quiz.is_none() && stage.step().asks.is_empty());

    // 一样都没选：不回答
    let one = ask(&mut program, &[("color", false, &["Red", "Blue"])]);
    let before = program.cancelled;
    answer(&mut program, one.id, &[]).unwrap();
    assert_eq!(
        (program.cancelled, program.quiz.is_none()),
        (before + 1, true)
    );
}

#[test]
fn 比屏幕高的确认框_从滚出去的行里补全_行数对不上的请人到终端() {
    let stage = Stage::new("tall");
    stage.register(FIRST);
    let draw = |said: usize| {
        let mut lines: Vec<String> = vec!["● Write(big.txt)".into(), String::new(), RULE.into()];
        lines.extend([" Create file".into(), " big.txt".into(), String::new()]);
        let dashed = "╌".repeat(60);
        lines.push(dashed.clone());
        lines.extend((1..=60).map(|n| format!(" {n:>3} line {n}")));
        lines.extend([
            dashed,
            " Do you want to create big.txt?".into(),
            " ❯ 1. Yes".into(),
            "   2. No".into(),
            format!(" ↑ {said} more lines"),
            " tab to amend · esc to cancel".into(),
        ]);
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        stage.draw(&lines);
        // 框一共这么高，屏幕 30 行
        lines.len() - 2 - 30
    };
    let right = draw(0);
    draw(right);
    let state = stage.step();
    let AskKind::Approve {
        title,
        detail,
        choices,
        code,
        ..
    } = &state.asks[0].kind
    else {
        panic!("{:?}", state.asks);
    };
    assert_eq!((title.as_str(), *code), ("Create file · big.txt", true));
    assert!(
        detail.starts_with(" 1 line 1\n") && detail.ends_with("60 line 60"),
        "{detail}"
    );
    assert_eq!(choices.len(), 2);

    // 改过大小、重画时少了一行：看得见的正好是刚才那一份的结尾，用记下的补
    draw(right - 1);
    let state = stage.step();
    assert!(
        matches!(&state.asks[0].kind, AskKind::Approve { code: true, detail, .. }
            if detail.starts_with(" 1 line 1\n") && detail.ends_with("60 line 60")),
        "{:?}",
        state.asks
    );

    // 收回以后又问，滚出去的对不上：不拿半截的给人批
    stage.draw(&["● 好", "", RULE, "❯ ", RULE, "  ⏵⏵ auto mode on"]);
    assert!(stage.step().asks.is_empty());
    draw(right - 5);
    let state = stage.step();
    assert!(
        matches!(&state.asks[0].kind, AskKind::Approve { terminal: true, choices, .. }
            if choices.iter().all(|one| one.kind == ChoiceKind::Cancel)),
        "{:?}",
        state.asks
    );
}

#[test]
fn 确认计划_全文读程序存的文件_对不上的照屏幕() {
    let stage = Stage::new("plan");
    stage.register(FIRST);
    // 名字长到一行放不下
    let name = format!("neat-{}plan.md", "long-".repeat(18));
    let file = stage.dir.join("plans").join(name);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    // 程序自己折的行：折在空格处；路径自己就放不下的顶到头折开（终端 100 列，左右各空一列）
    let path: Vec<char> = file.to_string_lossy().chars().collect();
    let mut foot: Vec<String> = (path.chunks(98))
        .map(|part| format!(" {}", part.iter().collect::<String>()))
        .collect();
    match foot.last_mut().unwrap() {
        last if last.chars().count() < 80 => last.push_str(" · esc to cancel"),
        _ => foot.push(" · esc to cancel".to_string()),
    }
    let plan = |shown: &str| {
        let dashed = "╌".repeat(60);
        let shown = format!(" {shown}");
        let mut lines = vec![
            RULE,
            " Ready to code?",
            " Here is Claude's plan:",
            "",
            &dashed,
            &shown,
            &dashed,
            "",
            RULE,
            " Would you like to proceed?",
            "",
            " ❯ 1. Yes, and auto-accept edits",
            "   2. Yes, manually approve edits",
            "   3. Tell Claude what to change",
            "      shift+tab to approve with this feedback",
            "",
            " ctrl+g to edit in Notepad ·",
        ];
        lines.extend(foot.iter().map(String::as_str));
        stage.draw(&lines);
        let asks = stage.step().asks;
        let AskKind::Plan { text, choices } = asks[0].kind.clone() else {
            panic!("{asks:?}");
        };
        let kinds: Vec<ChoiceKind> = choices.iter().map(|one| one.kind).collect();
        assert_eq!(
            kinds,
            [ChoiceKind::Session, ChoiceKind::Allow, ChoiceKind::Deny]
        );
        text
    };
    std::fs::write(&file, "# 计划\n\n1. 写 **hello.txt**\n").unwrap();
    assert_eq!(plan("1. 写 hello.txt"), "# 计划\n\n1. 写 **hello.txt**");
    // 收回、再出一份：文件还是上一份的不用
    stage.draw(&["● 好", "", RULE, "❯ ", RULE, "  ⏵⏵ auto mode on"]);
    assert!(stage.step().asks.is_empty());
    assert_eq!(plan("1. 写 hey.txt"), "1. 写 hey.txt");
}

/// 备用屏上的程序：终端大小一变就照新的整屏重画（`lines` 给多高的屏幕上画哪几行）。
struct Redrawn {
    stop: Arc<AtomicBool>,
    /// 画过的各个高度
    seen: Arc<Mutex<Vec<u16>>>,
}

impl Redrawn {
    fn new(stage: &Stage, lines: impl Fn(u16) -> Vec<String> + Send + 'static) -> Redrawn {
        let (stop, seen) = (Arc::new(AtomicBool::new(false)), Arc::default());
        let drawn = Redrawn { stop, seen };
        let (stop, seen) = (drawn.stop.clone(), drawn.seen.clone());
        let (session, fake) = (stage.session.clone(), stage.fake.clone());
        std::thread::spawn(move || {
            let mut last = 0;
            while !stop.load(Ordering::SeqCst) {
                let rows = fake.size.lock().unwrap().map_or(30, |size| size.rows);
                if rows != last {
                    last = rows;
                    let text = lines(rows).join("\r\n");
                    session.output(format!("\x1b[?1049h\x1b[2J\x1b[H{text}").as_bytes());
                    seen.lock().unwrap().push(rows);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        drawn.until(1);
        drawn
    }

    fn until(&self, count: usize) {
        let since = Instant::now();
        while self.seen.lock().unwrap().len() < count {
            assert!(since.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn seen(&self) -> Vec<u16> {
        self.seen.lock().unwrap().clone()
    }
}

impl Drop for Redrawn {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

#[test]
fn 计划在框里滚着_临时改高看全文_选项都在屏幕上的答时不改() {
    let stage = Stage::new("scrolls");
    stage.register(FIRST);
    let program = Redrawn::new(&stage, |rows| {
        let mut lines = vec!["❯ go".to_string(), "▔".repeat(99)];
        lines.extend(["  Ready to code?", "", "  Here is Claude's plan:", ""].map(String::from));
        lines.push(format!("  {}", "╌".repeat(96)));
        let room = usize::from(rows) - lines.len() - 13;
        let mut plan: Vec<String> = (1..=40).map(|n| format!("   Step {n}")).collect();
        // 放得下的底下也有一条虚线
        plan.push(format!("  {}", "╌".repeat(96)));
        if plan.len() > room {
            plan.truncate(room);
            let last = plan.last_mut().unwrap();
            *last = format!("{last:<96}↓");
        }
        lines.extend(plan);
        lines.push(format!("  {}", "─".repeat(96)));
        let rest = [
            "   Would you like to proceed?",
            "",
            "   ❯ 1. Yes, and use auto mode",
            "     2. Yes, manually approve edits",
            "     3. Tell Claude what to change",
            "        shift+tab to approve with this feedback",
            "",
            "   ctrl+g to edit in Notepad · ~/no-such-dir/plan.md · esc to cancel",
        ];
        lines.extend(rest.map(String::from));
        lines
    });
    let state = stage.step();
    let AskKind::Plan { text, choices } = state.asks[0].kind.clone() else {
        panic!("{:?}", state.asks);
    };
    assert!(text.contains("Step 1\n") && text.trim_end().ends_with("Step 40"));
    assert_eq!(choices.len(), 3);
    // 改高了几次看全，又改回来
    let looked = program.seen();
    assert_eq!((looked[0], looked.last()), (30, Some(&30)), "{looked:?}");
    assert!(looked.iter().any(|rows| *rows > 60), "{looked:?}");

    // 还是同一个；批准时一直是原来的大小
    let again = stage.step();
    assert_eq!(again.asks[0].id, state.asks[0].id);
    let (talk, id) = (stage.talk.clone(), state.asks[0].id.clone());
    // 指着的就是这一项：一个回车
    let first = choices[0].id.clone();
    let answered = std::thread::spawn(move || talk.answer(&id, &first, "", &[]));
    let since = Instant::now();
    while stage.fake.written.lock().unwrap().is_empty() && since.elapsed().as_secs() < 5 {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!stage.fake.written.lock().unwrap().is_empty());
    assert_eq!(program.seen(), looked);
    drop(program);
    stage.draw(&["● 好", "", RULE, "❯ ", RULE, "  ⏵⏵ auto mode on"]);
    answered.join().unwrap().unwrap();
}

#[test]
fn 屏幕上只有半截的确认框_有人正在敲键时先不出_停手了再看全() {
    let stage = Stage::new("later");
    stage.register(FIRST);
    let program = Redrawn::new(&stage, |rows| {
        let mut lines = vec!["● 好".to_string(), "▔".repeat(99)];
        let text = ["Bash command", "", "  cargo test", "  Run the tests", ""];
        let head: Vec<String> = text.iter().map(|line| format!(" {line}")).collect();
        let ask = [
            " Do you want to proceed?",
            " ❯ 1. Yes",
            "   2. No",
            "",
            " esc to cancel · tab to amend",
        ];
        if rows < 20 {
            let short = [ask[1], " ↑ 7 more lines", ask[4]];
            lines.extend(short.map(String::from));
        } else {
            lines.extend(head);
            lines.extend(ask.map(String::from));
        }
        lines
    });
    let small = crate::term::Size { cols: 100, rows: 9 };
    stage.session.resize(small, None);
    program.until(2);
    std::thread::sleep(Duration::from_millis(100));
    // 刚改过大小：他正在终端里，过一会儿再看
    let state = stage.step();
    assert!(state.asks.is_empty(), "{:?}", state.asks);
    assert_eq!(stage.inspect()["asks"], 0);
    std::thread::sleep(Duration::from_millis(1500));
    let state = stage.step();
    let AskKind::Approve {
        detail, choices, ..
    } = &state.asks[0].kind
    else {
        panic!("{:?}", state.asks);
    };
    assert!(detail.contains("cargo test"), "{detail}");
    assert_eq!(choices.len(), 2);
    assert_eq!(program.seen(), [30, 9, 48, 9]);
}

#[test]
fn 改高看全文_程序分几截画_不当成只能到终端答的() {
    let stage = Stage::new("torn-tall");
    stage.register(FIRST);
    let session = stage.session.clone();
    let program = Redrawn::new(&stage, move |rows| {
        let mut lines = vec!["─".repeat(100), " Bash command".into(), String::new()];
        let foot = " esc to cancel · tab to amend";
        if rows < 20 {
            lines.extend([" ↑ 8 more lines", foot].map(String::from));
            return lines;
        }
        // 上半截、提示行先到，选项还没画出来：几截都认不出是什么
        for blank in ["", "\r\n", "\r\n\r\n"] {
            let half = [lines[1].as_str(), blank, foot].join("\r\n");
            session.output(format!("\x1b[?1049h\x1b[2J\x1b[H{half}").as_bytes());
            std::thread::sleep(Duration::from_millis(120));
        }
        lines.extend([dashed(), " cargo test".into(), dashed()]);
        let ask = [
            " Do you want to proceed?",
            " ❯ 1. Yes",
            "   2. No",
            "",
            foot,
        ];
        lines.extend(ask.map(String::from));
        lines
    });
    let small = crate::term::Size { cols: 100, rows: 9 };
    stage.session.resize(small, None);
    std::thread::sleep(Duration::from_millis(1600));
    let asks = stage.step().asks;
    let AskKind::Approve {
        terminal, choices, ..
    } = &asks[0].kind
    else {
        panic!("{asks:?}");
    };
    assert_eq!((*terminal, choices.len()), (false, 2), "{asks:?}");

    // 答的时候又改高一次，还是分几截画
    std::thread::sleep(Duration::from_millis(100));
    stage.fake.written.lock().unwrap().clear();
    let (talk, id) = (stage.talk.clone(), asks[0].id.clone());
    let answering = std::thread::spawn(move || talk.answer(&id, "allow", "", &[]));
    let since = Instant::now();
    while stage.fake.written.lock().unwrap().is_empty() && !answering.is_finished() {
        assert!(since.elapsed().as_secs() < 5);
        std::thread::sleep(Duration::from_millis(5));
    }
    let written = stage.fake.written.lock().unwrap().clone();
    drop(program);
    stage.draw(&["● 好", "", RULE, "❯ ", RULE, "  ⏵⏵ auto mode on"]);
    answering.join().unwrap().unwrap();
    assert_eq!(written, b"1");
}

#[test]
fn 看全了马上要答_程序没顾上看变矮过_也照新的高度重画() {
    let stage = Stage::new("busy-tall");
    stage.register(FIRST);
    let picture = |rows: u16| {
        let mut lines = vec!["▔".repeat(99)];
        let text = ["Bash command", "", "  cargo test", "  Run the tests", ""];
        lines.extend(text.iter().map(|line| format!(" {line}")));
        let foot = " esc to cancel · tab to amend";
        let ask = [
            " Do you want to proceed?",
            " ❯ 1. Yes",
            "   2. No",
            "",
            foot,
        ];
        lines.extend(ask.map(String::from));
        if rows < 20 {
            lines = [ask[1], " ↑ 7 more lines", foot].map(String::from).into();
        }
        format!("\x1b[?1049h\x1b[2J\x1b[H{}", lines.join("\r\n"))
    };
    let stop = Arc::new(AtomicBool::new(false));
    let (session, fake, stopped) = (stage.session.clone(), stage.fake.clone(), stop.clone());
    let program = std::thread::spawn(move || {
        let rows = || fake.size.lock().unwrap().map_or(30, |size| size.rows);
        let until = |done: &dyn Fn() -> bool| {
            while !stopped.load(Ordering::SeqCst) && !done() {
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let mut last = 0;
        while !stopped.load(Ordering::SeqCst) {
            until(&|| rows() != last);
            last = rows();
            session.output(picture(last).as_bytes());
            // 画完高的忙一阵：改回去过，它看的时候又改高了
            if last > 30 {
                until(&|| rows() < 30);
                until(&|| rows() > 30);
            }
        }
    });
    let small = crate::term::Size { cols: 100, rows: 9 };
    stage.session.resize(small, None);
    std::thread::sleep(Duration::from_millis(1600));
    let asks = stage.step().asks;
    stage.fake.written.lock().unwrap().clear();
    let (talk, id) = (stage.talk.clone(), asks[0].id.clone());
    let answering = std::thread::spawn(move || talk.answer(&id, "allow", "", &[]));
    let since = Instant::now();
    while stage.fake.written.lock().unwrap().is_empty() && !answering.is_finished() {
        assert!(since.elapsed().as_secs() < 8);
        std::thread::sleep(Duration::from_millis(5));
    }
    stop.store(true, Ordering::SeqCst);
    program.join().unwrap();
    stage.draw(&["● 好", "", RULE, "❯ ", RULE, "  ⏵⏵ auto mode on"]);
    answering.join().unwrap().unwrap();
}

/// 全屏的 Claude Code 弹着的确认框：`lines` 是框里的字，框比屏幕高时顶上的滚掉，提示行上面的空行写成滚掉
/// 几行。
fn clipped(lines: Vec<String>, rows: u16) -> Vec<String> {
    let (room, len) = (usize::from(rows), lines.len());
    if len <= room {
        return lines;
    }
    let mut shown = lines[len - room..].to_vec();
    shown[room - 2] = format!(" ↑ {} more lines", len - room);
    shown
}

fn dashed() -> String {
    "╌".repeat(100)
}

#[test]
fn 看全过的确认框_屏幕矮了还照看全的写_隔开的线不混进命令() {
    let mut stage = Stage::new("shrunk");
    stage.register(FIRST);
    stage.record(
        FIRST,
        json!({"type": "user", "uuid": "u1", "parentUuid": null,
        "message": {"role": "user", "content": "看看"}}),
    );
    let program = Redrawn::new(&stage, |rows| {
        let mut lines = vec!["─".repeat(100), " Bash command".into(), " Say hi".into()];
        lines.extend([dashed(), " echo hi > out.txt".into(), dashed()]);
        let rest = [
            " Do you want to proceed?",
            " ❯ 1. Yes",
            "   2. No",
            "",
            " esc to cancel · tab to amend",
        ];
        lines.extend(rest.map(String::from));
        clipped(lines, rows)
    });
    let command = |state: &State| {
        let ask = state.asks.first().unwrap_or_else(|| panic!("{state:?}"));
        match ask.what.as_deref() {
            Some(Body::Command { command, .. }) => (ask.id.clone(), command.clone()),
            other => panic!("{other:?}"),
        }
    };
    let first = command(&stage.step());
    assert_eq!(first.1, "echo hi > out.txt");
    // 顶上依次剩：说明、框住命令的线、命令、底下那条线
    for (at, rows) in [9, 8, 7, 6].into_iter().enumerate() {
        let size = crate::term::Size { cols: 100, rows };
        stage.session.resize(size, None);
        program.until(at + 2);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(command(&stage.step()), first, "{rows}");
    }
    assert_eq!(program.seen(), [30, 9, 8, 7, 6], "看全过的不用再改高");
}

#[test]
fn 换模型程序接着问的_画全了才给人看() {
    let stage = Stage::new("torn-switch");
    let mut program = Mock {
        confirm: true,
        half: 12,
        ..Mock::default()
    };
    stage.register(FIRST);
    stage.show(&mut program);
    assert_eq!(stage.step().info.status, Status::Idle);
    stage
        .act(&mut program, |talk| talk.set_option("model", "sonnet"))
        .unwrap();
    assert_eq!((program.half, program.overlay), (0, Some(("switch", 0))));
    let asks = stage.talk.state().asks;
    let AskKind::Approve { title, choices, .. } = &asks[0].kind else {
        panic!("{asks:?}");
    };
    assert_eq!((title.as_str(), choices.len()), ("Switch model?", 3));
    assert_eq!(asks[0].id, "q1", "没有先给一张别的");
    // 选了「换」才算换成
    let id = asks[0].id.clone();
    stage
        .act(&mut program, move |talk| talk.answer(&id, "o1", "", &[]))
        .unwrap();
    assert_eq!(MODELS[program.model], "Sonnet");
    assert_eq!(stage.step().info.model, "sonnet");
}

#[test]
fn 程序忙着_面板里挪得慢_对话框关得慢_都接着等() {
    let stage = Stage::new("lag");
    let mut program = Mock {
        lag: Some(("model", SLOW_KEYS)),
        ..Mock::default()
    };
    stage.register(FIRST);
    stage.show(&mut program);
    assert_eq!(stage.step().info.status, Status::Idle);
    stage
        .act(&mut program, |talk| talk.set_option("model", "sonnet"))
        .unwrap();
    assert_eq!(program.chosen, ["model:Sonnet:s"]);

    // 按了没动的不急着再按：对话框关了以后，多按的那下会把它正在干的打断
    program.lag = Some(("config", Duration::from_secs(2)));
    program.overlay = Some(("config", 1));
    program.busy = true;
    stage.show(&mut program);
    let id = stage.step().asks[0].id.clone();
    stage
        .act(&mut program, move |talk| {
            talk.answer(&id, "cancel", "", &[])
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(50));
    program.typed(&std::mem::take(&mut *stage.fake.written.lock().unwrap()));
    assert_eq!((program.cancelled, program.interrupted), (1, 0));
}

/// 比「动过没有」等的时间（`act::SHOWN`）长
const SLOW_KEYS: Duration = Duration::from_millis(3400);

/// 一屏分几截到：每截隔 `gap` 毫秒。
fn torn(session: &Arc<Session>, parts: &[Vec<String>], gap: u64) -> std::thread::JoinHandle<()> {
    let (session, parts) = (session.clone(), parts.to_vec());
    std::thread::spawn(move || {
        for part in parts {
            std::thread::sleep(Duration::from_millis(gap));
            session.output(format!("\x1b[2J\x1b[H{}", part.join("\r\n")).as_bytes());
        }
    })
}

#[test]
fn 画到一半的屏幕_不当成换了提问() {
    let mut stage = Stage::new("torn");
    stage.register(FIRST);
    stage.record(
        FIRST,
        json!({"type": "user", "uuid": "u1", "parentUuid": null,
        "message": {"role": "user", "content": "看看"}}),
    );
    let ask = |command: &str| {
        let mut lines = vec!["─".repeat(100), " Bash command".into(), " Say hi".into()];
        lines.extend([dashed(), format!(" {command}"), dashed()]);
        let rest = [
            " Do you want to proceed?",
            " ❯ 1. Yes",
            "   2. No",
            "",
            " esc to cancel · tab to amend",
        ];
        lines.extend(rest.map(String::from));
        lines
    };
    // 上面几行还没画出来：命令成了标题
    let half = |lines: &[String]| [&lines[..1], &lines[4..]].concat();
    let draw = |lines: &[String]| {
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        stage.draw(&lines);
    };
    // 冒出来的时候
    let first = ask("echo hi");
    draw(&half(&first));
    let rest = torn(&stage.session, &[first.clone()], 100);
    let asks = stage.step().asks;
    rest.join().unwrap();
    let title = |ask: &Ask| match &ask.kind {
        AskKind::Approve { title, .. } => title.clone(),
        _ => String::new(),
    };
    assert_eq!((asks.len(), title(&asks[0])), (1, "Bash command".into()));
    assert_eq!(asks[0].id, "q1", "画到一半的没有算过一个");
    // 原样重画一遍、换成下一个
    draw(&half(&first));
    let rest = torn(&stage.session, &[first.clone()], 100);
    assert_eq!(stage.step().asks[0].id, "q1");
    rest.join().unwrap();
    let second = ask("echo again");
    draw(&half(&first));
    let rest = torn(&stage.session, &[half(&second), second.clone()], 100);
    let asks = stage.step().asks;
    rest.join().unwrap();
    assert_eq!(
        (asks[0].id.as_str(), title(&asks[0])),
        ("q2", "Bash command".into())
    );
    // 清掉重画时闪了一下输入框：提问还在
    let input = ["● 好", "", RULE, "❯ ", RULE, "  ⏵⏵ auto mode on"];
    stage.draw(&input);
    let rest = torn(&stage.session, &[second], 100);
    assert_eq!(stage.step().asks[0].id, "q2");
    rest.join().unwrap();
    // 真的答完了、转起圈来一直在画：不等它停
    let busy = |n: usize| {
        let spin = format!("✻ Working… ({n}s · ↓ 10 tokens)");
        let lines = ["● 好", "", &spin, "", RULE, "❯ ", RULE, "  ⏵⏵ auto mode on"];
        lines.map(String::from).to_vec()
    };
    draw(&busy(0));
    let spins: Vec<_> = (1..30).map(busy).collect();
    let rest = torn(&stage.session, &spins, 30);
    let since = Instant::now();
    assert!(stage.step().asks.is_empty());
    assert!(
        since.elapsed() < Duration::from_millis(600),
        "{:?}",
        since.elapsed()
    );
    rest.join().unwrap();
}

#[test]
fn 刚改过大小_程序过一阵才重画_等它画好了再答() {
    let mut stage = Stage::new("late");
    stage.register(FIRST);
    stage.record(
        FIRST,
        json!({"type": "user", "uuid": "u1", "parentUuid": null,
        "message": {"role": "user", "content": "看看"}}),
    );
    let _program = Redrawn::new(&stage, |rows| {
        // 电脑忙着：改矮以后，屏幕上先是原来那一屏裁剩下的
        if rows < 30 {
            std::thread::sleep(Duration::from_millis(800));
        }
        let mut lines = vec!["─".repeat(100), " Bash command".into(), " Say hi".into()];
        lines.extend([dashed(), " echo hi > out.txt".into(), dashed()]);
        let rest = [
            " Do you want to proceed?",
            " ❯ 1. Yes",
            "   2. No",
            "",
            " esc to cancel · tab to amend",
        ];
        lines.extend(rest.map(String::from));
        clipped(lines, rows)
    });
    let id = stage.step().asks[0].id.clone();
    let small = crate::term::Size { cols: 100, rows: 8 };
    stage.session.resize(small, None);
    stage.fake.written.lock().unwrap().clear();
    let talk = stage.talk.clone();
    let answering = std::thread::spawn(move || talk.answer(&id, "allow", "", &[]));
    let since = Instant::now();
    while !answering.is_finished() && since.elapsed().as_secs() < 5 {
        if !stage.fake.written.lock().unwrap().is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(*stage.fake.written.lock().unwrap(), b"1");
    stage.draw(&["● 好", "", RULE, "❯ ", RULE, "  ⏵⏵ auto mode on"]);
    answering.join().unwrap().unwrap();
}

#[test]
fn 同一次调用换了写法_还是同一个提问_不再询问的那项写得不一样了请人重选() {
    let mut stage = Stage::new("reworded");
    stage.register(FIRST);
    let user = json!({"type": "user", "uuid": "u1", "parentUuid": null,
        "message": {"role": "user", "content": "发布"}});
    stage.record(FIRST, user);
    let call = |id: &str, command: &str| json!({"type": "tool_use", "id": id, "name": "Bash", "input": {"command": command}});
    let calls = json!([call("t1", "npm publish"), call("t2", "npm version")]);
    let calls = json!({"type": "assistant", "uuid": "a1", "parentUuid": "u1",
        "message": {"role": "assistant", "model": "claude-opus-5-5", "content": calls}});
    stage.record(FIRST, calls);
    // 要批准的命令、「不再询问」那一项写的
    let shown = Arc::new(Mutex::new(("npm publish", "npm publish commands")));
    let drawing = shown.clone();
    let program = Redrawn::new(&stage, move |rows| {
        let (command, always) = *drawing.lock().unwrap();
        let mut lines = vec!["─".repeat(100), " Bash command".into()];
        lines.extend([dashed(), format!(" {command}"), dashed()]);
        lines.push(" Do you want to proceed?".into());
        lines.push(" ❯ 1. Yes".into());
        lines.push(format!("   2. Yes, and don't ask again for: {always}"));
        lines.extend(["   3. No", "", " esc to cancel · tab to amend"].map(String::from));
        // 太矮的只剩第一项
        if rows < 10 {
            lines = vec![
                lines[6].clone(),
                " ↑ 8 more lines".into(),
                lines[10].clone(),
            ];
        }
        lines
    });
    let redraw = |rows: u16, now: (&'static str, &'static str)| {
        *shown.lock().unwrap() = now;
        let seen = program.seen().len();
        let size = crate::term::Size { cols: 100, rows };
        stage.session.resize(size, None);
        program.until(seen + 1);
        std::thread::sleep(Duration::from_millis(100));
        stage.step()
    };
    let label = |state: &State, id: &str| {
        let AskKind::Approve { choices, .. } = &state.asks[0].kind else {
            panic!("{:?}", state.asks);
        };
        let one = choices.iter().find(|one| one.id == id).unwrap();
        one.label.clone()
    };
    let first = stage.step();
    assert_eq!(first.asks[0].item, "t1");
    assert!(label(&first, "always").ends_with("npm publish commands"));
    // 换了写法：编号不变，各项照新的写
    let again = redraw(28, ("npm publish", "npm publish in ~/work"));
    assert_eq!(again.asks[0].id, first.asks[0].id);
    assert!(label(&again, "always").ends_with("npm publish in ~/work"));

    // 只剩几行：答的时候改高一看，写法又变了。放开的范围不是他看到的，拒绝的照样算
    let small = redraw(8, ("npm publish", "npm publish in ~/work"));
    assert_eq!(small.asks[0].id, first.asks[0].id);
    shown.lock().unwrap().1 = "npm:*";
    let answer = |choice: &'static str| {
        let (talk, id) = (stage.talk.clone(), small.asks[0].id.clone());
        stage.fake.written.lock().unwrap().clear();
        std::thread::spawn(move || talk.answer(&id, choice, "", &[]))
    };
    let refused = answer("always").join().unwrap().unwrap_err();
    assert_eq!(refused.to_string(), "选项已变化，请重新选择");
    assert!(stage.fake.written.lock().unwrap().is_empty());
    let denied = answer("deny");
    let since = Instant::now();
    while stage.fake.written.lock().unwrap().is_empty() && since.elapsed().as_secs() < 5 {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(*stage.fake.written.lock().unwrap(), b"3");
    // 接着问的是下一条命令：另一个提问
    shown.lock().unwrap().0 = "npm version";
    let next = redraw(30, ("npm version", "npm version commands"));
    denied.join().unwrap().unwrap();
    assert_eq!(next.asks[0].item, "t2");
    assert_ne!(next.asks[0].id, first.asks[0].id);
}

#[test]
fn 主屏上的程序_屏幕矮得收起选项_请人到终端_关得掉也不改大小() {
    let stage = Stage::new("main-short");
    stage.register(FIRST);
    let small = crate::term::Size { cols: 100, rows: 9 };
    stage.session.resize(small, None);
    stage.draw(&[
        " write a file",
        "╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
        " echo one two three",
        "╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
        " Do you want to proceed?",
        " ❯ 1. Yes",
        " ↑ 2 more lines",
        " esc to cancel · tab to amend",
    ]);
    // 改过大小的，等它画完
    std::thread::sleep(Duration::from_millis(100));
    let state = stage.step();
    let AskKind::Approve {
        terminal, choices, ..
    } = &state.asks[0].kind
    else {
        panic!("{:?}", state.asks);
    };
    assert_eq!((*terminal, choices.len()), (true, 1));
    let (talk, id) = (stage.talk.clone(), state.asks[0].id.clone());
    stage.fake.written.lock().unwrap().clear();
    let closing = std::thread::spawn(move || talk.answer(&id, "cancel", "", &[]));
    let since = Instant::now();
    while stage.fake.written.lock().unwrap().is_empty() && since.elapsed().as_secs() < 5 {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(*stage.fake.written.lock().unwrap(), b"\x1b");
    assert_eq!(*stage.fake.size.lock().unwrap(), Some(small));
    stage.draw(&["● 好", "", RULE, "❯ ", RULE, "  ⏵⏵ auto mode on"]);
    closing.join().unwrap().unwrap();
    assert!(stage.step().asks.is_empty());
}

#[test]
fn 人自己打开的菜单_对话里能选_列表里不当成等人() {
    // 刚在终端里敲过键、刚在对话里说过话的是自己打开的；都没有的是程序弹的
    for (name, hands, spoke) in [
        ("own-hands", true, false),
        ("own-chat", false, true),
        ("own-none", false, false),
    ] {
        let stage = Stage::new(name);
        let mut program = Mock::default();
        stage.register(FIRST);
        stage.show(&mut program);
        stage.step();
        if hands {
            stage.session.fingers(b"/");
        }
        if spoke {
            stage.talk.spoken();
        }
        let listed = |program: &mut Mock| {
            stage.show(program);
            let state = stage.step();
            assert_eq!(state.asks.len(), 1, "{name}");
            let brief = stage.talk.brief().unwrap();
            // 对话里写的和列表里的一样
            assert_eq!(state.info.status, brief.status, "{name}");
            (brief.status, brief.ask.is_some())
        };
        program.overlay = Some(("export", 0));
        let own = hands || spoke;
        let quiet = (Status::Idle, false);
        let waiting = (Status::Waiting, true);
        assert_eq!(listed(&mut program), if own { quiet } else { waiting });
        // 换成了下一层，隔久了也还是自己打开的
        stage.talk.hushed();
        program.overlay = Some(("switch", 0));
        if own && !hands {
            assert_eq!(listed(&mut program), quiet, "{name}");
        }
        // 要批准的总是等人
        (program.overlay, program.asking) = (None, true);
        assert_eq!(listed(&mut program), waiting, "{name}");
        // 刚交过一句话：菜单是程序接着问的（用量上限）
        program.asking = false;
        stage.show(&mut program);
        stage.step();
        stage.session.heard(now_ms());
        program.overlay = Some(("export", 0));
        assert_eq!(listed(&mut program), waiting, "{name}");
    }
}

/// 会话列表里最近一次停下的时刻，各端当成这件要确认的事出现的时刻（通知上写多久以前）。
#[test]
fn 等人确认的时刻是问的那一下_闲着直接问_接着又问都算_重画不算() {
    let stage = Stage::new("asked-at");
    stage.register(FIRST);
    let idle = ["● 好了", "", RULE, "❯ ", RULE, "  ⏵⏵ auto mode on"];
    let asks = |command: &str| {
        let command = format!("   {command}");
        stage.draw(&[
            RULE,
            " Bash command",
            "",
            &command,
            "",
            " Do you want to proceed?",
            " ❯ 1. Yes",
            "   2. No",
            "",
            " Esc to cancel · Tab to amend",
        ]);
        assert_eq!(stage.step().info.status, Status::Waiting);
        // 时刻只到毫秒：错开，免得前后两个一样
        std::thread::sleep(Duration::from_millis(5));
        stage.session.last_work()
    };
    stage.draw(&idle);
    stage.step();
    // 刚认出来就在问（升级换程序后）：不知道是什么时候问的，不当成现在
    assert_eq!(asks("cargo check"), None);
    stage.draw(&[
        "✻ Running… (3s · ↓ 120 tokens)",
        RULE,
        "❯ ",
        RULE,
        "  ⏵⏵ auto mode on · esc to interrupt",
    ]);
    assert_eq!(stage.step().info.status, Status::Running);
    let first = asks("cargo test");
    assert!(first.is_some());
    assert_eq!(asks("cargo test"), first, "重画还是那一件");
    let second = asks("cargo build");
    assert!(second > first, "答完马上又问");
    stage.draw(&idle);
    assert_eq!(stage.step().info.status, Status::Idle);
    assert_eq!(stage.session.last_work(), second);
    assert!(asks("cargo doc") > second, "闲着直接问");
}

/// 输入框还在，按键归上面的选单：发话拦下，答完了才发得出去。
#[test]
fn 选单画在输入框上方_对话里能答_答完再发话() {
    let stage = Stage::new("teach");
    let mut program = Mock::default();
    stage.register(FIRST);
    program.overlay = Some(("teach", 0));
    stage.show(&mut program);
    let state = stage.step();
    assert_eq!(state.info.status, Status::Waiting);
    let AskKind::Approve { title, choices, .. } = &state.asks[0].kind else {
        panic!("{:?}", state.asks);
    };
    assert_eq!(title, "Teach auto mode about your environment?");
    assert_eq!(choices.len(), TEACH.len() + 1);
    let refused = stage.act(&mut program, |talk| talk.send("接着做"));
    assert!(refused.is_err() && program.sent.is_empty());

    let id = state.asks[0].id.clone();
    stage
        .act(&mut program, move |talk| talk.answer(&id, "o3", "", &[]))
        .unwrap();
    assert_eq!(program.chosen, ["Don't show again"]);
    assert!(stage.step().asks.is_empty());
    stage.act(&mut program, |talk| talk.send("接着做")).unwrap();
    assert_eq!(program.sent, ["接着做"]);
}

/// 答不了的框：给终端里那块画面和能按的键，照着按到关掉。
#[test]
fn 读不出选项的框_给画面和按键_框关了键不落进输入框() {
    let stage = Stage::new("glimpse");
    let mut program = Mock::default();
    stage.register(FIRST);
    program.overlay = Some(("config", 0));
    stage.show(&mut program);
    let ask = stage.step().asks[0].clone();
    let shown = ask.screen.clone().unwrap();
    let text = |shown: &fr_core::agent::Glimpse| -> Vec<String> {
        let line = |row: &Vec<fr_core::mods::Span>| row.iter().map(|one| &*one.text).collect();
        shown.rows.iter().map(line).collect()
    };
    let rows = text(&shown);
    assert!(rows[0].starts_with("Settings  Status"), "{rows:?}");
    assert!(rows.last().unwrap().contains("esc to go back"), "{rows:?}");
    assert_eq!(
        shown.keys[..6],
        ["up", "down", "left", "right", "enter", "esc"]
    );

    let press = |program: &mut Mock, keys: &'static [&'static str]| {
        let id = ask.id.clone();
        stage.act(program, move |talk| {
            talk.touch(
                &id,
                &keys.iter().map(|key| key.to_string()).collect::<Vec<_>>(),
                "",
            )
        })
    };
    // 画面变了，还是那张卡片
    press(&mut program, &["esc"]).unwrap();
    stage.show(&mut program);
    let now = stage.step().asks[0].clone();
    assert_eq!(now.id, ask.id);
    assert!(now.screen.unwrap().keys.contains(&"space".to_string()));
    press(&mut program, &["esc"]).unwrap();
    stage.show(&mut program);
    assert!(program.overlay.is_none() && stage.step().asks.is_empty());
    // 晚到的一下
    program.draft = vec!["还没发".into()];
    stage.show(&mut program);
    press(&mut program, &["enter"]).unwrap();
    assert!(program.sent.is_empty());
    assert!(press(&mut program, &["no-such-key"]).is_err());
}

/// 插件认不出的一屏，里面是一列选项：照样子认，在对话里选。
#[test]
fn 没见过的一列选项_照样子认() {
    let stage = Stage::new("odd");
    let mut program = Mock::default();
    stage.register(FIRST);
    stage.show(&mut program);
    stage.step();
    program.overlay = Some(("odd", 0));
    stage.show(&mut program);
    let ask = stage.step().asks[0].clone();
    let AskKind::Approve {
        title,
        choices,
        terminal: false,
        ..
    } = &ask.kind
    else {
        panic!("{ask:?}");
    };
    assert_eq!(
        (title.as_str(), choices.len()),
        ("Where to?", EXPORTS.len())
    );
    assert!(ask.screen.is_none());
    let id = ask.id.clone();
    stage
        .act(&mut program, move |talk| talk.answer(&id, "o2", "", &[]))
        .unwrap();
    assert_eq!(program.chosen, [EXPORTS[1]]);
    assert!(stage.step().asks.is_empty());
}

/// 连插件也没看出来的框：字写不进输入框，才知道键盘被占着。
#[test]
fn 键盘被占着_话没发出去_给画面_处理完再发() {
    let stage = Stage::new("stray");
    let mut program = Mock::default();
    stage.register(FIRST);
    program.overlay = Some(("share", 0));
    stage.show(&mut program);
    assert!(stage.step().asks.is_empty());
    let held = |stage: &Stage, program: &mut Mock| {
        let err = (stage.act(program, |talk| talk.send("接着做"))).unwrap_err();
        let shown = program.lines().join("\n");
        assert!(err.is::<super::talk::glimpse::Held>(), "{err:#}\n{shown}");
        stage.show(program);
        let asks = stage.step().asks;
        assert_eq!(asks.len(), 1);
        asks[0].clone()
    };
    let ask = held(&stage, &mut program);
    let shown = ask.screen.clone().unwrap();
    let all: String = (shown.rows.iter().flatten())
        .map(|one| &*one.text)
        .collect();
    assert!(all.contains("Help improve this feature?"), "{all}");
    assert!(program.sent.is_empty());
    // 收起来，再发还是一样
    let id = ask.id.clone();
    let hidden = stage.act(&mut program, move |talk| talk.answer(&id, "hide", "", &[]));
    hidden.unwrap();
    assert!(stage.step().asks.is_empty());
    let id = held(&stage, &mut program).id;

    let keys = ["right".to_string(), "enter".to_string()];
    stage
        .act(&mut program, move |talk| talk.touch(&id, &keys, ""))
        .unwrap();
    assert_eq!(program.chosen, ["Not now"]);
    stage.show(&mut program);
    assert!(stage.step().asks.is_empty());
    stage.act(&mut program, |talk| talk.send("接着做")).unwrap();
    assert_eq!(program.sent, ["接着做"]);
}

/// 各家录下来的「要到终端操作」的框，照样子认一遍。
#[test]
fn 录下来的框_照样子认出来的都对() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/builtin");
    let mut found = Vec::new();
    for name in ["claude", "codex"] {
        for version in std::fs::read_dir(root.join(name).join("samples")).unwrap() {
            for file in std::fs::read_dir(version.unwrap().path())
                .unwrap()
                .flatten()
            {
                let text = std::fs::read_to_string(file.path()).unwrap();
                let Ok(sample) = serde_json::from_str::<serde_json::Value>(&text) else {
                    continue;
                };
                let screen = serde_json::from_value(sample["screen"].clone());
                let view = serde_json::from_value(sample["view"].clone());
                let (Ok(screen), Ok(mut view)) = (screen, view) else {
                    continue;
                };
                let before: fr_plugin::proto::View = view;
                view = before.clone();
                super::talk::glimpse::sort(&mut view, &screen);
                if view != before {
                    let labels: Vec<&str> = (view.ask.choices.iter())
                        .map(|one| one.label.as_str())
                        .collect();
                    let file = file.file_name().to_string_lossy().to_string();
                    found.push(format!("{name}/{file}：{} {labels:?}", view.ask.title));
                } else if view.ask.kind == "dialog" {
                    let file = file.file_name().to_string_lossy().to_string();
                    println!("留给画面 {name}/{file}：{}", view.ask.title);
                }
            }
        }
    }
    found.sort();
    // MCP 服务要填的表：一项一项选
    let form = r#"Which environment should be used? ["True", "False", ""]"#;
    let right = ["form-mcp-45", "form-mcp"].map(|name| format!("codex/{name}.json：{form}"));
    assert_eq!(found, right);
}

#[test]
fn 自己打开的面板开着时发话_先替人关掉_程序弹的不关() {
    // 配置、换模型的面板：都是在对话里发命令打开的
    for kind in ["config", "model"] {
        let stage = Stage::new(&format!("own-{kind}"));
        let mut program = Mock::default();
        stage.register(FIRST);
        stage.show(&mut program);
        stage.step();
        stage.talk.spoken();
        program.overlay = Some((kind, 0));
        stage.show(&mut program);
        assert_eq!(stage.step().asks.len(), 1, "{kind}");
        let sent = stage.act(&mut program, |talk| talk.send("接着做"));
        sent.unwrap_or_else(|err| panic!("{kind}：{err:#}"));
        assert_eq!((program.sent.len(), program.overlay), (1, None), "{kind}");
    }

    let stage = Stage::new("own-not");
    let mut program = Mock::default();
    stage.register(FIRST);
    stage.show(&mut program);
    stage.step();
    program.overlay = Some(("export", 0));
    stage.show(&mut program);
    assert_eq!(stage.step().asks.len(), 1);
    let refused = stage.act(&mut program, |talk| talk.send("接着做"));
    assert!(refused.is_err());
    assert_eq!(
        (program.sent.len(), program.overlay),
        (0, Some(("export", 0)))
    );
}

#[test]
fn 终端里开着完整的对话记录_发话打断前先关掉() {
    let stage = Stage::new("record");
    let mut program = Mock {
        record: true,
        ..Mock::default()
    };
    stage.register(FIRST);
    stage.show(&mut program);
    let state = stage.step();
    assert_eq!(state.info.status, Status::Idle);
    assert!(state.asks.is_empty());
    stage.act(&mut program, |talk| talk.send("接着做")).unwrap();
    assert_eq!((program.sent.len(), program.record), (1, false));
    program.record = true;
    stage.act(&mut program, |talk| talk.interrupt()).unwrap();
    assert_eq!((program.interrupted, program.record), (1, false));

    // 底下有确认框在等：出一件事，关掉这一屏就是那个框。刚敲过键（打开这一屏）也算等人
    (program.record, program.asking) = (true, true);
    stage.show(&mut program);
    stage.session.fingers(b"\x0f");
    let state = stage.step();
    let AskKind::Approve {
        terminal, choices, ..
    } = &state.asks[0].kind
    else {
        panic!("{:?}", state.asks);
    };
    assert_eq!((*terminal, choices[0].id.as_str()), (true, "cancel"));
    assert_eq!(stage.talk.brief().unwrap().status, Status::Waiting);
    let id = state.asks[0].id.clone();
    stage
        .act(&mut program, move |talk| {
            talk.answer(&id, "cancel", "", &[])
        })
        .unwrap();
    assert!(!program.record && program.asking && program.answered.is_empty());
    let state = stage.step();
    assert!(
        matches!(&state.asks[0].kind, AskKind::Approve { title, .. } if title == "Bash command"),
        "{:?}",
        state.asks
    );
}

#[test]
fn 程序的菜单出成提问_挪到要的那项再确认_换模型和思考深度只管这个会话() {
    let stage = Stage::new("menu");
    let mut program = Mock::default();
    stage.register(FIRST);
    stage.show(&mut program);
    assert_eq!(stage.step().info.status, Status::Idle);
    stage.fake.written.lock().unwrap().clear();

    // 菜单：出成让人选一样的提问，选项带着各自的说明，Esc 是「取消」
    program.overlay = Some(("export", 0));
    stage.show(&mut program);
    let state = stage.step();
    assert_eq!(state.info.status, Status::Waiting);
    let ask = state.asks[0].clone();
    let AskKind::Approve {
        title,
        detail,
        choices,
        custom,
        terminal,
        ..
    } = &ask.kind
    else {
        panic!("{ask:?}");
    };
    assert_eq!(
        (title.as_str(), *custom, *terminal),
        ("Export conversation", true, false)
    );
    assert_eq!(detail, "");
    let shown: Vec<(&str, ChoiceKind, &str, &str)> = (choices.iter())
        .map(|one| {
            (
                one.id.as_str(),
                one.kind,
                one.label.as_str(),
                one.detail.as_str(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("o1", ChoiceKind::Other, "Copy to clipboard", "About 0"),
            ("o2", ChoiceKind::Other, "Save to file", "About 1"),
            // 「取消」两个字由各端照自己的语言写
            ("cancel", ChoiceKind::Cancel, "", ""),
        ]
    );
    // 选第二项：按下、看到指过去了、回车
    let id = ask.id.clone();
    stage
        .act(&mut program, move |talk| talk.answer(&id, "o2", "", &[]))
        .unwrap();
    assert_eq!(program.chosen, ["Save to file"]);
    assert!(stage.step().asks.is_empty());

    // 指着第二项时选第一项：往上挪；取消按 Esc
    program.overlay = Some(("export", 1));
    stage.show(&mut program);
    let id = stage.step().asks[0].id.clone();
    let again = id.clone();
    stage
        .act(&mut program, move |talk| talk.answer(&again, "o1", "", &[]))
        .unwrap();
    assert_eq!(program.chosen.last().unwrap(), "Copy to clipboard");
    // 同样的菜单再开一次：是另一个提问，旧编号不认
    program.overlay = Some(("export", 0));
    stage.show(&mut program);
    let next = stage.step().asks[0].id.clone();
    assert_ne!(next, id);
    assert!(
        stage
            .act(&mut program, move |talk| talk.answer(&id, "o2", "", &[]))
            .is_err()
    );
    // 方向键没反应：不回车
    program.stuck = true;
    let id = next.clone();
    assert!(
        stage
            .act(&mut program, move |talk| talk.answer(&id, "o2", "", &[]))
            .is_err()
    );
    assert_eq!(
        (program.chosen.len(), program.overlay),
        (2, Some(("export", 0)))
    );
    program.stuck = false;
    stage
        .act(&mut program, move |talk| {
            talk.answer(&next, "cancel", "", &[])
        })
        .unwrap();
    assert_eq!((program.cancelled, program.overlay), (1, None));

    // 只能到终端操作的对话框要按两次 Esc 才关：关得掉
    program.overlay = Some(("config", 0));
    stage.show(&mut program);
    let state = stage.step();
    assert!(
        matches!(&state.asks[0].kind, AskKind::Approve { terminal: true, title, .. } if title == "Settings"),
        "{:?}",
        state.asks
    );
    let id = state.asks[0].id.clone();
    stage
        .act(&mut program, move |talk| {
            talk.answer(&id, "cancel", "", &[])
        })
        .unwrap();
    assert_eq!((program.cancelled, program.overlay), (2, None));

    // 认不出的对话框（要打字的）：出一件没有选项的事，请人到终端操作；关掉以后收回
    stage.draw(&[
        "● 好",
        "",
        RULE,
        "  Export conversation",
        "",
        "  File name",
        "  > conversation.txt",
        "",
        "  enter to save · esc to go back",
    ]);
    let state = stage.step();
    assert_eq!(state.info.status, Status::Waiting);
    let AskKind::Approve {
        title,
        detail,
        choices,
        terminal,
        ..
    } = &state.asks[0].kind
    else {
        panic!("{:?}", state.asks);
    };
    // 标题照程序写的，只有一个「取消」（按 Esc）；「只能在终端中操作」由各端写
    assert_eq!(title, "Export conversation");
    assert_eq!(choices.len(), 1);
    assert_eq!(
        (choices[0].id.as_str(), choices[0].kind),
        ("cancel", ChoiceKind::Cancel)
    );
    assert!(*terminal && detail.is_empty());
    stage.show(&mut program);
    assert!(stage.step().asks.is_empty());
    // 在对话里发 /effort：面板上的几档出成选项，挪过去按那一屏写的「只管这一个会话」的键
    for (was, choice, key) in [("low", "high", "\\r"), ("high", "medium", "s")] {
        stage
            .act(&mut program, |talk| talk.send("/effort"))
            .unwrap();
        let state = stage.step();
        let AskKind::Approve {
            title,
            choices,
            custom,
            terminal,
            row,
            ..
        } = &state.asks[0].kind
        else {
            panic!("{:?}", state.asks);
        };
        assert_eq!(
            (title.as_str(), *custom, *terminal, *row),
            ("Effort", true, false, true)
        );
        // 滑条指着的就是现在这一档
        let now: Vec<&str> = (choices.iter().filter(|one| one.current))
            .map(|one| one.label.as_str())
            .collect();
        assert_eq!(now, [was]);
        let labels: Vec<&str> = choices.iter().map(|one| one.label.as_str()).collect();
        assert_eq!(labels, ["low", "medium", "high", ""]);
        let (ask, picked) = (state.asks[0].id.clone(), format!("p:{choice}"));
        stage
            .act(&mut program, move |talk| {
                talk.answer(&ask, &picked, "", &[])
            })
            .unwrap();
        assert_eq!(
            program.chosen.last().unwrap(),
            &format!("effort:{choice}:{key}")
        );
        let state = stage.step();
        assert!(state.asks.is_empty() && program.overlay.is_none());
        assert_eq!(state.info.effort, choice);
    }
    program.effort = 0;

    // 选模型的面板也一样。程序再问一句的：答了才算
    program.confirm = true;
    for (answer, switched) in [("o2", false), ("o1", true)] {
        program.overlay = Some(("model", program.model));
        stage.show(&mut program);
        let state = stage.step();
        let id = state.asks[0].id.clone();
        stage
            .act(&mut program, move |talk| {
                talk.answer(&id, "p:Sonnet", "", &[])
            })
            .unwrap();
        let state = stage.step();
        let AskKind::Approve { title, .. } = &state.asks[0].kind else {
            panic!("{:?}", state.asks);
        };
        assert_eq!(title, "Switch model?");
        let id = state.asks[0].id.clone();
        stage
            .act(&mut program, move |talk| talk.answer(&id, answer, "", &[]))
            .unwrap();
        let state = stage.step();
        assert!(state.asks.is_empty() && program.overlay.is_none());
        assert_eq!(MODELS[program.model] == "Sonnet", switched);
        assert_eq!(state.info.model == "sonnet", switched);
    }
    program.confirm = false;
    program.model = 0;

    program.overlay = Some(("model", 0));
    stage.show(&mut program);
    let state = stage.step();
    let AskKind::Approve { title, .. } = &state.asks[0].kind else {
        panic!("{:?}", state.asks);
    };
    assert_eq!(title, "Select model");
    let id = state.asks[0].id.clone();
    stage
        .act(&mut program, move |talk| {
            talk.answer(&id, "cancel", "", &[])
        })
        .unwrap();
    assert_eq!((program.cancelled, program.overlay), (4, None));
    assert!(stage.step().asks.is_empty());

    // 换模型：打开面板、挪到要的那个、按 s（只管这一个会话，不按回车）
    stage
        .act(&mut program, |talk| talk.set_option("model", "sonnet"))
        .unwrap();
    assert_eq!(program.chosen.last().unwrap(), "model:Sonnet:s");
    // kuaid 自己开的面板不出卡片
    assert!(stage.step().asks.is_empty());
    assert_eq!(stage.step().info.model, "sonnet");
    // 带版本的编号对得上名字
    stage
        .act(&mut program, |talk| {
            talk.set_option("model", "claude-fable-5-2[1m]")
        })
        .unwrap();
    assert_eq!(program.chosen.last().unwrap(), "model:Fable:s");
    // 面板里没有的：关掉面板、报错，什么都不换
    let before = program.chosen.len();
    assert!(
        stage
            .act(&mut program, |talk| talk.set_option("model", "gpt"))
            .is_err()
    );
    assert_eq!((program.chosen.len(), program.overlay), (before, None));

    // 程序再问一句的（换模型要重读对话）：出成提问，答了才算；会话信息先不改
    program.confirm = true;
    let model = stage.step().info.model.clone();
    for (choice, switched) in [("o2", false), ("cancel", false), ("o1", true)] {
        stage
            .act(&mut program, |talk| talk.set_option("model", "default"))
            .unwrap();
        let state = stage.step();
        let AskKind::Approve { title, .. } = &state.asks[0].kind else {
            panic!("{:?}", state.asks);
        };
        assert_eq!(
            (title.as_str(), &state.info.model),
            ("Switch model?", &model)
        );
        let id = state.asks[0].id.clone();
        stage
            .act(&mut program, move |talk| talk.answer(&id, choice, "", &[]))
            .unwrap();
        // 不换、取消：程序回到选模型的面板，kuaid 把它也关掉；换了的会话信息跟着改
        let state = stage.step();
        assert!(
            state.asks.is_empty() && program.overlay.is_none(),
            "{choice}"
        );
        assert_eq!(MODELS[program.model] == "Default (recommended)", switched);
        assert_eq!(state.info.model == "default", switched, "{choice}");
    }
    program.confirm = false;

    // 思考深度：滑条上左右挪；输入框里有没发的字先清掉
    assert_eq!(program.effort, 0);
    program.draft = vec!["敲了一半".into()];
    stage.show(&mut program);
    stage
        .act(&mut program, |talk| talk.set_option("effort", "high"))
        .unwrap();
    // 最高那一档面板上写的是回车
    assert_eq!(program.chosen.last().unwrap(), "effort:high:\\r");
    assert!(program.draft.is_empty() && program.sent.is_empty());
    stage
        .act(&mut program, |talk| talk.set_option("effort", "medium"))
        .unwrap();
    assert_eq!(program.effort, 1);
    assert_eq!(stage.step().info.effort, "medium");
    // 方向键没反应：关掉面板，不按生效的键
    program.stuck = true;
    let before = program.chosen.len();
    assert!(
        stage
            .act(&mut program, |talk| talk.set_option("effort", "low"))
            .is_err()
    );
    assert_eq!((program.chosen.len(), program.overlay), (before, None));
    program.stuck = false;
    // 打开的面板认不出来：关掉再报，不留在终端里
    program.cut = true;
    assert!(
        stage
            .act(&mut program, |talk| talk.set_option("model", "sonnet"))
            .is_err()
    );
    assert_eq!((program.chosen.len(), program.overlay), (before, None));
    program.cut = false;
}

/// 在对话里换一个选项。
fn set(
    stage: &Stage,
    program: &mut Mock,
    id: &'static str,
    value: &'static str,
) -> anyhow::Result<()> {
    stage.act(program, move |talk| talk.set_option(id, value))
}

#[test]
fn 干活时换模型_思考深度_不打断_先照选的写() {
    let mut stage = Stage::new("busy-option");
    stage.register(FIRST);
    stage.talk.set_caps(fake::caps());
    stage.record(
        FIRST,
        json!({"type": "user", "uuid": "u1", "parentUuid": null,
            "message": {"role": "user", "content": "跑一下测试"}}),
    );
    let said = |stage: &mut Stage, up: &str, id: &str, model: &str, effort: &str| {
        let row = json!({"type": "assistant", "uuid": id, "parentUuid": up, "effort": effort,
            "message": {"role": "assistant", "model": model, "content": [
                {"type": "text", "text": "好"}]}});
        stage.record(FIRST, row);
    };
    said(&mut stage, "u1", "a1", "claude-fable-5-2", "low");
    // 又说了一句：这一轮还没答过，换是在这一轮里换的
    stage.record(
        FIRST,
        json!({"type": "user", "uuid": "u2", "parentUuid": "a1",
            "message": {"role": "user", "content": "再跑一下"}}),
    );
    let mut program = Mock {
        busy: true,
        level: Some("low"),
        ..Mock::default()
    };
    stage.show(&mut program);
    assert_eq!(stage.step().info.effort, "low");
    set(&stage, &mut program, "model", "sonnet").unwrap();
    assert_eq!(program.chosen.last().unwrap(), "model:Sonnet:s");
    assert_eq!(stage.step().info.model, "sonnet");
    // 状态行上还是旧的：写选的
    set(&stage, &mut program, "effort", "medium").unwrap();
    assert_eq!(program.chosen.last().unwrap(), "effort:medium:s");
    let info = stage.step().info;
    assert_eq!(
        (info.effort.as_str(), info.status),
        ("medium", Status::Running)
    );
    // 这一轮到结束才写出来的一句，记着换以前的：不算又换了
    said(&mut stage, "u2", "a2", "claude-fable-5-3", "high");
    let info = stage.step().info;
    assert_eq!((&*info.effort, &*info.model), ("medium", "sonnet"));
    // 用上新的了，以后照记录
    said(&mut stage, "a2", "a3", "claude-sonnet-5-6", "medium");
    assert_eq!(stage.step().info.model, "sonnet");
    said(&mut stage, "a3", "a4", "claude-fable-5-2", "medium");
    assert_eq!(stage.step().info.model, "fable");
    // 状态行跟上了，以后照它：人又在终端里换了
    for now in ["medium", "high"] {
        program.level = Some(now);
        stage.show(&mut program);
        assert_eq!(stage.step().info.effort, now);
    }
    // 没有这一项的关掉面板；认不出面板的不按 Esc：没有面板的话会打断它
    let before = program.chosen.len();
    assert!(set(&stage, &mut program, "model", "gpt").is_err());
    assert_eq!((program.cancelled, program.overlay), (1, None));
    program.cut = true;
    assert!(set(&stage, &mut program, "model", "opus").is_err());
    assert_eq!((program.cancelled, program.overlay.is_some()), (1, true));
    assert_eq!((program.chosen.len(), program.interrupted), (before, 0));
    assert!(program.busy && program.sent.is_empty());
}

#[test]
fn 新建对话开的终端_认出来以前报正在启动_没起来就结束() {
    let native = Native::default();
    let (out, mut inbox) = mailbox();
    // 没记着的终端：没有对话
    assert!(native.watch(1, 5, "t9", &out).is_err());
    let first = Some("第一句".into());
    native.expect("t9", Program::CLAUDE, first, true, Picks::default());
    native.watch(1, 5, "t9", &out).unwrap();
    let info = pushed(&mut inbox);
    assert_eq!(info.status, Status::Starting);
    assert_eq!(info.agent, Program::CLAUDE);
    // 替人拿着的第一句话：照排着的话报
    assert_eq!(info.queued.len(), 1);
    assert_eq!(info.queued[0].text, "第一句");
    // 这时打断：说正在启动，不说没有对话（发话是等它起来再交）
    let err = native.interrupt("t9").unwrap_err().to_string();
    assert!(err.contains("正在启动"), "{err}");
    assert!(!native.bound("t9"));
    assert_eq!(native.status("t9"), None);
    // 发话的等到时限：报出来，不接着往下发
    let err = native.ready("t9").err().unwrap().to_string();
    assert!(err.contains("正在启动"), "{err}");
    // 没起来：推一条「已停止」，流结束；之后又是没有对话
    native.unexpect("t9");
    assert_eq!(pushed(&mut inbox).status, Status::Stopped);
    let (done, _) = inbox.next();
    assert!(!done.chunk && done.id == 5);
    assert!(native.watch(1, 8, "t9", &out).is_err());
    native.unexpect("t9");
}

/// 推来的下一块里会话的情况：整份的、只有状态的都行。
fn pushed(inbox: &mut Inbox) -> fr_core::agent::Info {
    let (chunk, _) = inbox.next();
    assert!(chunk.chunk, "流结束了");
    let events = chunk.result.unwrap()["events"].clone();
    match serde_json::from_value::<Vec<Event>>(events).unwrap().pop() {
        Some(Event::Snapshot(snapshot)) => snapshot.info,
        Some(Event::Info(info)) => *info,
        other => panic!("没有状态：{other:?}"),
    }
}

#[test]
fn 新建的对话没起来_写原因留着第一句话_能重新启动() {
    let native = Native::default();
    let (out, mut inbox) = mailbox();
    let first = Some("第一句".into());
    native.expect("t9", Program::CLAUDE, first, true, Picks::default());
    native.watch(1, 5, "t9", &out).unwrap();
    assert_eq!(pushed(&mut inbox).status, Status::Starting);
    let err = native.restart("t9", || false).unwrap_err().to_string();
    assert!(err.contains("正在启动"), "{err}");

    native.slow("t9");
    assert!(pushed(&mut inbox).unseen);
    native.fell("t9", "没有这个镜像".into(), 0);
    let info = pushed(&mut inbox);
    assert_eq!(
        (info.status, info.error.as_str(), info.unseen),
        (Status::Failed, "没有这个镜像", false)
    );
    assert_eq!(info.queued[0].text, "第一句");
    // 会话列表里也是；后来的订阅一样看得到
    let brief = native.0.brief("t9").unwrap();
    assert_eq!(
        (brief.status, brief.error.as_str()),
        (Status::Failed, "没有这个镜像")
    );
    native.watch(1, 6, "t9", &out).unwrap();
    assert_eq!(pushed(&mut inbox).status, Status::Failed);
    let err = native.send("t9", "再说一句", &[]).unwrap_err().to_string();
    assert!(err.contains("重新启动"), "{err}");
    assert_eq!(native.expected("t9"), Some(true));

    // 终端里有人自己开着别的程序
    let err = native.restart("t9", || true).unwrap_err().to_string();
    assert!(err.contains("请先结束它"), "{err}");

    // 点一次只来一次
    assert!(!native.again("t9"));
    native.restart("t9", || false).unwrap();
    for _ in [5, 6] {
        let info = pushed(&mut inbox);
        assert_eq!((info.status, info.error.as_str()), (Status::Starting, ""));
    }
    assert!(native.again("t9") && !native.again("t9"));
    // 这次写在启动的命令里了
    native.retried("t9", false);
    assert_eq!(native.holding("t9"), None);
    assert!(native.restart("t10", || false).is_err());
}

#[test]
fn 第一句话没交成_换成新程序以后还标着_重新发送再拿着() {
    let native = Native::default();
    let stage = Stage::new("unsent");
    let term = stage.talk.term.clone();
    let first = Some("第一句".to_string());
    native.expect(&term, Program::CLAUDE, first, true, Picks::default());
    // 对话还没认回来：列表照记着的报
    native.unsent(&term, "没看到字".into());
    let brief = native.0.brief(&term).unwrap();
    assert_eq!(
        (brief.status, brief.error.as_str()),
        (Status::Unsent, "没看到字")
    );
    assert_eq!(native.stuck(&term), None);

    stage.talk.hold("第一句".into());
    let entry = Entry {
        talk: stage.talk.clone(),
        missed: 0,
    };
    (native.0.talks.lock().unwrap()).insert(term.clone(), entry);
    native.unsent(&term, "没看到字".into());
    assert_eq!(native.stuck(&term), Some(true));
    assert!(!native.again(&term));

    // 程序就在那里开着
    native.restart(&term, || true).unwrap();
    assert_eq!(native.stuck(&term), Some(false));
    assert!(native.again(&term) && !native.again(&term));
    assert_eq!(native.holding(&term).as_deref(), Some("第一句"));
    let err = native.restart(&term, || false).unwrap_err().to_string();
    assert!(err.contains("正在启动"), "{err}");
}

#[test]
fn 程序起来又退出_第一句话没交的_订阅交回来接着等() {
    let native = Native::default();
    let (out, mut inbox) = mailbox();
    let stage = Stage::new("left");
    let term = stage.talk.term.clone();
    let first = Some("第一句".to_string());
    native.expect(&term, Program::CLAUDE, first, true, Picks::default());
    native.watch(1, 5, &term, &out).unwrap();
    assert_eq!(pushed(&mut inbox).status, Status::Starting);

    let nothing = fake_registry().0;
    let run = |talk: &Arc<Talk>| {
        let entry = Entry {
            talk: talk.clone(),
            missed: 0,
        };
        (native.0.talks.lock().unwrap()).insert(term.clone(), entry);
        native.0.settle(&HashSet::from([term.clone()]));
    };
    let quit = || (0..MISSES).for_each(|_| drop(scan(&native.0, &nothing)));

    // 起来了：订阅交给它，第一句话没交以前还垫着
    stage.talk.hold("第一句".into());
    run(&stage.talk);
    assert_eq!(pushed(&mut inbox).queued.len(), 1);
    assert_eq!(native.expected(&term), Some(false));
    assert_eq!(native.holding(&term).as_deref(), Some("第一句"));
    quit();
    assert!(!native.bound(&term));
    assert_eq!(pushed(&mut inbox).queued[0].text, "第一句");
    let before = Instant::now();
    native.fell(&term, String::new(), 0);
    assert_eq!(pushed(&mut inbox).status, Status::Failed);
    // 判的时候它正好起来了：不算没起来，第一句话接着等
    native.0.rose(&term, before);
    assert_eq!(native.expected(&term), Some(true), "判之前看到的不算");
    native.0.rose(&term, Instant::now());
    assert_eq!(pushed(&mut inbox).status, Status::Starting);
    assert_eq!(native.expected(&term), Some(false));
    assert_eq!(native.holding(&term).as_deref(), Some("第一句"));

    // 人自己把它起来了、第一句话也交了：不再垫着，退出了流就结束
    native.unexpect(&term);
    let (stopped, _) = inbox.next();
    assert!(stopped.chunk);
    assert!(!inbox.next().0.chunk);
    native.watch(1, 6, &term, &out).unwrap_err();
}

#[test]
fn 第一句话交了以前_又发的话等着() {
    let native = Native::default();
    let stage = Stage::new("order");
    let term = stage.talk.term.clone();
    let first = Some("第一句".to_string());
    native.expect(&term, Program::CLAUDE, first, true, Picks::default());
    stage.talk.hold("第一句".into());
    let entry = Entry {
        talk: stage.talk.clone(),
        missed: 0,
    };
    (native.0.talks.lock().unwrap()).insert(term.clone(), entry);
    stage.draw(&["", RULE, "❯ ", RULE, "  ⏵⏵ auto mode on"]);
    stage.step();
    assert_eq!(native.stage(&term), Some(Status::Idle));

    let (asked, at) = (native.clone(), term.clone());
    let next = std::thread::spawn(move || asked.ready(&at).map(|_| ()));
    std::thread::sleep(Duration::from_millis(800));
    assert!(!next.is_finished());
    native.held_sent(&term);
    next.join().unwrap().unwrap();
}

#[test]
fn 换成新程序以后_连着的对话认回来以前照旧报_来的订阅等认回来再推() {
    let native = Native::default();
    let (out, mut inbox) = mailbox();
    let mut stage = Stage::new("recall");
    let term = stage.talk.term.clone();
    let brief = Brief {
        agent: Program::CLAUDE,
        status: Status::Running,
        model: "fable".into(),
        session: FIRST.into(),
        ..Brief::default()
    };
    native.recall(&term, brief.clone());
    assert_eq!(native.0.brief(&term), Some(brief.clone()));
    native.watch(1, 5, &term, &out).unwrap();
    let err = native.interrupt(&term).unwrap_err().to_string();
    assert!(err.contains("正在启动"), "{err}");

    // 看到程序在跑、界面也认得，还没认出是哪个对话：照旧
    let entry = Entry {
        talk: stage.talk.clone(),
        missed: 0,
    };
    (native.0.talks.lock().unwrap()).insert(term.clone(), entry);
    let running = HashSet::from([term.clone()]);
    let idle = [
        "",
        RULE,
        "❯ ",
        RULE,
        "  ⏵⏵ auto mode on (shift+tab to cycle)",
    ];
    stage.draw(&idle);
    stage.step();
    native.0.settle(&running);
    assert_eq!(native.0.brief(&term), Some(brief));
    // 这时来订阅的也等着
    native.watch(1, 6, &term, &out).unwrap();

    // 认回来、读过记录：头一份推的就有内容，列表照它报
    stage.record(
        FIRST,
        json!({"type": "user", "uuid": "u1", "parentUuid": null,
        "message": {"role": "user", "content": "跑一下测试"}}),
    );
    stage.register(FIRST);
    stage.step();
    native.0.settle(&running);
    for request in [5, 6] {
        let (first, _) = inbox.next();
        assert!(first.chunk && first.id == request);
        let events: Vec<Event> =
            serde_json::from_value(first.result.unwrap()["events"].clone()).unwrap();
        let [Event::Snapshot(snapshot)] = events.as_slice() else {
            panic!("推整份：{events:?}");
        };
        assert_eq!(snapshot.items.len(), 1);
    }
    let now = native.0.brief(&term).unwrap();
    assert_eq!((now.session.as_str(), now.status), (FIRST, Status::Idle));
    assert!(native.0.pending.lock().unwrap().is_empty());
}

#[test]
fn 换成新程序以后_里面的程序没了_不再报_先来的订阅结束() {
    let native = Native::default();
    let (out, mut inbox) = mailbox();
    let brief = Brief {
        agent: Program::CLAUDE,
        session: FIRST.into(),
        ..Brief::default()
    };
    native.recall("t9", brief);
    native.watch(1, 5, "t9", &out).unwrap();
    // 进程表偶尔读不全：一次没看到不算
    native.0.settle(&HashSet::new());
    assert!(native.0.brief("t9").is_some());
    native.0.settle(&HashSet::new());
    assert_eq!(native.0.brief("t9"), None);
    let (stopped, _) = inbox.next();
    assert!(stopped.chunk);
    let (done, _) = inbox.next();
    assert!(!done.chunk && done.id == 5);
    // 一直在跑、认不回来的：到点也不再等
    let brief = Brief {
        agent: Program::CLAUDE,
        session: FIRST.into(),
        ..Brief::default()
    };
    native.recall("t8", brief);
    let running = HashSet::from(["t8".to_string()]);
    native.0.settle(&running);
    assert!(native.0.brief("t8").is_some());
    let mut pending = native.0.pending.lock().unwrap();
    pending
        .get_mut("t8")
        .unwrap()
        .recalled
        .as_mut()
        .unwrap()
        .until = Instant::now();
    drop(pending);
    native.0.settle(&running);
    assert_eq!(native.0.brief("t8"), None);
}

#[test]
fn 停下时排着的话退回输入框的_替人交出去() {
    let stage = Stage::new("back");
    let mut program = Mock::default();
    stage.register(FIRST);
    program.busy = true;
    stage.show(&mut program);
    assert_eq!(stage.step().info.status, Status::Running);
    for text in ["第二句", "第三句 😀"] {
        stage.act(&mut program, |talk| talk.say(text)).unwrap();
    }
    let queued = stage.step().info.queued;
    assert_eq!(queued.len(), 2, "{queued:?}");
    program.sent.clear();
    program.back = Some("第二句\n\n第三句 😀");
    stage.act(&mut program, |talk| talk.interrupt()).unwrap();
    assert_eq!(program.sent, ["第二句\n\n第三句 😀"]);
    assert_eq!((program.interrupted, program.draft.len()), (1, 0));
    // 框里原来有人敲了一半的字：和退回来的混在一起，不替人交
    program.busy = true;
    program.draft = vec!["敲了一半".into()];
    program.back = Some("第二句\n第三句 😀");
    program.sent.clear();
    stage.show(&mut program);
    stage.act(&mut program, |talk| talk.interrupt()).unwrap();
    assert!(program.sent.is_empty(), "{:?}", program.sent);
    assert_eq!(program.draft, ["敲了一半", "第二句", "第三句 😀"]);
}

#[test]
fn 新建对话的第一句话_没交之前算正在启动_交了算在干活() {
    let mut stage = Stage::new("held");
    stage.register(FIRST);
    stage.talk.hold("跑一下测试".into());
    let idle = [
        "",
        RULE,
        "❯ ",
        RULE,
        "  ⏵⏵ auto mode on (shift+tab to cycle)",
    ];
    // 停在输入框上，可以交了；给外面的还是正在启动，报成闲着会被当成有新回复
    stage.draw(&idle);
    let state = stage.step();
    assert!(stage.talk.brief().unwrap().blank);
    assert_eq!(state.info.status, Status::Starting);
    assert_eq!(state.info.queued.len(), 1);
    assert_eq!(stage.talk.stage(), Some(Status::Idle));

    // 交了，画面上还没转起来、记录里也还没有
    stage.talk.held_sent();
    let state = stage.step();
    assert!(!stage.talk.brief().unwrap().blank);
    assert_eq!(state.info.status, Status::Running);
    assert_eq!(state.info.queued.len(), 1);

    // 记录里有了，画面还没转起来：还是在干活，闪一下闲着会被当成有新回复
    stage.record(
        FIRST,
        json!({"type": "user", "uuid": "u1", "parentUuid": null,
        "message": {"role": "user", "content": "跑一下测试"}}),
    );
    let state = stage.step();
    assert_eq!(state.info.status, Status::Running);
    assert!(state.info.queued.is_empty());

    // 答完了：平常的闲着
    stage.record(
        FIRST,
        json!({"type": "assistant", "uuid": "a1", "parentUuid": "u1",
        "message": {"role": "assistant", "model": "claude-opus-5-5",
            "content": [{"type": "text", "text": "都过了"}]}}),
    );
    stage.draw(&idle);
    let state = stage.step();
    assert_eq!(state.info.status, Status::Idle);

    // 没交成的留着，写明原因；接着说了别的就不再留
    stage.talk.hold("第二句".into());
    assert_eq!(stage.step().info.status, Status::Starting);
    stage.talk.held_stuck("没看到字".into());
    let info = stage.step().info;
    assert_eq!(
        (info.status, info.error.as_str(), info.queued.len()),
        (Status::Unsent, "没看到字", 1)
    );
    let brief = stage.talk.brief().unwrap();
    assert_eq!(
        (brief.status, brief.error.as_str()),
        (Status::Unsent, "没看到字")
    );
    assert!(stage.talk.stuck());
    stage.record(
        FIRST,
        json!({"type": "user", "uuid": "u2", "parentUuid": "a1",
        "message": {"role": "user", "content": "换一句说"}}),
    );
    let info = stage.step().info;
    assert!(info.queued.is_empty() && info.error.is_empty(), "{info:?}");
    assert!(!stage.talk.stuck());
}

#[test]
fn 新建对话附的图_没交之前就收成图() {
    let stage = Stage::new("held-shots");
    stage.register(FIRST);
    let dir = crate::files::default_dir();
    let path = dir.join("kuai-img-9-0.png");
    stage.talk.hold(super::images::with_paths(
        "看这张",
        &[path.to_string_lossy().into()],
    ));
    let state = stage.step();
    let first = &state.info.queued[0];
    assert_eq!((first.text.as_str(), first.images), ("看这张", 1));
    assert_eq!(first.shots[0].id, "drop:kuai-img-9-0.png");
    // 画得出来的不再写有几张；只有张数的才写
    assert_eq!(first.shown(), "看这张");
    let bare = fr_core::agent::Queued {
        shots: Vec::new(),
        ..first.clone()
    };
    assert_ne!(bare.shown(), "看这张");
}

#[test]
fn 刚启动的读不到命令行_过一会儿再认_一直读不到的照样认() {
    let now = 1_000_000;
    assert!(loading(Some(now - 200), now));
    assert!(loading(Some(now + 300), now), "两处的钟差一点");
    assert!(!loading(Some(now - 60_000), now));
    assert!(!loading(None, now));
}

#[test]
fn 第一句话写在命令里_程序画出界面以前不算起来了() {
    let stage = Stage::new("inside");
    // 会话号启动时就定了，程序还没画界面就认得出是哪个对话
    stage.register(FIRST);
    stage.talk.hold("跑一下测试".into());
    stage.talk.held_sent();
    stage.talk.step(&stage.session);
    assert_eq!(stage.talk.brief().unwrap().status, Status::Starting);
    assert!(!stage.talk.begun(), "这时退出的要报启动失败");
    // 停在输入框上，它开始做这句话
    stage.draw(&[
        "",
        RULE,
        "❯ ",
        RULE,
        "  ⏵⏵ auto mode on (shift+tab to cycle)",
    ]);
    assert_eq!(stage.step().info.status, Status::Running);
    assert!(stage.talk.begun());
}

#[test]
fn 第一句话等着时_关不掉的框是程序拦着_有人按过键也算在等人() {
    let box_of = |foot: &str| {
        let lines = [
            "",
            RULE,
            "  Sign in",
            "",
            "  ❯ First",
            "  ❯ Second",
            "",
            foot,
        ];
        lines.map(String::from)
    };
    let shown = |held: bool, foot: &str| {
        let stage = Stage::new("barred");
        stage.register(FIRST);
        if held {
            stage.talk.hold("跑一下测试".into());
        }
        stage.step();
        stage.session.fingers(b"\x1b[B");
        stage.draw(&box_of(foot).each_ref().map(String::as_str));
        let state = stage.step();
        assert_eq!(state.asks.len(), 1, "{foot}");
        state.info.status
    };
    // 没有键能关掉
    assert_eq!(shown(true, "  enter to confirm"), Status::Waiting);
    // 能按 Esc 关的、没有话等着的：人自己打开的面板
    assert_eq!(
        shown(true, "  enter to select · esc to cancel"),
        Status::Starting
    );
    assert_eq!(shown(false, "  enter to confirm"), Status::Idle);
}

#[test]
fn 程序启动好以前报正在启动_报闲着时对话已经读全() {
    let idle = [
        "",
        RULE,
        "❯ ",
        RULE,
        "  ⏵⏵ auto mode on (shift+tab to cycle)",
    ];
    let asked = json!({"type": "user", "uuid": "u1", "parentUuid": null,
        "message": {"role": "user", "content": "以前问的"}});
    let answered = json!({"type": "assistant", "uuid": "a1", "parentUuid": "u1",
        "message": {"role": "assistant", "model": "claude-opus-5-5",
            "content": [{"type": "text", "text": "以前答的"}]}});
    // 画面停下来的那一步，不管上一次认对话、读记录是多久以前
    let land = |stage: &Stage| {
        stage.draw(&idle);
        stage.talk.step(&stage.session);
        let state = stage.talk.state();
        assert_eq!(state.info.status, Status::Idle);
        assert_eq!(state.info.session, FIRST);
        assert_eq!(kinds(&state), ["user", "assistant"]);
    };

    // 对话先认出来，记录才写了一半
    let mut stage = Stage::new("starting-bound");
    stage.register(FIRST);
    stage.record(FIRST, asked.clone());
    assert_eq!(stage.step().info.status, Status::Starting);
    let brief = stage.talk.brief().unwrap();
    assert_eq!(
        (brief.session.as_str(), brief.status),
        (FIRST, Status::Starting)
    );
    stage.record(FIRST, answered.clone());
    land(&stage);

    // 画面先出来：先问信任目录，答完才认得出对话
    let mut stage = Stage::new("starting-pending");
    assert_eq!(stage.step().info.status, Status::Starting);
    stage.draw(&[
        " Do you trust the files in this folder?",
        "",
        " ❯ 1. Yes, proceed",
        "   2. No, exit",
        "",
        " Enter to confirm · Esc to cancel",
    ]);
    stage.talk.step(&stage.session);
    assert_eq!(stage.inspect()["bound"], "pending");
    stage.register(FIRST);
    stage.record(FIRST, asked);
    stage.record(FIRST, answered);
    land(&stage);

    // 一直认不出界面：等过一阵照认出的对话算
    let stage = Stage::new("starting-unseen");
    stage.register(FIRST);
    assert_eq!(stage.step().info.status, Status::Starting);
    stage.talk.age_unseen();
    let info = stage.step().info;
    assert_eq!((info.status, info.unseen), (Status::Idle, true));
}

#[test]
fn 接着以前的对话开的_没问过也算刚打开() {
    let mut stage = Stage::new("resumed");
    // 记录里的时刻早于这个终端开的时候
    stage.record(
        FIRST,
        json!({"type": "user", "uuid": "u1", "parentUuid": null,
        "message": {"role": "user", "content": "以前问的"}}),
    );
    stage.register(FIRST);
    stage.draw(&[
        "",
        RULE,
        "❯ ",
        RULE,
        "  ⏵⏵ auto mode on (shift+tab to cycle)",
    ]);
    let state = stage.step();
    assert_eq!(state.items.len(), 1);
    assert!(stage.talk.brief().unwrap().blank);
    // 终端开了以后说过的（常驻进程升级换了程序，没见过它干活）：不算
    stage.record_at(
        FIRST,
        "2099-01-01T00:00:00.000Z",
        json!({"type": "user", "uuid": "u2", "parentUuid": "u1",
        "message": {"role": "user", "content": "刚才问的"}}),
    );
    assert!(stage.step().items.len() > 1);
    assert!(!stage.talk.brief().unwrap().blank);
}

#[test]
fn 钩子报的开始和做完_并进合成的状态() {
    use fr_core::protocol::HookEvent;
    let mut stage = Stage::new("hook");
    stage.register(FIRST);
    let idle = [
        "",
        RULE,
        "❯ ",
        RULE,
        "  ⏵⏵ auto mode on (shift+tab to cycle)",
    ];
    stage.draw(&idle);
    assert_eq!(stage.step().info.status, Status::Idle);

    // 钩子报了开始，画面上还没转起来：已经算在干活
    stage.session.hook("claude", HookEvent::Work);
    assert_eq!(stage.step().info.status, Status::Running);

    // 画面转起来了，记录里这一轮没写完
    stage.record(
        FIRST,
        json!({"type": "user", "uuid": "u1", "parentUuid": null,
        "message": {"role": "user", "content": "跑一下测试"}}),
    );
    stage.draw(&[
        "❯ 跑一下测试",
        "",
        "✻ Running… (3s · ↓ 120 tokens)",
        "",
        RULE,
        "❯ ",
        RULE,
        "  ⏵⏵ auto mode on · esc to interrupt",
    ]);
    assert_eq!(stage.step().info.status, Status::Running);

    // 钩子报了做完、画面刚不转：不等那一下的空档（没有钩子时要等，怕是两次工具调用之间）
    stage.session.hook("claude", HookEvent::Stop);
    stage.draw(&idle);
    assert_eq!(stage.step().info.status, Status::Idle);
}

/// 触发器的插件停用了、卸了：挂着它的任务照样改得了别的；换成别的触发器的照查。
#[test]
fn 触发器没改的不再查() {
    let native = Native::default();
    let on = |path: &str| fr_core::tasks::On {
        plugin: "gone".into(),
        trigger: "file".into(),
        params: [("path".to_string(), json!(path))].into(),
    };
    assert_eq!(native.check_on(&on("/a"), Some(&on("/a"))), Ok(()));
    let missing = Err(tr("没有这种触发器").to_string());
    assert_eq!(native.check_on(&on("/a"), Some(&on("/b"))), missing);
    assert_eq!(native.check_on(&on("/a"), None), missing);
}
