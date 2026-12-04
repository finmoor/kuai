//! OpenCode 的事件怎么变成条目（喂 JSON，不连服务）。数据照 2.3.2 的格式编的。

use super::*;
use crate::agent::{Session, Sink};
use fr_core::agent::{Info, State, Status};

fn session() -> (Arc<crate::agent::Session>, Sink) {
    let session = Session::build(
        "a3".into(),
        fr_core::agent::Agent::OpenCode,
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
    session.core.lock().unwrap().state.clone()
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
