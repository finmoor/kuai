//! ACP 的通知和请求怎么变成条目（喂 JSON，不启动程序）。数据照 agy 1.5.27 实际发的编的。

use super::*;
use crate::agent::{Session, Sink};
use crate::sync::LockExt as _;
use fr_core::agent::{Info, State, Status};

fn session() -> (Arc<Session>, Sink) {
    let session = Session::build(
        "a3".into(),
        fr_core::agent::Agent::Agy,
        "agy".into(),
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

fn update(handler: &mut Handler, sink: &Sink, update: Value) {
    handler.on_update(sink, &update);
}

fn state(session: &Session) -> State {
    session.core.locked().state.clone()
}

#[test]
fn 模型按思考深度并起来() {
    let list = [
        ("gemini-4-hydrogen-high", "Gemini 4 Hydrogen (High)"),
        ("gemini-4-hydrogen-xhigh", "Gemini 4 Hydrogen (XHigh)"),
        ("gemini-4-hydrogen-medium", "Gemini 4 Hydrogen (Medium)"),
        ("gemini-4-hydrogen-low", "Gemini 4 Hydrogen (Low)"),
        ("other-model", "Other"),
    ]
    .map(|(id, name)| (id.to_string(), name.to_string()));
    let models = group_models(&list, "gemini-4-hydrogen-high");
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].id, "gemini-4-hydrogen");
    assert_eq!(models[0].name, "Gemini 4 Hydrogen");
    assert_eq!(models[0].efforts, ["low", "medium", "high", "xhigh"]);
    assert_eq!(models[0].effort, "high");
    assert!(models[0].default && !models[1].default);
    assert!(models[1].efforts.is_empty());
    // 不知道现在用的（问 `agy models` 的）：第一个当默认
    assert!(group_models(&list, "")[0].default);
    assert_eq!(
        split_effort("gemini-4-hydrogen-low"),
        ("gemini-4-hydrogen", "low")
    );
    assert_eq!(split_effort("gpt-5"), ("gpt-5", ""));
    assert_eq!(
        join_effort("gemini-4-hydrogen", "medium"),
        "gemini-4-hydrogen-medium"
    );
    assert_eq!(local_path("/C:/w/a.txt"), "C:/w/a.txt");
    assert_eq!(local_path("/home/a"), "/home/a");
}

#[test]
fn 模式对上程序的_完全访问是我们自己放行() {
    let available =
        json!([{ "id": "default" }, { "id": "accept-edits" }, { "id": "auto" }, { "id": "plan" }]);
    let ids: Vec<String> = modes(&available).into_iter().map(|mode| mode.id).collect();
    assert_eq!(ids, ["supervised", "edits", "auto", "plan", "full"]);
    assert_eq!(mode_id("full"), "auto");
    assert_eq!(mode_id("supervised"), "default");
    assert_eq!(our_mode("accept-edits"), Some("edits"));
}

#[test]
fn 逐字的回复_工具调用_一轮结束() {
    let (session, sink) = session();
    let mut handler = Handler {
        running: true,
        ..Default::default()
    };
    sink.begin_turn();
    let chunk = |text: &str| json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": text } });
    update(
        &mut handler,
        &sink,
        json!({ "sessionUpdate": "agent_thought_chunk", "content": { "type": "text", "text": "想一下" } }),
    );
    update(&mut handler, &sink, chunk("先看"));
    update(&mut handler, &sink, chunk("看。"));
    update(
        &mut handler,
        &sink,
        json!({ "sessionUpdate": "tool_call", "toolCallId": "c1", "name": "run_command", "status": "in_progress",
                "kind": "execute", "title": "echo hi", "rawInput": { "CommandLine": "echo hi", "toolSummary": "Echo" } }),
    );
    update(
        &mut handler,
        &sink,
        json!({ "sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed",
                "rawOutput": { "output": "hi\r\n", "exit_code": 0 } }),
    );
    update(&mut handler, &sink, chunk("好了"));
    update(
        &mut handler,
        &sink,
        json!({ "sessionUpdate": "session_info_update", "title": "Echo" }),
    );
    update(
        &mut handler,
        &sink,
        json!({ "sessionUpdate": "usage_update", "used": 24109, "size": 1048576 }),
    );
    handler.on_prompt_done(&sink, &json!({ "stopReason": "end_turn" }), None);
    let state = state(&session);
    let bodies: Vec<&Body> = state.items.iter().map(|item| &item.body).collect();
    assert!(matches!(bodies[0], Body::Reasoning { text } if text == "想一下"));
    assert!(matches!(bodies[1], Body::Assistant { text } if text == "先看看。"));
    match bodies[2] {
        Body::Command {
            command,
            detail,
            output,
            exit,
            ..
        } => {
            assert_eq!((command.as_str(), detail.as_str()), ("echo hi", "Echo"));
            assert_eq!((output.as_str(), *exit), ("hi\r\n", Some(0)));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(state.items[2].status, ItemStatus::Done);
    assert!(matches!(bodies[3], Body::Assistant { text } if text == "好了"));
    assert!(matches!(
        bodies[4],
        Body::Turn {
            outcome: TurnEnd::Done,
            ..
        }
    ));
    assert_eq!(state.info.title, "Echo");
    assert_eq!(
        state.info.context.map(|c| (c.used, c.max)),
        Some((24109, 1048576))
    );
    assert!(!handler.running);
}

#[test]
fn 要批准的问人_完全访问直接放行() {
    let (session, sink) = session();
    let mut handler = Handler {
        running: true,
        ..Default::default()
    };
    let request = json!({ "jsonrpc": "2.0", "id": 7, "method": "session/request_permission", "params": {
        "sessionId": "s",
        "toolCall": { "toolCallId": "c2", "kind": "edit", "title": "Edit a.txt", "status": "pending",
                      "content": [{ "type": "diff", "path": "/w/a.txt", "oldText": "a\n", "newText": "b\n" }] },
        "options": [
            { "optionId": "allow", "name": "Allow", "kind": "allow_once" },
            { "optionId": "always", "name": "Always", "kind": "allow_always" },
            { "optionId": "reject", "name": "Reject", "kind": "reject_once" } ] } });
    assert!(
        handler.on_request(&sink, &request).is_empty(),
        "问人，先不回"
    );
    let state = state(&session);
    let ask = &state.asks[0];
    assert_eq!(ask.item, "c2");
    match &ask.kind {
        AskKind::Approve { choices, .. } => {
            let kinds: Vec<ChoiceKind> = choices.iter().map(|choice| choice.kind).collect();
            assert_eq!(
                kinds,
                [ChoiceKind::Allow, ChoiceKind::Always, ChoiceKind::Deny]
            );
            assert_eq!(choices[2].id, "reject");
        }
        other => panic!("{other:?}"),
    }
    match &state.items[0].body {
        Body::Edit { files, .. } => assert_eq!((files[0].added, files[0].removed), (1, 1)),
        other => panic!("{other:?}"),
    }
    // 完全访问：直接回「允许这一次」
    handler.full = true;
    let replies = handler.on_request(&sink, &request);
    assert_eq!(replies[0]["result"]["outcome"]["optionId"], "allow");
    // 不支持的请求回错
    let replies = handler.on_request(
        &sink,
        &json!({ "id": 8, "method": "fs/read_text_file", "params": {} }),
    );
    assert_eq!(replies[0]["error"]["code"], -32601);
}

#[test]
fn 打断和出错() {
    let (session, sink) = session();
    let mut handler = Handler {
        running: true,
        interrupted: true,
        ..Default::default()
    };
    sink.begin_turn();
    handler.on_prompt_done(&sink, &json!({ "stopReason": "cancelled" }), None);
    sink.begin_turn();
    handler.on_prompt_done(&sink, &Value::Null, Some("quota exceeded".into()));
    let state = state(&session);
    let outcomes: Vec<TurnEnd> = (state.items.iter())
        .filter_map(|item| match &item.body {
            Body::Turn { outcome, .. } => Some(*outcome),
            _ => None,
        })
        .collect();
    assert_eq!(outcomes, [TurnEnd::Stopped, TurnEnd::Failed]);
    assert!(
        state
            .items
            .iter()
            .any(|item| matches!(&item.body, Body::Error { text } if text == "quota exceeded"))
    );
}

/// 只换模型：原来的深度新模型也有才沿用，没有的用新模型默认的。
#[test]
fn 换模型时核对深度() {
    let model = |id: &str, efforts: &[&str], effort: &str| Model {
        id: id.into(),
        efforts: efforts.iter().map(|e| e.to_string()).collect(),
        effort: effort.into(),
        ..Default::default()
    };
    let caps = Caps {
        models: vec![
            model("gemini-4", &["low", "high"], "low"),
            model("flash", &[], ""),
        ],
        ..Default::default()
    };
    assert_eq!(keep_effort(&caps, "gemini-4", "high"), "high");
    assert_eq!(keep_effort(&caps, "gemini-4", "xhigh"), "low");
    assert_eq!(keep_effort(&caps, "flash", "high"), "");
    assert_eq!(keep_effort(&caps, "unknown", "high"), "high");
}

/// 完全访问时程序报了别的模式（不是 auto）：本地放行跟着关，显示照程序的。
#[test]
fn 模式通知会纠正完全访问() {
    let (session, sink) = session();
    let mut handler = Handler {
        full: true,
        ..Default::default()
    };
    sink.info(|info| info.mode = "full".into());
    let mode = |handler: &mut Handler, id: &str| {
        update(
            handler,
            &sink,
            json!({ "sessionUpdate": "current_mode_update", "currentModeId": id }),
        )
    };
    mode(&mut handler, "auto");
    assert!(handler.full);
    assert_eq!(state(&session).info.mode, "full");
    mode(&mut handler, "default");
    assert!(!handler.full);
    assert_eq!(state(&session).info.mode, "supervised");
}
