use super::*;
use fr_core::agent::TurnEnd;
use serde_json::json;

/// 一个临时的记录文件，一行行往里加（照 0.179 的写法）。
struct Log {
    path: PathBuf,
    books: Books,
    time: u64,
}

impl Log {
    fn new(name: &str) -> Log {
        let path = std::env::temp_dir().join(format!(
            "agent-codex-records-{name}-{}.jsonl",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let mut log = Log {
            path,
            books: Books::default(),
            time: 0,
        };
        log.add(
            "session_meta",
            json!({"id": "01900000-aaaa-7000-8000-000000000001", "cwd": "C:\\work\\repo",
                   "source": "cli", "cli_version": "0.179.0",
                   "base_instructions": {"text": "\"type\":\"event_msg\""}}),
        );
        log
    }

    fn add(&mut self, kind: &str, payload: Value) {
        use std::io::Write as _;
        self.time += 1;
        let value = json!({
            "timestamp": format!("2026-12-20T09:00:{:02}.000Z", self.time),
            "ordinal": self.time, "type": kind, "payload": payload,
        });
        let mut file = (std::fs::OpenOptions::new().create(true).append(true))
            .open(&self.path)
            .unwrap();
        writeln!(file, "{value}").unwrap();
    }

    fn event(&mut self, kind: &str, mut payload: Value) {
        payload["type"] = kind.into();
        self.add("event_msg", payload);
    }

    fn item(&mut self, item: Value) {
        self.event("item_completed", json!({"turn_id": "turn-1", "item": item}));
    }

    fn start(&mut self, turn: &str) {
        self.event(
            "task_started",
            json!({"turn_id": turn, "model_context_window": 570000}),
        );
        self.add(
            "turn_context",
            json!({"cwd": "C:\\work\\repo", "model": "gpt-6.2-sol", "effort": "low",
                   "approval_policy": "on-request", "approvals_reviewer": "user",
                   "sandbox_policy": {"type": "read-only"}}),
        );
    }

    fn user(&mut self, id: &str, text: &str) {
        self.item(json!({"type": "UserMessage", "id": id,
            "content": [{"type": "text", "text": text, "text_elements": []}]}));
    }

    fn say(&mut self, id: &str, text: &str) {
        self.item(
            json!({"type": "AgentMessage", "id": id, "phase": "final_answer",
            "content": [{"type": "Text", "text": text}]}),
        );
    }

    fn read(&self, ask: RecordsAsk) -> Records {
        self.books.read(Some(&self.path), &ask)
    }

    fn open(&self) -> Records {
        self.read(RecordsAsk::default())
    }

    fn tail(&self, from: &Records) -> Records {
        self.read(RecordsAsk {
            mode: ReadMode::Tail,
            r#gen: Some(from.r#gen.clone()),
            tail: Some(from.tail.clone()),
            ..RecordsAsk::default()
        })
    }
}

impl Drop for Log {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn bodies(records: &Records) -> Vec<&Body> {
    records.items.iter().map(|rec| &rec.item.body).collect()
}

#[test]
fn 一轮_用户的话_命令_回答_结束() {
    let mut log = Log::new("turn");
    log.start("turn-1");
    log.user("u1", "建一个 b.txt\n别解释");
    // 空的思考、空的回答不出条目；发给模型的原文、环境快照不读
    log.item(json!({"type": "Reasoning", "id": "rs1", "summary_text": [], "raw_content": []}));
    log.add("response_item", json!({"type": "message", "role": "user"}));
    log.add("world_state", json!({"full": true}));
    log.item(json!({"type": "CommandExecution", "id": "exec-1",
        "command": ["C:\\Program Files\\PowerShell\\7\\pwsh.exe", "-Command", "Set-Content b.txt hi"],
        "cwd": "file:///C:/work/repo", "parsed_cmd": [{"type": "unknown", "cmd": "Set-Content b.txt hi"}],
        "status": "completed", "aggregated_output": "", "exit_code": 0}));
    log.item(json!({"type": "CommandExecution", "id": "exec-2",
        "command": ["bash", "-lc", "cat a.md b.md"], "cwd": "file:///home/me/repo",
        "parsed_cmd": [{"type": "read", "cmd": "cat a.md", "name": "a.md", "path": "a.md"},
                       {"type": "read", "cmd": "cat b.md", "name": "b.md", "path": "b.md"}],
        "status": "completed", "aggregated_output": "很长的内容", "exit_code": 0}));
    log.item(
        json!({"type": "CommandExecution", "id": "exec-3", "command": ["make"],
        "cwd": "file:///home/me/repo", "parsed_cmd": [],
        "status": "completed", "aggregated_output": "boom", "exit_code": 2}),
    );
    log.event(
        "token_count",
        json!({"info": {"last_token_usage": {"total_tokens": 26089}, "model_context_window": 570000}}),
    );
    log.say("msg1", "");
    log.say("msg2", "建好了。");
    let before = log.open();
    assert!(before.open_turn);
    assert_eq!(before.through, 0);
    log.event(
        "task_complete",
        json!({"turn_id": "turn-1", "duration_ms": 42979}),
    );
    let records = log.open();
    assert!(!records.open_turn);
    assert_eq!(records.through, 1);
    let bodies = bodies(&records);
    assert_eq!(bodies.len(), 6);
    assert_eq!(
        bodies[0],
        &Body::User {
            text: "建一个 b.txt\n别解释".into(),
            images: Vec::new()
        }
    );
    match bodies[1] {
        Body::Command {
            command, cwd, exit, ..
        } => {
            assert_eq!(command, "Set-Content b.txt hi");
            assert_eq!(cwd, "C:/work/repo");
            assert_eq!(*exit, Some(0));
        }
        other => panic!("{other:?}"),
    }
    match bodies[2] {
        Body::Tool {
            class,
            target,
            detail,
            output,
            ..
        } => {
            assert_eq!(*class, ToolClass::Read);
            assert_eq!((target.as_str(), detail.as_str()), ("a.md", "b.md"));
            assert!(output.is_empty());
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(records.items[3].item.status, ItemStatus::Failed);
    assert!(matches!(bodies[3], Body::Command { command, cwd, .. }
        if command == "make" && cwd == "/home/me/repo"));
    assert_eq!(
        bodies[4],
        &Body::Assistant {
            text: "建好了。".into()
        }
    );
    assert_eq!(
        bodies[5],
        &Body::Turn {
            ms: 42979,
            outcome: TurnEnd::Done
        }
    );
    let stop = records.items[5].stop.as_ref().unwrap();
    assert_eq!(stop.turn_id.as_deref(), Some("turn-1"));
    assert!(records.items.iter().all(|rec| rec.item.turn == 1));
    let info = records.info.unwrap();
    assert_eq!(info.model.as_deref(), Some("gpt-6.2-sol"));
    assert_eq!(info.effort.as_deref(), Some("low"));
    assert_eq!(info.mode.as_deref(), Some("supervised"));
    assert_eq!(info.title.as_deref(), Some("建一个 b.txt"));
    assert_eq!(info.cwd.as_deref(), Some("C:\\work\\repo"));
    assert_eq!(info.version.as_deref(), Some("0.179.0"));
    assert_eq!(
        info.context,
        Some(ContextUse {
            used: 26089,
            max: 570000
        })
    );
}

#[test]
fn 只给新增的_换了模型马上知道_打断的一轮() {
    let mut log = Log::new("tail");
    log.start("turn-1");
    log.user("u1", "你好");
    let first = log.open();
    assert_eq!(first.items.len(), 1);
    assert!(log.tail(&first).items.is_empty());
    log.say("m1", "你好。");
    log.event(
        "task_complete",
        json!({"turn_id": "turn-1", "duration_ms": 1500}),
    );
    let second = log.tail(&first);
    assert_eq!(second.items.len(), 2);
    assert!(second.info.is_none());
    // 在程序里换了模型、思考深度：还没开下一轮就写了
    log.event(
        "thread_settings_applied",
        json!({"thread_settings": {"model": "gpt-6.3-astra", "reasoning_effort": "high"}}),
    );
    let third = log.tail(&second);
    assert!(third.items.is_empty());
    let info = third.info.as_ref().unwrap();
    assert_eq!(info.model.as_deref(), Some("gpt-6.3-astra"));
    assert_eq!(info.effort.as_deref(), Some("high"));
    // 打断
    log.start("turn-2");
    log.user("u2", "跑很久的事");
    log.event(
        "turn_aborted",
        json!({"turn_id": "turn-2", "reason": "interrupted", "duration_ms": 900}),
    );
    let fourth = log.tail(&third);
    assert_eq!(fourth.through, 2);
    assert_eq!(
        fourth.items.last().unwrap().item.body,
        Body::Turn {
            ms: 900,
            outcome: TurnEnd::Stopped
        }
    );
    // 往前翻
    let page = log.read(RecordsAsk {
        mode: ReadMode::Open,
        limit: 2,
        ..RecordsAsk::default()
    });
    assert_eq!(page.items.len(), 2);
    assert!(page.more_before);
    let earlier = log.read(RecordsAsk {
        mode: ReadMode::Before,
        r#gen: Some(page.r#gen.clone()),
        head: Some(page.head.clone()),
        limit: 10,
        ..RecordsAsk::default()
    });
    assert_eq!(earlier.items.len(), 3);
    assert!(!earlier.more_before);
}

#[test]
fn 改文件_mcp_图片_搜网页_压缩() {
    let mut log = Log::new("kinds");
    log.start("turn-1");
    log.item(json!({"type": "UserMessage", "id": "u1",
        "content": [{"type": "local_image", "path": "C:\\x.png"}]}));
    log.item(
        json!({"type": "FileChange", "id": "f1", "status": "completed",
        "stdout": "", "stderr": "",
        "changes": {
            "C:\\work\\repo\\new.md": {"type": "add", "content": "一\n二\n"},
            "C:\\work\\repo\\old.md": {"type": "update", "move_path": null,
                "unified_diff": "@@ -1,2 +1,2 @@\n 甲\n-乙\n+丙\n"},
        }}),
    );
    log.item(
        json!({"type": "McpToolCall", "id": "m1", "server": "node_repl", "tool": "js",
        "arguments": {"code": "1+1"}, "status": "failed",
        "result": {"content": [{"type": "text", "text": "不行"}], "isError": true}}),
    );
    log.item(json!({"type": "ImageView", "id": "i1", "path": "C:\\x.png"}));
    log.item(
        json!({"type": "Extension", "kind": "web.search", "id": "w1", "query": "rust fmt",
        "action": {"type": "search"}, "results": []}),
    );
    log.item(
        json!({"type": "Reasoning", "id": "rs1", "summary_text": ["先看", "再改"],
        "raw_content": []}),
    );
    log.item(json!({"type": "SomethingNew", "id": "x1"}));
    log.add("compacted", json!({"message": ""}));
    let records = log.open();
    let bodies = bodies(&records);
    assert_eq!(bodies.len(), 7);
    assert!(matches!(bodies[0], Body::User { text, .. } if text == "[图片]"));
    match bodies[1] {
        Body::Edit { files, .. } => {
            assert_eq!(files.len(), 2);
            assert_eq!((files[0].op, files[0].added), (EditOp::Add, 2));
            assert_eq!(
                (files[1].op, files[1].added, files[1].removed),
                (EditOp::Update, 1, 1)
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(
        matches!(bodies[2], Body::Tool { class: ToolClass::Mcp, target, output, .. }
        if target == "node_repl · js" && output == "不行")
    );
    assert_eq!(records.items[2].item.status, ItemStatus::Failed);
    assert!(
        matches!(bodies[3], Body::Tool { class: ToolClass::Read, target, .. } if target == "C:\\x.png")
    );
    assert!(
        matches!(bodies[4], Body::Tool { class: ToolClass::Web, target, .. } if target == "rust fmt")
    );
    assert!(matches!(bodies[5], Body::Reasoning { text } if text == "先看\n\n再改"));
    assert!(matches!(bodies[6], Body::Notice { .. }));
}

#[test]
fn 文件换了一份就换代_没了说没了() {
    let mut log = Log::new("gen");
    log.start("turn-1");
    log.user("u1", "第一份");
    let first = log.open();
    std::fs::write(&log.path, "").unwrap();
    log.time = 30;
    log.add("session_meta", json!({"id": "other", "cwd": "/x"}));
    log.start("turn-1");
    log.user("u9", "第二份");
    let stale = log.tail(&first);
    assert_ne!(stale.r#gen, first.r#gen);
    assert!(stale.items.is_empty());
    let again = log.open();
    assert!(matches!(&again.items[0].item.body, Body::User { text, .. } if text == "第二份"));
    std::fs::remove_file(&log.path).unwrap();
    assert_eq!(log.tail(&again).state, RecordsState::Gone);
}

/// 手动跑：`CODEX_ROLLOUTS=<Codex 的目录> cargo test -p agent-codex 真记录 -- --ignored --nocapture`，把
/// 最近的记录各读一遍，只打出各类条目的条数（不打内容）。
#[test]
#[ignore]
fn 真记录_各读一遍() {
    let Some(home) = std::env::var_os("CODEX_ROLLOUTS") else {
        return;
    };
    let files = crate::locate::rollouts(Path::new(&home), None);
    let books = Books::default();
    let mut kinds: HashMap<&'static str, usize> = HashMap::new();
    let (mut turns, mut open, mut untitled) = (0, 0, 0);
    for path in files.iter().rev().take(200) {
        let records = books.read(
            Some(path),
            &RecordsAsk {
                limit: 2000,
                ..RecordsAsk::default()
            },
        );
        turns += records.through;
        open += usize::from(records.open_turn);
        untitled += usize::from(records.info.is_none_or(|info| info.title.is_none()));
        for rec in &records.items {
            let kind = match &rec.item.body {
                Body::User { .. } => "user",
                Body::Assistant { .. } => "assistant",
                Body::Reasoning { .. } => "reasoning",
                Body::Command { .. } => "command",
                Body::Edit { .. } => "edit",
                Body::Tool { .. } => "tool",
                Body::Turn { .. } => "turn",
                Body::Notice { .. } => "notice",
                Body::Error { .. } => "error",
                _ => "other",
            };
            *kinds.entry(kind).or_default() += 1;
        }
    }
    println!(
        "files {} turns {turns} open {open} untitled {untitled} {kinds:?}",
        files.len().min(200)
    );
}
