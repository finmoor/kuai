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

    /// 发给模型的原文：字段的先后照真的写（读的时候只看一行的开头认是哪一类）。
    fn raw(&mut self, kind: &str, rest: &str, content: Value) {
        use std::io::Write as _;
        self.time += 1;
        let at = format!("2026-12-20T09:00:{:02}.000Z", self.time);
        let mut file = (std::fs::OpenOptions::new().append(true))
            .open(&self.path)
            .unwrap();
        writeln!(
            file,
            "{{\"timestamp\":\"{at}\",\"ordinal\":{},\"type\":\"response_item\",\"payload\":{{\"type\":\"{kind}\",\"id\":\"r1\",{rest}:{content}}}}}",
            self.time
        )
        .unwrap();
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
    log.event(
        "task_complete",
        json!({"turn_id": "turn-1", "duration_ms": 42979}),
    );
    let records = log.open();
    assert!(!records.open_turn);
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
    assert_eq!(records.items[5].stop, Some(Stop::Done));
    assert!(records.items.iter().all(|rec| rec.item.turn == 1));
    let info = records.info.unwrap();
    assert_eq!(info.model.as_deref(), Some("gpt-6.2-sol"));
    assert_eq!(info.effort.as_deref(), Some("low"));
    assert_eq!(info.mode.as_deref(), Some("supervised"));
    assert_eq!(info.title.as_deref(), Some("建一个 b.txt"));
    assert_eq!(info.cwd.as_deref(), Some("C:\\work\\repo"));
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
    assert!(matches!(bodies[5], Body::Reasoning { text, .. } if text == "先看\n\n再改"));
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
    let mut kinds: std::collections::HashMap<&'static str, usize> = Default::default();
    let (mut open, mut untitled) = (0, 0);
    for path in files.iter().rev().take(200) {
        let records = books.read(
            Some(path),
            &RecordsAsk {
                limit: 2000,
                ..RecordsAsk::default()
            },
        );
        open += usize::from(records.open_turn);
        untitled += usize::from(records.info.is_none_or(|info| info.title.is_none()));
        for rec in &records.items {
            // 看的图、发的图：有几条带着图、取得出来
            if let Body::User { images, .. } | Body::Tool { images, .. } = &rec.item.body {
                for one in images {
                    let data = image(path, &one.id).expect("取得出图");
                    assert_eq!(data.mime, one.mime);
                    assert!(fr_core::b64::decode(&data.data).is_some());
                    *kinds.entry("image").or_default() += 1;
                }
                if matches!(&rec.item.body, Body::Tool { name, .. } if name == "imageView")
                    && images.is_empty()
                {
                    *kinds.entry("image-missing").or_default() += 1;
                }
            }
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
        "files {} open {open} untitled {untitled} {kinds:?}",
        files.len().min(200)
    );
}

#[test]
fn 出错的一轮_写明原因_不当成做完() {
    let mut log = Log::new("fault");
    // 0.179：错写在 task_complete 里
    log.start("turn-1");
    log.user("u1", "你好");
    log.event(
        "task_complete",
        json!({"turn_id": "turn-1", "last_agent_message": null, "duration_ms": 34, "error": {
            "message": "We’re currently experiencing high demand.",
            "codex_error_info": "internal_server_error"}}),
    );
    // 以前：先单写一行 error
    let used = json!({"message": "You've hit your usage limit.", "codex_error_info": "usage_limit_exceeded"});
    log.start("turn-2");
    log.user("u2", "接着");
    log.event("error", used.clone());
    log.event(
        "task_complete",
        json!({"turn_id": "turn-2", "duration_ms": 5, "error": used}),
    );
    // 下一轮好了：不带着上一轮的错
    log.start("turn-3");
    log.user("u3", "再来");
    log.event(
        "task_complete",
        json!({"turn_id": "turn-3", "duration_ms": 5}),
    );
    let records = log.open();
    let ends: Vec<_> = (records.items.iter())
        .filter_map(|rec| match &rec.item.body {
            Body::Error { fail, .. } => Some((Some(*fail), None)),
            Body::Turn { .. } => Some((None, rec.stop)),
            _ => None,
        })
        .collect();
    assert_eq!(
        ends,
        [
            (Some(Fail::Server), None),
            (None, Some(Stop::Error)),
            (Some(Fail::Limit), None),
            (None, Some(Stop::Limit)),
            (None, Some(Stop::Done)),
        ]
    );
}

#[test]
fn 出的错照种类和状态码归类() {
    let of = |info: Value, text: &str| blame(&info, text);
    let http = |kind: &str, status: Value| json!({ kind: { "http_status_code": status } });
    assert_eq!(
        of(json!("context_window_exceeded"), "x"),
        (Fail::ContextFull, Stop::Error)
    );
    assert_eq!(of(json!("unauthorized"), "x"), (Fail::Auth, Stop::Auth));
    assert_eq!(
        of(http("response_stream_disconnected", Value::Null), "x"),
        (Fail::Network, Stop::Error)
    );
    assert_eq!(
        of(http("http_connection_failed", json!(401)), "x"),
        (Fail::Auth, Stop::Auth)
    );
    assert_eq!(
        of(http("response_too_many_failed_attempts", json!(429)), "x"),
        (Fail::RateLimited, Stop::Error)
    );
    // 没见过的、旧版没写种类的
    assert_eq!(of(json!("something_new"), "x"), (Fail::Other, Stop::Error));
    assert_eq!(
        of(Value::Null, "You've hit your usage limit."),
        (Fail::Limit, Stop::Limit)
    );
}

#[test]
fn 正文里图片的记号只去掉程序写的() {
    let text = "看 [Image #1] 和 [Image #2]，写着「[Image #1]」的照留";
    let mark = |start: usize| {
        json!({"byte_range": {"start": start, "end": start + 10},
            "placeholder": &text[start..start + 10]})
    };
    let at = |mark: &str| text.find(mark).unwrap();
    let item = json!({"type": "UserMessage", "content": [
        {"type": "text", "text": text, "text_elements": [mark(at("[Image #1]")), mark(at("[Image #2]")),
            // 不是图片的、位置不对的不管
            {"byte_range": {"start": 0, "end": 3}, "placeholder": "看"},
            {"byte_range": {"start": 900, "end": 910}, "placeholder": "[Image #9]"}]},
        {"type": "text", "text": "第二段"}]});
    let want = "看 和 ，写着「[Image #1]」的照留\n第二段";
    assert_eq!(user_text(&item), want);
}

#[test]
fn 生成的图直接摆出来_原文里那一份不算成下一张看的() {
    let mut log = Log::new("made");
    log.start("turn-1");
    log.item(
        json!({"type": "UserMessage", "id": "u1", "content": [{"type": "text", "text": "画一张"}]}),
    );
    let made = fr_core::b64::encode(b"\xff\xd8\xffmade");
    log.item(
        json!({"type": "Extension", "kind": "image_gen.generation", "id": "g1",
        "status": "completed", "revisedPrompt": "一张封面", "result": made,
        "savedPath": "C:\\x\\g1.png"}),
    );
    log.item(json!({"type": "ImageView", "id": "v1", "path": "C:\\x\\a.png"}));
    let part = |data: &str| json!({"type": "input_image", "image_url": format!("data:image/png;base64,{data}")});
    let seen = fr_core::b64::encode(b"seen");
    log.raw(
        "custom_tool_call_output",
        r#""call_id":"c1","output""#,
        json!([part(&made), part(&seen)]),
    );
    log.item(
        json!({"type": "Extension", "kind": "image_gen.generation", "id": "g2",
        "status": "failed", "result": "", "failure": "blocked"}),
    );
    let all = log.books.read(Some(&log.path), &RecordsAsk::default());
    let shot = |at: usize| match &all.items[at].item.body {
        Body::Tool { images, input, .. } => (images.clone(), input.clone()),
        other => panic!("{other:?}"),
    };
    let get = |at: usize| image(&log.path, &shot(at).0[0].id).unwrap();
    assert_eq!((get(1).mime.as_str(), get(1).data), ("image/jpeg", made));
    assert_eq!(shot(1).1, "一张封面");
    assert_eq!(shot(1).0.len(), 1);
    assert_eq!(get(2).data, seen);
    assert!(shot(3).0.is_empty());
}

#[test]
fn 看的图_发的图从原文里取() {
    let png = |text: &str| {
        let data = fr_core::b64::encode(text.as_bytes());
        json!({"type": "input_image", "image_url": format!("data:image/png;base64,{data}"), "detail": "original"})
    };
    let view = |id: &str, name: &str| json!({"type": "ImageView", "id": id, "path": format!("file:///C:/work/a%20b/{name}")});
    let mut log = Log::new("shots");
    log.start("turn-1");
    log.raw(
        "message",
        r#""role":"user","content""#,
        json!([{"type": "input_text", "text": "<image name=[Image #1]>"}, png("sent"),
            {"type": "input_text", "text": "</image>"}]),
    );
    // 正文里的记号照 `text_elements` 去掉
    log.item(json!({"type": "UserMessage", "id": "u1",
        "content": [{"type": "local_image", "path": "C:\\gone.png"},
            {"type": "text", "text": "[Image #1]", "text_elements":
                [{"byte_range": {"start": 0, "end": 10}, "placeholder": "[Image #1]"}]}]}));
    log.item(view("v1", "1.png"));
    log.item(view("v2", "2.png"));
    let images = |rec: &RecItem| match &rec.item.body {
        Body::User { images, .. } | Body::Tool { images, .. } => images.clone(),
        other => panic!("{other:?}"),
    };
    let first = log.books.read(Some(&log.path), &RecordsAsk::default());
    assert!(images(&first.items[1]).is_empty(), "图还没写进来");

    // 别的输出、没有图的不算；一次带几张的照先后给
    log.raw(
        "function_call_output",
        r#""call_id":"c0","output""#,
        json!([{"type": "input_text", "text": "no image"}]),
    );
    log.raw(
        "custom_tool_call_output",
        r#""call_id":"c1","output""#,
        json!([{"type": "input_text", "text": "ok"}, png("one"), png("two")]),
    );
    log.item(
        json!({"type": "McpToolCall", "id": "p1", "server": "shot", "tool": "take", "arguments": {},
        "status": "completed", "result": {"content": [
            {"type": "text", "text": "done"},
            {"type": "image", "mimeType": "image/jpeg", "data": fr_core::b64::encode(b"mcp")}]}}),
    );
    let tail = log.books.read(
        Some(&log.path),
        &RecordsAsk {
            mode: ReadMode::Tail,
            r#gen: Some(first.r#gen.clone()),
            tail: Some(first.tail.clone()),
            ..RecordsAsk::default()
        },
    );
    assert_eq!(tail.items.len(), 3, "图读到了的那两条、新的一条");
    let all = log.books.read(Some(&log.path), &RecordsAsk::default());
    let Body::User { text, .. } = &all.items[0].item.body else {
        panic!()
    };
    assert!(text.is_empty());
    let Body::Tool { target, .. } = &all.items[1].item.body else {
        panic!()
    };
    assert_eq!(target, "C:/work/a b/1.png");
    let got: Vec<(String, String)> = (all.items.iter())
        .flat_map(images)
        .map(|one| {
            let data = image(&log.path, &one.id).unwrap();
            assert_eq!(data.mime, one.mime);
            let text = fr_core::b64::decode(&data.data).unwrap();
            (one.mime, String::from_utf8(text).unwrap())
        })
        .collect();
    let want = [
        ("image/png", "sent"),
        ("image/png", "one"),
        ("image/png", "two"),
        ("image/jpeg", "mcp"),
    ];
    assert_eq!(
        got,
        want.map(|(mime, text)| (mime.to_string(), text.to_string()))
    );
    for id in ["", "0:0", "7:0", "x:1", "999999999:0"] {
        assert!(image(&log.path, id).is_none(), "{id}");
    }
}

#[test]
fn 终端里敲的命令_写出敲的那句和输出() {
    let mut log = Log::new("typed");
    log.start("turn-1");
    log.item(
        json!({"type": "CommandExecution", "id": "exec-1", "source": "user_shell",
        "command": ["bash", "-lc", "cat a.md"], "cwd": "file:///home/me/repo",
        "parsed_cmd": [{"type": "read", "cmd": "cat a.md", "name": "a.md", "path": "a.md"}],
        "status": "completed", "aggregated_output": "第一行", "exit_code": 0}),
    );
    let records = log.open();
    let [
        Body::User { text, .. },
        Body::Command {
            command, output, ..
        },
    ] = bodies(&records)[..]
    else {
        panic!("{:?}", bodies(&records))
    };
    assert_eq!(
        (text.as_str(), command.as_str(), output.as_str()),
        ("!cat a.md", "cat a.md", "第一行")
    );
    assert_ne!(records.items[0].item.id, records.items[1].item.id);
}

#[test]
fn 派出去的子代理_列在会话信息里_做的几步挂在派它的那一步上() {
    use fr_plugin::proto::ReadMode;
    let home = std::env::temp_dir().join(format!("agent-codex-subs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let day = home.join("sessions/2026/12/20");
    std::fs::create_dir_all(&day).unwrap();
    // 会话号里的时刻是 2026-12-20
    let (root, helper) = (
        "01a292ad-e680-7000-8000-000000000001",
        "01a292ad-e680-7000-8000-000000000002",
    );
    let file = |id: &str| day.join(format!("rollout-2026-12-20T09-00-00-{id}.jsonl"));
    let write = |id: &str, second: u32, kind: &str, payload: Value| {
        use std::io::Write as _;
        let mut file = (std::fs::OpenOptions::new().create(true).append(true))
            .open(file(id))
            .unwrap();
        // 字段的先后照真的写：读的时候只看一行的开头认是哪一类
        let rest = payload.to_string();
        let kind_of = payload["type"].as_str().unwrap_or_default();
        let head = match payload["name"].as_str() {
            Some(name) => format!("\"type\":\"{kind_of}\",\"name\":\"{name}\","),
            None => format!("\"type\":\"{kind_of}\","),
        };
        writeln!(
            file,
            "{{\"timestamp\":\"2026-12-20T09:00:{second:02}.000Z\",\"type\":\"{kind}\",\"payload\":{{{head}{}}}",
            &rest[1..]
        )
        .unwrap();
    };
    let item = |id: &str, second: u32, item: Value| {
        write(
            id,
            second,
            "event_msg",
            json!({"type": "item_completed", "item": item}),
        );
    };
    write(
        root,
        1,
        "session_meta",
        json!({"id": root, "session_id": root, "cwd": "/repo", "thread_source": "user"}),
    );
    write(root, 2, "event_msg", json!({"type": "task_started"}));
    item(
        root,
        2,
        json!({"type": "UserMessage", "id": "u1", "content": [{"type": "text", "text": "派一个"}]}),
    );
    write(
        root,
        3,
        "response_item",
        json!({"type": "function_call", "name": "spawn_agent", "call_id": "c1",
               "arguments": "{\"task_name\":\"helper\",\"message\":\"看看改了什么\\n细节\"}"}),
    );
    let activity = |second: u32, id: &str, kind: &str| {
        item(
            root,
            second,
            json!({"type": "SubAgentActivity", "id": id, "kind": kind,
                   "agent_thread_id": helper, "agent_path": "/root/helper"}),
        );
    };
    activity(3, "c1", "started");
    write(root, 4, "event_msg", json!({"type": "task_complete"}));

    // 带着前文派的：开头照抄着主对话的
    write(
        helper,
        3,
        "session_meta",
        json!({"id": helper, "session_id": root, "cwd": "/repo", "thread_source": "subagent",
               "agent_path": "/root/helper"}),
    );
    write(
        helper,
        3,
        "session_meta",
        json!({"id": root, "session_id": root}),
    );
    write(helper, 3, "event_msg", json!({"type": "task_started"}));
    write(helper, 3, "event_msg", json!({"type": "turn_aborted"}));
    write(helper, 3, "event_msg", json!({"type": "task_started"}));
    let message = |payload: &str| {
        json!({"type": "agent_message", "id": "m1", "author": "/root", "recipient": "/root/helper",
               "content": [
                   {"type": "input_text", "text": "Message Type: NEW_TASK\nSender: /root\nPayload:\n"},
                   {"type": "encrypted_content", "encrypted_content": payload}]})
    };
    write(helper, 4, "response_item", message("看看改了什么\n细节"));
    item(
        helper,
        5,
        json!({"type": "CommandExecution", "id": "x1", "command": ["git", "status"],
               "status": "completed", "exit_code": 0, "aggregated_output": "很长的输出"}),
    );

    let books = Books::default();
    let path = file(root);
    let open = books.read(Some(&path), &RecordsAsk::default());
    let info = open.info.clone().unwrap();
    let going = info.subs.unwrap();
    assert_eq!(going.len(), 1);
    let talk = &going[0].talk;
    assert_eq!(
        (
            talk.id.as_str(),
            talk.name.as_str(),
            talk.title.as_str(),
            talk.steps
        ),
        (helper, "helper", "看看改了什么", 1)
    );
    assert_eq!(books.outside(&path), std::slice::from_ref(&day));
    let spawn = |records: &Records| -> (Sub, String) {
        let found = records.items.iter().find_map(|rec| match &rec.item.body {
            Body::Tool { sub, output, .. } => Some((sub.clone().unwrap(), output.clone())),
            _ => None,
        });
        found.expect("派它的那一步")
    };
    let (sub, output) = spawn(&open);
    assert_eq!(
        (sub.id.as_str(), sub.total, output.as_str()),
        (helper, 1, "")
    );
    assert!(matches!(&sub.steps[0].body, Body::Command { output, .. } if output.is_empty()));

    // 它自己的对话：照抄的前文不要，派它的话当成用户说的
    let own = subs::record_of(&path, helper).unwrap();
    let side = books.read(Some(&own), &RecordsAsk::default());
    let kinds: Vec<&Body> = side.items.iter().map(|rec| &rec.item.body).collect();
    assert!(matches!(kinds[0], Body::User { text, .. } if text == "看看改了什么\n细节"));
    assert!(matches!(kinds[1], Body::Command { .. }));
    assert_eq!(kinds.len(), 2);
    assert!(side.open_turn);

    // 做完了：不再列，最后的回答写到那一步上
    item(
        helper,
        6,
        json!({"type": "AgentMessage", "id": "a1", "content": [{"type": "Text", "text": "改了两处"}]}),
    );
    write(helper, 7, "event_msg", json!({"type": "task_complete"}));
    activity(7, "done-1", "completed");
    let ask = RecordsAsk {
        mode: ReadMode::Tail,
        r#gen: Some(open.r#gen.clone()),
        tail: Some(open.tail.clone()),
        ..RecordsAsk::default()
    };
    let tail = books.read(Some(&path), &ask);
    assert_eq!(tail.info.clone().unwrap().subs, Some(Vec::new()));
    assert_eq!(spawn(&tail).1, "改了两处");
    assert!(books.outside(&path).is_empty());

    // 又给它发了话：接着干，又列出来
    activity(8, "c2", "interacted");
    write(helper, 8, "event_msg", json!({"type": "task_started"}));
    write(helper, 8, "response_item", message("再查一遍\n细节"));
    let again = books.read(Some(&path), &RecordsAsk::default());
    let again = again.info.unwrap().subs.unwrap();
    assert_eq!(again.len(), 1);
    // 时长、步数从这一轮算起，写这一次派的话
    let now = &again[0].talk;
    assert_eq!((now.title.as_str(), now.steps), ("再查一遍", 0));
    assert_eq!(now.at, talk.at + 4000);

    // 加密的话读不出；别的对话的不给看
    let sealed = "gAAAAABq".repeat(12);
    assert_eq!(subs::said(&message(&sealed)), None);
    let other = "01a292ad-e680-7000-8000-000000000003";
    write(
        other,
        9,
        "session_meta",
        json!({"id": other, "session_id": other}),
    );
    assert_eq!(subs::record_of(&path, other), None);
    let _ = std::fs::remove_dir_all(&home);
}
