//! OpenCode 的事件怎么变成条目（喂 JSON，不连服务）。数据照 2.3.2 的格式编的。

use super::*;
use crate::agent::{Session, Sink};
use crate::sync::LockExt as _;
use fr_core::agent::{Fail, Info, State, Status};
use std::io::BufReader;

fn session() -> (Arc<crate::agent::Session>, Sink) {
    let session = Session::build(
        "a3".into(),
        fr_core::program::Program::OPENCODE,
        "opencode".into(),
        "/w#1".into(),
        "/w".into(),
        0,
        None,
        State {
            info: Info {
                status: Status::Idle,
                ..Default::default()
            },
            ..Default::default()
        },
        Default::default(),
    );
    let sink = session.sink();
    (session, sink)
}

fn ev(handler: &mut Handler, sink: &Sink, kind: &str, data: Value) {
    handler.on_event(sink, &json!({ "type": kind, "data": data }));
}

fn state(session: &Session) -> State {
    session.core.locked().state.clone()
}

#[test]
fn 一轮里的回复和工具() {
    let (session, sink) = session();
    let mut handler = Handler {
        window: 1000,
        ..Default::default()
    };
    ev(
        &mut handler,
        &sink,
        "session.execution.started",
        json!({ "sessionID": "s" }),
    );
    ev(
        &mut handler,
        &sink,
        "session.reasoning.started",
        json!({ "assistantMessageID": "m", "ordinal": 0 }),
    );
    ev(
        &mut handler,
        &sink,
        "session.reasoning.ended",
        json!({ "assistantMessageID": "m", "ordinal": 0, "text": "想" }),
    );
    ev(
        &mut handler,
        &sink,
        "session.tool.input.started",
        json!({ "assistantMessageID": "m", "id": "call1", "name": "bash" }),
    );
    ev(
        &mut handler,
        &sink,
        "session.tool.called",
        json!({ "assistantMessageID": "m", "id": "call1", "input": { "command": "ls", "description": "List" } }),
    );
    ev(
        &mut handler,
        &sink,
        "session.tool.progress",
        json!({ "id": "call1", "metadata": { "output": "a\n" } }),
    );
    ev(
        &mut handler,
        &sink,
        "session.tool.success",
        json!({ "id": "call1", "content": [{ "type": "text", "text": "a\nb" }], "metadata": { "output": "a\nb\n", "exit": 0 } }),
    );
    ev(
        &mut handler,
        &sink,
        "session.tool.input.started",
        json!({ "assistantMessageID": "m", "id": "call2", "name": "edit" }),
    );
    ev(
        &mut handler,
        &sink,
        "session.tool.called",
        json!({ "id": "call2", "input": { "filePath": "/w/a.txt", "oldString": "x", "newString": "y" } }),
    );
    ev(
        &mut handler,
        &sink,
        "session.tool.success",
        json!({ "id": "call2", "content": [], "metadata": { "diff": "@@ -1 +1 @@\n-x\n+y\n" } }),
    );
    ev(
        &mut handler,
        &sink,
        "session.text.started",
        json!({ "assistantMessageID": "m", "ordinal": 1 }),
    );
    ev(
        &mut handler,
        &sink,
        "session.text.delta",
        json!({ "assistantMessageID": "m", "ordinal": 1, "delta": "完成" }),
    );
    ev(
        &mut handler,
        &sink,
        "session.step.ended",
        json!({ "tokens": { "input": 100, "output": 20, "reasoning": 0, "cache": { "read": 300, "write": 0 } } }),
    );
    ev(
        &mut handler,
        &sink,
        "session.execution.succeeded",
        json!({ "sessionID": "s" }),
    );
    let state = state(&session);
    assert_eq!(state.items[0].body, Body::Reasoning { text: "想".into() });
    assert!(matches!(&state.items[1].body,
        Body::Command { command, output, exit: Some(0), .. } if command == "ls" && output == "a\nb"));
    assert_eq!(state.items[1].status, ItemStatus::Done);
    let Body::Edit { files, .. } = &state.items[2].body else {
        panic!()
    };
    assert_eq!(
        (
            files[0].hunks[0].old_start,
            files[0].added,
            files[0].removed
        ),
        (1, 1, 1)
    );
    assert_eq!(
        state.items[3].body,
        Body::Assistant {
            text: "完成".into()
        }
    );
    assert!(matches!(
        state.items[4].body,
        Body::Turn {
            outcome: TurnEnd::Done,
            ..
        }
    ));
    assert_eq!(state.info.context.map(|c| c.used), Some(420));
    assert_eq!(state.info.status, Status::Idle);
}

#[test]
fn 批准和表单() {
    let (session, sink) = session();
    let mut handler = Handler::default();
    ev(
        &mut handler,
        &sink,
        "permission.asked",
        json!({ "id": "per1", "sessionID": "s", "action": "bash", "resources": ["rm -rf build"],
                "save": ["rm *"], "source": { "type": "tool", "messageID": "m", "id": "call9" } }),
    );
    let ask = state(&session).asks[0].clone();
    assert_eq!((ask.id.as_str(), ask.item.as_str()), ("pper1", "call9"));
    let AskKind::Approve {
        choices, detail, ..
    } = &ask.kind
    else {
        panic!()
    };
    assert_eq!(detail, "rm -rf build");
    assert_eq!(choices[1].label, "rm *");
    ev(
        &mut handler,
        &sink,
        "permission.replied",
        json!({ "requestID": "per1", "reply": "once" }),
    );
    assert!(state(&session).asks.is_empty());
    ev(
        &mut handler,
        &sink,
        "form.created",
        json!({ "form": { "id": "frm1", "sessionID": "s", "title": "选择", "fields": [
            { "key": "env", "type": "string", "title": "环境", "options": [{ "value": "test", "label": "测试" }] },
            { "key": "go", "type": "boolean", "title": "现在部署" },
            { "key": "note", "type": "string", "title": "备注" }
        ] } }),
    );
    let ask = state(&session).asks[0].clone();
    let AskKind::Question { questions } = &ask.kind else {
        panic!()
    };
    assert_eq!(questions.len(), 3);
    assert_eq!(questions[0].options[0].label, "test");
    assert_eq!(questions[1].options.len(), 2);
    assert!(questions[2].other && questions[2].options.is_empty());
    assert!(
        matches!(handler.asks.get("ffrm1"), Some(Pending::Form(id, fields)) if id == "frm1" && fields[1].1 == "boolean")
    );
}

/// 本机的假服务：第 n 个请求回 `bodies[n]`（多出来的回最后一个），返回端口和已回答的请求数。
fn fake_server(bodies: Vec<&'static str>) -> (u16, Arc<std::sync::atomic::AtomicUsize>) {
    use std::io::{BufRead as _, Read as _, Write as _};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let served = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = served.clone();
    std::thread::spawn(move || {
        for (n, stream) in listener.incoming().enumerate() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut line, mut length) = (String::new(), 0);
            loop {
                line.clear();
                reader.read_line(&mut line).unwrap();
                if let Some(n) = line.strip_prefix("Content-Length:") {
                    length = n.trim().parse().unwrap();
                }
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            // 回答之前记上：对面读完回答时这里已经算过了
            count.fetch_add(1, Ordering::SeqCst);
            let reply = bodies[n.min(bodies.len() - 1)];
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", reply.len());
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(reply.as_bytes()).unwrap();
        }
    });
    (port, served)
}

#[test]
fn 模型列表_服务刚起来是空的_等加载完再读() {
    // 2.4.3：听上端口以后才去加载各家的模型，头一两秒问到的是空的
    let (port, served) = fake_server(vec![
        r#"{"location":{"directory":"/w"},"data":[]}"#,
        r#"{"location":{"directory":"/w"},"data":[{"providerID":"openai","id":"gpt-6.2-sol","name":"GPT"}]}"#,
    ]);
    let http = Http::new(port, "opencode", "p");
    let list = model_list(&http, Instant::now() + Duration::from_secs(10)).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(served.load(Ordering::SeqCst), 2);
}

#[test]
fn 模型列表_过了等待时间是空的就不再问() {
    let (port, served) = fake_server(vec![r#"{"data":[]}"#]);
    let http = Http::new(port, "opencode", "p");
    assert!(model_list(&http, Instant::now()).unwrap().is_empty());
    assert_eq!(served.load(Ordering::SeqCst), 1);
}

#[test]
fn 模型列表_回答读不懂是错_不当成没有模型() {
    let (port, _) = fake_server(vec![r#"{"error":"boom"}"#]);
    let http = Http::new(port, "opencode", "p");
    assert!(model_list(&http, Instant::now()).is_err());
}

#[test]
fn 版本号在顶层() {
    assert_eq!(
        version_of(&json!({ "version": "2.4.3", "pid": 1 })).as_deref(),
        Some("2.4.3")
    );
    assert_eq!(
        version_of(&json!({ "data": { "version": "2.3.2" } })).as_deref(),
        Some("2.3.2")
    );
    assert_eq!(version_of(&json!({})), None);
}

#[test]
fn 模型名() {
    assert_eq!(
        model_ref("openai/gpt-6.2-sol", "high"),
        Some(json!({ "providerID": "openai", "id": "gpt-6.2-sol", "variant": "high" }))
    );
    assert_eq!(model_ref("", ""), None);
    assert_eq!(agent_of("plan"), "plan");
    assert_eq!(agent_of("edits"), "build");
}

/// 事件流断过：照服务现在的样子校准，已经答了的收起、新来的补上，服务那边停了的这一轮收尾。
#[test]
fn 事件流重连后校准待答和这一轮() {
    let (session, sink) = session();
    let mut handler = Handler::default();
    ev(&mut handler, &sink, "session.execution.started", json!({}));
    ev(
        &mut handler,
        &sink,
        "permission.asked",
        json!({ "id": "old", "sessionID": "s", "action": "bash", "resources": ["ls"] }),
    );
    let permission =
        json!({ "id": "new", "sessionID": "s", "action": "edit", "resources": ["a.rs"] });
    let form = json!({ "id": "f1", "sessionID": "s", "title": "选", "fields": [{ "key": "k", "type": "string" }] });
    handler.resync(&sink, Some(true), Some(vec![permission]), Some(vec![form]));
    let asks: Vec<String> = (state(&session).asks.iter())
        .map(|ask| ask.id.clone())
        .collect();
    assert_eq!(asks, ["pnew", "ff1"], "答了的收起，断着时来的补上");
    assert!(handler.turn);
    // 读不到的那项不动；服务那边停了：收尾，写一句
    handler.resync(&sink, Some(false), None, None);
    assert!(!handler.turn);
    let state = state(&session);
    assert!(state.asks.is_empty(), "这一轮完了，待答的跟着收起");
    assert!((state.items.iter()).any(|item| matches!(&item.body, Body::Notice { warn: true, .. })));
    assert_ne!(state.info.status, Status::Running);
}

/// 接着用原会话：休眠时换了的模型、深度、模式和会话现在的不一样才补交。
#[test]
fn 恢复时补交休眠时换的设置() {
    let start = |model: &str, effort: &str, mode: &str| StartArgs {
        command: "opencode".into(),
        cwd: "/w".into(),
        term: String::new(),
        model: model.into(),
        effort: effort.into(),
        mode: mode.into(),
        tier: String::new(),
        resume: "ses1".into(),
        prefs: Default::default(),
    };
    let found = json!({ "model": { "providerID": "openai", "id": "gpt", "variant": "low" }, "agent": "build" });
    let (set, actual) = catch_up_set(&found, &start("openai/gpt", "low", "edits"));
    assert!(set.model.is_none() && set.mode.is_none(), "一样的不补交");
    assert_eq!(actual.0, "openai/gpt");
    let (set, actual) = catch_up_set(&found, &start("openai/gpt", "high", "plan"));
    assert_eq!(set.model.as_deref(), Some("openai/gpt"));
    assert_eq!(set.effort.as_deref(), Some("high"));
    assert_eq!(set.mode.as_deref(), Some("plan"));
    assert_eq!(
        actual,
        ("openai/gpt".into(), "low".into(), "edits".into()),
        "交不成照实际的"
    );
    // 会话里读不出模型的不动
    let (set, _) = catch_up_set(&json!({}), &start("openai/gpt", "high", "plan"));
    assert!(set.model.is_none() && set.mode.is_none());
}

/// 中文 Windows 上报错是 GBK 的：以前照 UTF-8 一行行读，读到那行就停了，后面的报错没了，说「在听了」
/// 的那行也等不到。
#[test]
fn 服务输出里有_gbk_的行_后面的也读() {
    use crate::launch_env::gbk::{gbk, stderr_bytes};
    let mut bytes = stderr_bytes();
    bytes.extend_from_slice(b"opencode server listening on http://127.0.0.1:4096\n");
    for decode in [crate::launch_env::text_of as fn(&[u8]) -> String, gbk] {
        let (tail, (tx, rx)) = (Mutex::new(Vec::new()), mpsc::channel());
        keep_output(&bytes[..], &tail, &tx, decode);
        assert!(rx.try_recv().is_ok());
        let got = lock(&tail).clone();
        assert_eq!(got.len(), 5, "{got:?}");
        assert_eq!(got[3], "last line");
    }
    let (tail, (tx, _rx)) = (Mutex::new(Vec::new()), mpsc::channel());
    keep_output(&bytes[..], &tail, &tx, gbk);
    assert_eq!(
        lock(&tail)[1],
        "'kuai-no-such' 不是内部或外部命令，也不是可运行的程序"
    );
}

// ---------- 对话可靠性：重试、压缩、出错归类 ----------

#[test]
fn 重试_压缩_出错归类() {
    let (session, sink) = session();
    let mut handler = Handler {
        window: 1_000_000,
        ..Default::default()
    };
    ev(
        &mut handler,
        &sink,
        "session.execution.started",
        json!({ "sessionID": "s" }),
    );
    let at = crate::agent::now_ms() + 8000;
    ev(
        &mut handler,
        &sink,
        "session.retry.scheduled",
        json!({ "sessionID": "s", "attempt": 3, "at": at,
            "error": { "name": "APIError", "data": { "message": "Overloaded", "statusCode": 529 } } }),
    );
    let retry = state(&session).info.retry.expect("在重试");
    assert_eq!(
        (retry.attempt, retry.at, retry.fail),
        (3, Some(at), Fail::Overloaded)
    );
    // 压缩：开始、压完，下次报上下文时补上压完的大小
    sink.info(|info| {
        info.context = Some(fr_core::agent::Context {
            used: 412_000,
            max: 1_000_000,
        })
    });
    ev(
        &mut handler,
        &sink,
        "session.compaction.started",
        json!({ "sessionID": "s", "reason": "auto" }),
    );
    assert!(state(&session).info.compacting.is_some());
    ev(
        &mut handler,
        &sink,
        "session.compaction.ended",
        json!({ "sessionID": "s", "reason": "auto" }),
    );
    ev(
        &mut handler,
        &sink,
        "session.step.ended",
        json!({ "sessionID": "s", "tokens": { "input": 19000, "output": 0 } }),
    );
    let after = state(&session);
    assert_eq!(after.info.compacting, None);
    assert!(after.items.iter().any(|item| matches!(
        &item.body,
        Body::Notice { text, .. } if text == "对话已压缩 · 上下文 412k → 19k"
    )));
    // 出错：登录失效
    ev(
        &mut handler,
        &sink,
        "session.execution.failed",
        json!({ "sessionID": "s", "error": { "name": "ProviderAuthError",
            "data": { "message": "token expired" } } }),
    );
    let after = state(&session);
    assert!(after.items.iter().any(|item| matches!(
        &item.body,
        Body::Error {
            fail: Fail::Auth,
            ..
        }
    )));
    assert_eq!(after.info.turn, None);
}
