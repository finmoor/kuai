//! Codex 的通知和请求怎么变成条目（喂 JSON，不启动程序）。数据照 0.173 的格式编的。

use super::*;
use crate::agent::{Session, Sink};
use crate::sync::LockExt as _;
use fr_core::agent::{Fail, Info, State, Status};

fn session() -> (Arc<Session>, Sink) {
    let session = Session::build(
        "a2".into(),
        fr_core::program::Program::CODEX,
        "codex".into(),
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

fn note(handler: &mut Handler, sink: &Sink, method: &str, params: Value) {
    handler.on_notification(sink, &json!({ "method": method, "params": params }));
}

fn state(session: &Session) -> State {
    session.core.locked().state.clone()
}

#[test]
fn 用量到上限_重置后自动继续() {
    let (session, sink) = session();
    let mut handler = Handler::default();
    let reset = crate::agent::now_ms() / 1000 + 3600;
    let error = json!({ "message": "You've hit your usage limit.", "codexErrorInfo": "usageLimitExceeded" });
    note(
        &mut handler,
        &sink,
        "turn/started",
        json!({ "turn": { "id": "t1" } }),
    );
    note(
        &mut handler,
        &sink,
        "account/rateLimits/updated",
        json!({ "rateLimits": {
            "primary": { "usedPercent": 100, "windowDurationMins": 300, "resetsAt": reset },
            "secondary": { "usedPercent": 40, "windowDurationMins": 10080, "resetsAt": reset + 9000 } } }),
    );
    note(
        &mut handler,
        &sink,
        "error",
        json!({ "error": error, "willRetry": false }),
    );
    note(
        &mut handler,
        &sink,
        "turn/completed",
        json!({ "turn": { "id": "t1", "status": "failed", "error": error } }),
    );
    assert_eq!(
        state(&session).info.resume,
        Some(reset + crate::agent::RESUME_MARGIN)
    );
    // 别的出错不自动继续
    let (session, sink) = self::session();
    let mut handler = Handler::default();
    note(
        &mut handler,
        &sink,
        "turn/completed",
        json!({ "turn": { "id": "t2", "status": "failed", "error": { "message": "boom" } } }),
    );
    assert_eq!(state(&session).info.resume, None);
}

#[test]
fn 一轮里的回复和命令() {
    let (session, sink) = session();
    let mut handler = Handler::default();
    note(
        &mut handler,
        &sink,
        "turn/started",
        json!({ "turn": { "id": "t1" } }),
    );
    assert_eq!(handler.turn.as_deref(), Some("t1"));
    note(
        &mut handler,
        &sink,
        "item/started",
        json!({ "item": { "type": "userMessage", "id": "u", "content": [] } }),
    );
    note(
        &mut handler,
        &sink,
        "item/started",
        json!({ "item": { "type": "agentMessage", "id": "m1", "text": "" } }),
    );
    note(
        &mut handler,
        &sink,
        "item/agentMessage/delta",
        json!({ "itemId": "m1", "delta": "好" }),
    );
    note(
        &mut handler,
        &sink,
        "item/agentMessage/delta",
        json!({ "itemId": "m1", "delta": "的" }),
    );
    assert_eq!(
        state(&session).items[0].body,
        Body::Assistant {
            text: "好的".into()
        }
    );
    note(
        &mut handler,
        &sink,
        "item/completed",
        json!({ "item": { "type": "agentMessage", "id": "m1", "text": "好的。" } }),
    );
    // 读文件的命令：画成「读取」，输出不接
    note(
        &mut handler,
        &sink,
        "item/started",
        json!({ "item": { "type": "commandExecution", "id": "c1", "command": "cat a.md", "cwd": "/w",
            "status": "inProgress", "commandActions": [{ "type": "read", "command": "cat a.md", "name": "a.md", "path": "/w/a.md" }] } }),
    );
    note(
        &mut handler,
        &sink,
        "item/commandExecution/outputDelta",
        json!({ "itemId": "c1", "delta": "secret" }),
    );
    note(
        &mut handler,
        &sink,
        "item/completed",
        json!({ "item": { "type": "commandExecution", "id": "c1", "command": "cat a.md", "cwd": "/w",
            "status": "completed", "exitCode": 0, "aggregatedOutput": "secret",
            "commandActions": [{ "type": "read", "command": "cat a.md", "name": "a.md", "path": "/w/a.md" }] } }),
    );
    // 普通命令，退出码不是 0：失败
    note(
        &mut handler,
        &sink,
        "item/completed",
        json!({ "item": { "type": "commandExecution", "id": "c2", "command": "make", "cwd": "/w",
            "status": "completed", "exitCode": 2, "aggregatedOutput": "boom",
            "commandActions": [{ "type": "unknown", "command": "make" }] } }),
    );
    note(
        &mut handler,
        &sink,
        "turn/plan/updated",
        json!({ "turnId": "t1", "plan": [{ "step": "a", "status": "completed" }, { "step": "b", "status": "inProgress" }] }),
    );
    note(
        &mut handler,
        &sink,
        "thread/tokenUsage/updated",
        json!({ "tokenUsage": { "last": { "totalTokens": 1000 }, "modelContextWindow": 4000 } }),
    );
    note(
        &mut handler,
        &sink,
        "account/rateLimits/updated",
        json!({ "rateLimits": { "primary": { "usedPercent": 37, "windowDurationMins": 10080, "resetsAt": 9 }, "secondary": null } }),
    );
    note(
        &mut handler,
        &sink,
        "turn/completed",
        json!({ "turn": { "id": "t1", "status": "completed" } }),
    );
    let state = state(&session);
    assert_eq!(
        state.items[0].body,
        Body::Assistant {
            text: "好的。".into()
        }
    );
    assert!(matches!(
        &state.items[1].body,
        Body::Tool { class: ToolClass::Read, target, output, .. } if target == "/w/a.md" && output.is_empty()
    ));
    assert_eq!(state.items[2].status, ItemStatus::Failed);
    assert!(
        matches!(&state.items[2].body, Body::Command { exit: Some(2), output, .. } if output == "boom")
    );
    assert!(
        matches!(&state.items[3].body, Body::Todo { todos } if todos[1].state == TodoState::Active)
    );
    assert!(matches!(
        state.items[4].body,
        Body::Turn {
            outcome: TurnEnd::Done,
            ..
        }
    ));
    assert_eq!(
        state.info.context.map(|c| (c.used, c.max)),
        Some((1000, 4000))
    );
    assert_eq!(state.info.limits[0].name, "7d");
    assert_eq!(state.info.limits[0].used, 37);
    assert_eq!(state.info.status, Status::Idle);
    assert_eq!(handler.turn, None);
}

#[test]
fn 批准命令的选项和回答() {
    let (session, sink) = session();
    let mut handler = Handler::default();
    let replies = handler.on_request(
        &sink,
        &json!({ "id": 0, "method": "item/commandExecution/requestApproval", "params": {
            "itemId": "c9", "command": "npm test", "cwd": "/w", "reason": "run tests",
            "availableDecisions": ["accept", { "acceptWithExecpolicyAmendment": { "execpolicy_amendment": ["npm", "test"] } }, "cancel"] } }),
    );
    assert!(replies.is_empty());
    let state = state(&session);
    assert_eq!(state.info.status, Status::Waiting);
    let ask = &state.asks[0];
    assert_eq!(ask.id, "r0");
    assert_eq!(ask.item, "c9");
    let AskKind::Approve {
        choices, detail, ..
    } = &ask.kind
    else {
        panic!()
    };
    assert_eq!(detail, "run tests");
    let kinds: Vec<(ChoiceKind, &str)> =
        choices.iter().map(|c| (c.kind, c.label.as_str())).collect();
    assert_eq!(
        kinds,
        [
            (ChoiceKind::Allow, ""),
            (ChoiceKind::Always, "npm test"),
            (ChoiceKind::Deny, "")
        ]
    );
    // 还没 item/started 的命令先补一条
    assert!(matches!(&state.items[0].body, Body::Command { command, .. } if command == "npm test"));
    // Codex 自己了结了这个请求
    note(
        &mut handler,
        &sink,
        "serverRequest/resolved",
        json!({ "requestId": 0 }),
    );
    assert!(handler.asks.is_empty());
    assert_eq!(state_status(&session), Status::Idle);
}

fn state_status(session: &Session) -> Status {
    session.core.locked().state.info.status
}

#[test]
fn 改文件的对比() {
    let item = json!({ "type": "fileChange", "id": "f1", "status": "completed", "changes": [
        { "path": "/w/new.txt", "kind": { "type": "add" }, "diff": "hello\nworld\n" },
        { "path": "/w/a.rs", "kind": { "type": "update", "move_path": null },
          "diff": "@@ -1,2 +1,2 @@\n fn a() {}\n-fn b() {}\n+fn c() {}\n" },
        { "path": "/w/old.rs", "kind": { "type": "update", "move_path": "/w/new.rs" }, "diff": "" }
    ] });
    let (Body::Edit { files, .. }, status) = item_body(&item, true).unwrap() else {
        panic!()
    };
    assert_eq!(status, ItemStatus::Done);
    assert_eq!((files[0].op, files[0].added), (EditOp::Add, 2));
    assert_eq!(
        (files[1].op, files[1].added, files[1].removed),
        (EditOp::Update, 1, 1)
    );
    assert_eq!(
        (files[2].op, files[2].to.as_str()),
        (EditOp::Move, "/w/new.rs")
    );
}

#[test]
fn windows_上的命令剥掉外壳() {
    let wrapped =
        |inner: &str| format!(r#""C:\\Program Files\\PowerShell\\7\\pwsh.exe" -Command {inner}"#);
    let item = |id: &str, command: String| {
        json!({ "type": "commandExecution", "id": id, "command": command, "cwd": "C:\\w",
            "status": "completed", "exitCode": 0, "aggregatedOutput": "x",
            "commandActions": [{ "type": "unknown", "command": command }] })
    };
    let read = item(
        "c1",
        wrapped(r#""Get-Content -Raw -LiteralPath 'src/a.py'""#),
    );
    let (body, _) = item_body(&read, true).unwrap();
    assert!(matches!(
        &body,
        Body::Tool { class: ToolClass::Read, target, input, output, .. }
            if target == "src/a.py" && input == "Get-Content -Raw -LiteralPath 'src/a.py'" && output.is_empty()
    ));
    let git = item("c2", wrapped("'git status --short'"));
    let (body, _) = item_body(&git, true).unwrap();
    assert!(matches!(&body, Body::Command { command, .. } if command == "git status --short"));
}

#[test]
fn 提问() {
    let (session, sink) = session();
    let mut handler = Handler::default();
    handler.on_request(
        &sink,
        &json!({ "id": "q1", "method": "item/tool/requestUserInput", "params": {
            "itemId": "i", "isBlocking": true,
            "questions": [{ "id": "env", "header": "环境", "question": "部署到哪？",
                "options": [{ "label": "测试", "description": "" }, { "label": "正式" }] }] } }),
    );
    let ask = state(&session).asks[0].clone();
    assert_eq!(ask.id, "rq1");
    let AskKind::Question { questions } = &ask.kind else {
        panic!()
    };
    assert_eq!(questions[0].id, "env");
    assert_eq!(questions[0].options.len(), 2);
    // 不认得的请求回错
    let replies = handler.on_request(
        &sink,
        &json!({ "id": 5, "method": "some/new", "params": {} }),
    );
    assert_eq!(replies[0]["error"]["code"], -32601);
}

#[test]
fn 技能的提法() {
    assert!(mentions("用 $review 看看", "review"));
    assert!(!mentions("用 $reviewer 看看", "review"));
    assert!(mentions("$review", "review"));
    assert_eq!(strip_ansi("\u{1b}[31mERROR\u{1b}[0m x"), "ERROR x");
}

/// 四种模式都写明审批交给谁：用户配置了 `approvals_reviewer = "auto_review"` 时，「每次询问」
/// 「自动接受修改」也得问人。没选过是「自动」。
#[test]
fn 模式和审批() {
    let of = |mode: &str| {
        let policy = policy(mode);
        (policy.approval, policy.sandbox, policy.reviewer)
    };
    assert_eq!(of("supervised"), ("untrusted", "workspace-write", "user"));
    assert_eq!(of("edits"), ("on-request", "workspace-write", "user"));
    assert_eq!(of("auto"), ("on-request", "workspace-write", "auto_review"));
    assert_eq!(of(""), of("auto"));
    assert_eq!(of("full"), ("never", "danger-full-access", "user"));
    let modes = modes();
    let ids: Vec<&str> = modes.iter().map(|mode| mode.id.as_str()).collect();
    assert_eq!(ids, ["supervised", "edits", "auto", "full"]);
    assert!(modes.iter().any(|mode| mode.id == "auto" && mode.default));
}

/// 模型列表里的速度档（0.174 的格式）；配置里的旧名字（`fast`）认成编号。
#[test]
fn 速度档() {
    let list = models(&json!({ "data": [
        { "id": "gpt-6.2-sol", "displayName": "GPT-6.2-Sol", "isDefault": true,
          "supportedReasoningEfforts": [{ "reasoningEffort": "high" }],
          "serviceTiers": [
            { "id": "priority", "name": "Fast", "description": "2x speed, increased usage" },
            { "id": "ultrafast", "name": "Ultrafast", "description": "The fastest" } ] },
        { "id": "gpt-6.2-astra", "displayName": "GPT-6.2-Astra",
          "serviceTiers": [{ "id": "priority", "name": "Fast", "description": "" }] },
        { "id": "old", "displayName": "Old" } ] }));
    let ids = |model: &Model| model.tiers.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&list[0]), ["priority", "ultrafast"]);
    assert_eq!(list[0].tiers[0].name, "Fast");
    assert_eq!(ids(&list[1]), ["priority"]);
    assert!(list[2].tiers.is_empty());
    assert_eq!(configured_tier("fast", &list), "priority");
    assert_eq!(configured_tier("ultrafast", &list), "ultrafast");
    assert_eq!(configured_tier("flex", &list), "flex");
    assert_eq!(
        config_tier(&json!({ "config": { "service_tier": "fast" } }), &list),
        "priority"
    );
    assert_eq!(config_tier(&json!({ "config": {} }), &list), "");
    // 启动时 Codex 报的实际那档：没有是标准
    assert_eq!(tier_of(&json!("priority")), "priority");
    assert_eq!(tier_of(&Value::Null), fr_core::agent::TIER_STANDARD);
}

/// 配置和模型列表谁先回来都认得出配置里的速度档。
#[test]
fn 配置先回来也认得速度档() {
    let (session, sink) = session();
    let mut handler = Handler::default();
    let config = json!({ "config": { "service_tier": "fast" } });
    handler.on_response(&sink, Pending::Config, &config, None);
    assert_eq!(state(&session).caps.tier, "fast");
    let list =
        json!({ "data": [{ "id": "m", "serviceTiers": [{ "id": "priority", "name": "Fast" }] }] });
    handler.on_response(&sink, Pending::Models, &list, None);
    assert_eq!(state(&session).caps.tier, "priority");
}

/// 对话里的用量和左栏同一套换算：往上取整，没写长度的按 5 小时、每周。
#[test]
fn 对话里的用量和左栏口径一样() {
    let (session, sink) = session();
    let mut handler = Handler::default();
    note(
        &mut handler,
        &sink,
        "account/rateLimits/updated",
        json!({ "rateLimits": {
            "primary": { "usedPercent": 99.3, "resetsAt": 5 },
            "secondary": { "usedPercent": 12, "resetsAt": 9 } } }),
    );
    let limits = state(&session).info.limits;
    assert_eq!((limits[0].name.as_str(), limits[0].used), ("5h", 100));
    assert_eq!((limits[1].name.as_str(), limits[1].used), ("7d", 12));
}

/// 用量到上限停下：是用满的那档、等它重置；程序说用满了、各档都没到 100 的，用得最多的那档；不知道
/// 重置时刻的不自动继续。
#[test]
fn 用满后等哪一档重置() {
    let limit = |name: &str, used: u8, resets: Option<u64>| Limit {
        name: name.into(),
        label: String::new(),
        used,
        resets,
    };
    let full = |limits: &[Limit]| full_limit(limits);
    assert_eq!(
        full(&[limit("5h", 100, Some(5)), limit("7d", 40, Some(9))]),
        Some(("5h".into(), Some(5)))
    );
    assert_eq!(
        full(&[limit("5h", 97, Some(5)), limit("7d", 99, Some(9))]),
        Some(("7d".into(), Some(9)))
    );
    assert_eq!(full(&[limit("5h", 99, None)]), Some(("5h".into(), None)));
    assert_eq!(full(&[]), None);
}

/// 额外权限的卡片写出给出去的范围，原因单独一行。
#[test]
fn 额外权限的卡片写出范围() {
    let detail = permissions_detail(
        "要装依赖",
        &json!({ "network": { "enabled": true }, "fileSystem": { "read": ["/a"], "write": ["/b", "/c"] }, "other": 1 }),
    );
    let lines: Vec<&str> = detail.lines().collect();
    assert_eq!(lines[0], "要装依赖");
    assert!(lines.contains(&"网络访问"));
    assert!(lines.contains(&"读取：/a"));
    assert!(lines.contains(&"写入：/b、/c"));
    assert!(lines.contains(&"other: 1"), "认不出的原样列出");
    assert_eq!(lines.last(), Some(&"批准后本轮内有效"));
    assert_eq!(permissions_detail("", &Value::Null), "批准后本轮内有效");
}

/// 中文 Windows 上报错是 GBK 的：以前照 UTF-8 一行行读，读到那行就停了，后面的报错和怎么装都没了。
#[test]
fn 标准错误里有_gbk_的行_后面的也记下() {
    use crate::launch_env::gbk::{gbk, stderr_bytes};
    // 照系统的编码解（这里解不出来的有损解）：GBK 那行后面的也都在
    let tail = Mutex::new(Vec::new());
    keep_stderr(&stderr_bytes()[..], &tail, crate::launch_env::text_of);
    let got = lock(&tail).clone();
    assert_eq!(got.len(), 4, "{got:?}");
    assert_eq!(got[3], "last line");
    // 系统代码页是 GBK 时（中文 Windows）：cmd 报的中文也对
    let tail = Mutex::new(Vec::new());
    keep_stderr(&stderr_bytes()[..], &tail, gbk);
    assert_eq!(
        lock(&tail).clone(),
        [
            "starting",
            "'kuai-no-such' 不是内部或外部命令，也不是可运行的程序",
            "或批处理文件。",
            "last line",
        ]
    );
}

// ---------- 对话可靠性：重试、压缩、出错归类 ----------

fn notices(state: &State) -> Vec<String> {
    (state.items.iter())
        .filter_map(|item| match &item.body {
            Body::Notice { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn 重试时写原因和第几次_出错时只写一条() {
    let (session, sink) = session();
    let mut handler = Handler::default();
    note(
        &mut handler,
        &sink,
        "turn/started",
        json!({ "turn": { "id": "t1" } }),
    );
    note(
        &mut handler,
        &sink,
        "error",
        json!({ "willRetry": true, "error": { "message": "Reconnecting... 2/5",
            "codexErrorInfo": { "responseStreamDisconnected": { "httpStatusCode": null } } } }),
    );
    let retry = state(&session).info.retry.expect("在重试");
    assert_eq!(
        (retry.attempt, retry.max, retry.fail),
        (2, 5, Fail::Network)
    );
    // 不再重试：这一轮结束时写一条（`turn/completed` 带着同一个出错）
    let error = json!({ "message": "stream disconnected", "codexErrorInfo": "serverOverloaded" });
    note(
        &mut handler,
        &sink,
        "error",
        json!({ "willRetry": false, "error": error }),
    );
    note(
        &mut handler,
        &sink,
        "turn/completed",
        json!({ "turn": { "id": "t1", "status": "failed", "error": error } }),
    );
    let after = state(&session);
    let errors: Vec<&Body> = (after.items.iter())
        .map(|item| &item.body)
        .filter(|body| matches!(body, Body::Error { .. }))
        .collect();
    assert!(matches!(
        &errors[..],
        [Body::Error {
            fail: Fail::Overloaded,
            retries: 2,
            ..
        }]
    ));
    assert_eq!(after.info.retry, None);
}

#[test]
fn 出错归类() {
    assert_eq!(
        codex_fail(&json!("contextWindowExceeded"), ""),
        Fail::ContextFull
    );
    assert_eq!(codex_fail(&json!("unauthorized"), ""), Fail::Auth);
    assert_eq!(codex_fail(&json!("usageLimitExceeded"), ""), Fail::Limit);
    assert_eq!(codex_fail(&json!("cyberPolicy"), ""), Fail::Refused);
    assert_eq!(
        codex_fail(
            &json!({ "responseTooManyFailedAttempts": { "httpStatusCode": 529 } }),
            ""
        ),
        Fail::Overloaded
    );
    assert_eq!(
        codex_fail(
            &json!({ "httpConnectionFailed": { "httpStatusCode": null } }),
            ""
        ),
        Fail::Network
    );
    assert_eq!(codex_fail(&Value::Null, "无从判断"), Fail::Other);
    assert_eq!(retry_count("Reconnecting... 3/5"), Some((3, 5)));
    assert_eq!(retry_count("no count"), None);
}

#[test]
fn 压缩时显示正在压缩_压完写前后大小() {
    let (session, sink) = session();
    let mut handler = Handler::default();
    sink.info(|info| {
        info.context = Some(fr_core::agent::Context {
            used: 412_000,
            max: 1_000_000,
        })
    });
    note(
        &mut handler,
        &sink,
        "turn/started",
        json!({ "turn": { "id": "t1" } }),
    );
    let item = json!({ "id": "c1", "type": "contextCompaction" });
    note(&mut handler, &sink, "item/started", json!({ "item": item }));
    assert!(state(&session).info.compacting.is_some());
    note(
        &mut handler,
        &sink,
        "item/completed",
        json!({ "item": item }),
    );
    let after = state(&session);
    assert_eq!(after.info.compacting, None);
    assert_eq!(notices(&after), ["对话已压缩"]);
    note(
        &mut handler,
        &sink,
        "thread/tokenUsage/updated",
        json!({ "tokenUsage": { "last": { "totalTokens": 19_000 }, "modelContextWindow": 1_000_000 } }),
    );
    assert_eq!(
        notices(&state(&session)),
        ["对话已压缩 · 上下文 412k → 19k"]
    );
}

#[test]
fn 用量到上限的那一条写明哪一档() {
    let (session, sink) = session();
    let mut handler = Handler::default();
    let reset = crate::agent::now_ms() / 1000 + 3600;
    note(
        &mut handler,
        &sink,
        "turn/started",
        json!({ "turn": { "id": "t1" } }),
    );
    note(
        &mut handler,
        &sink,
        "account/rateLimits/updated",
        json!({ "rateLimits": {
            "primary": { "usedPercent": 30, "windowDurationMins": 300, "resetsAt": reset - 100 },
            "secondary": { "usedPercent": 100, "windowDurationMins": 10080, "resetsAt": reset } } }),
    );
    let error = json!({ "message": "You've hit your usage limit.", "codexErrorInfo": "usageLimitExceeded" });
    note(
        &mut handler,
        &sink,
        "turn/completed",
        json!({ "turn": { "id": "t1", "status": "failed", "error": error } }),
    );
    let after = state(&session);
    assert!(after.items.iter().any(|item| matches!(
        &item.body,
        Body::Error { fail: Fail::Limit, limit, resets: Some(at), .. } if limit == "7d" && *at == reset
    )));
    assert_eq!(after.info.resume, Some(reset + crate::agent::RESUME_MARGIN));
}
