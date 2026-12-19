use std::io::Write as _;
use std::path::PathBuf;

use fr_core::agent::{Body, Event, State, Status};
use fr_core::protocol::TermOpen;
use serde_json::json;

use super::*;
use crate::term::Caller;
use crate::term::tests::{Inbox, fake_registry, mailbox};

const RULE: &str = "────────────────────────────────────────────────────────────";
const FIRST: &str = "c323b398-7bc2-40fc-9210-a4de57fa9f5e";
const SECOND: &str = "0f0f0f0f-7bc2-40fc-9210-a4de57fa9f5e";
const PID: u32 = 4321;

/// 一个假终端，里面「跑着」Claude Code：它的配置目录是个临时目录，登记文件、记录由测试自己写，
/// 屏幕由测试自己画。agent 实现是真的那一份（进程里起）。
struct Stage {
    dir: PathBuf,
    session: Arc<Session>,
    talk: Arc<Talk>,
    inbox: Inbox,
    time: u64,
}

impl Stage {
    fn new(name: &str) -> Stage {
        let dir = std::env::temp_dir().join(format!("kuaid-native-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        let (registry, _fakes) = fake_registry();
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
        let talk = Talk::new(&session, Program::CLAUDE, PID, argv, 1, plugins);
        let (out, inbox) = mailbox();
        talk.watch(2, 7, &out);
        // 假终端、它的收件箱留着不放，不然会话就结束了
        std::mem::forget((registry, term_out, term_inbox, _fakes));
        Stage {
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
    fn record(&mut self, conversation: &str, mut value: serde_json::Value) {
        self.time += 1;
        value["timestamp"] = format!("2026-12-19T10:00:{:02}.000Z", self.time).into();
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
    assert!(!native.reads("codex"));

    let said = |page: &History| -> Vec<String> {
        (page.items.iter())
            .filter_map(|item| match &item.body {
                Body::User { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    };
    let last = native.page("t1", &reference, 0, 6).unwrap();
    assert_eq!(
        (last.items.len(), said(&last)),
        (6, vec!["第 3 句".to_string(), "第 4 句".into()])
    );
    assert!(last.first > 0);
    let middle = native.page("t1", &reference, last.first, 6).unwrap();
    assert_eq!(said(&middle), vec!["第 1 句".to_string(), "第 2 句".into()]);
    assert!(middle.first > 0 && middle.first < last.first);
    let head = native.page("t1", &reference, middle.first, 6).unwrap();
    assert_eq!(
        (head.items.len(), said(&head), head.first),
        (3, vec!["第 0 句".to_string()], 0)
    );

    // 一页装得下的：到头了
    assert_eq!(native.page("t2", &reference, 0, 50).unwrap().first, 0);
    // 别的终端的游标、没翻过的终端：不认
    assert!(native.page("t2", &reference, last.first, 6).is_err());
    // 重新打开以后，原来的游标作废
    native.page("t1", &reference, 0, 50).unwrap();
    assert!(native.page("t1", &reference, middle.first, 6).is_err());
    // 记录没了
    std::fs::remove_file(&path).unwrap();
    assert!(native.page("t1", &reference, 0, 6).is_err());

    native.stop_all();
    let _ = std::fs::remove_dir_all(&dir);
}
