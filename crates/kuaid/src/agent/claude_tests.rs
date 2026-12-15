//! Claude Code 的输出怎么变成条目（喂一行行 JSON，不启动程序）。数据照 2.1.336 的格式编的。

use super::*;
use crate::agent::{Session, Sink};
use crate::sync::LockExt as _;
use fr_core::agent::{Fail, Idle, Info, State, Status};

fn session() -> (Arc<Session>, Sink) {
    let session = Session::build(
        "a1".into(),
        fr_core::program::Program::CLAUDE,
        "claude".into(),
        "/w#1".into(),
        "/w".into(),
        0,
        None,
        State {
            info: Info {
                status: Status::Starting,
                ..Default::default()
            },
            ..Default::default()
        },
        Default::default(),
    );
    let sink = session.sink();
    (session, sink)
}

fn feed(handler: &mut Handler, sink: &Sink, lines: &[Value]) -> Vec<Value> {
    lines
        .iter()
        .flat_map(|line| handler.on_line(sink, line))
        .collect()
}

fn state(session: &Session) -> State {
    session.core.locked().state.clone()
}

fn stream(event: Value) -> Value {
    json!({ "type": "stream_event", "event": event, "parent_tool_use_id": null })
}

/// 用户说了一句，开始一轮（会话那边做的）。
fn start_turn(session: &Arc<Session>) {
    let mut core = session.core.locked();
    core.turn += 1;
    core.base = Status::Running;
    let mut info = core.state.info.clone();
    info.turn = Some(now_ms());
    session.apply(&mut core, vec![fr_core::agent::Event::Info(Box::new(info))]);
}

#[test]
fn 初始化回的模型和命令() {
    let (session, sink) = session();
    let mut handler = Handler::default();
    handler.pending.insert("k1".into(), Pending::Init);
    feed(
        &mut handler,
        &sink,
        &[json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": "k1",
                "response": {
                    "commands": [{ "name": "review", "description": "Review code", "argumentHint": "[pr]" }],
                    "models": [
                        { "value": "default", "resolvedModel": "claude-opus-5-5", "displayName": "Default (recommended)",
                          "description": "Opus 5.5 · Best", "supportsEffort": true,
                          "supportedEffortLevels": ["low", "medium", "high"], "supportsAutoMode": true },
                        { "value": "haiku", "resolvedModel": "claude-haiku-5-5", "displayName": "Haiku",
                          "description": "Haiku 5.5 · Fastest", "supportsEffort": false }
                    ],
                    "claude_code_version": "2.1.336",
                    "current_permission_mode": "default"
                }
            }
        })],
    );
    let state = state(&session);
    assert_eq!(state.info.status, Status::Idle);
    assert_eq!(state.info.version, "2.1.336");
    assert_eq!(state.caps.models.len(), 2);
    assert_eq!(state.caps.models[0].efforts, ["low", "medium", "high"]);
    assert!(state.caps.models[0].default);
    assert!(state.caps.models[1].efforts.is_empty());
    let modes: Vec<&str> = state.caps.modes.iter().map(|m| m.id.as_str()).collect();
    match root() {
        true => assert_eq!(modes, ["supervised", "edits", "auto", "plan"]),
        false => assert_eq!(modes, ["supervised", "edits", "auto", "full", "plan"]),
    }
    assert!(state.caps.modes[0].default);
    assert_eq!(state.caps.commands[0].hint, "[pr]");
    assert!(!state.caps.steer);
}

#[test]
fn 列模型读额度不起_mcp_写一份空配置() {
    // CI 的 Windows 临时目录是 8.3 短名（`RUNNER~1`），`~` 经 cmd 传不了、不带参数：换成长名
    let temp = crate::files::tests::TempDir::new();
    let base = std::fs::canonicalize(std::env::temp_dir()).unwrap();
    let base = std::path::PathBuf::from(base.to_string_lossy().trim_start_matches(r"\\?\"));
    let temp = crate::files::tests::TempDir(base.join(temp.0.file_name().unwrap()));
    let path = temp.0.join("run").join("no-mcp.json");
    let shown = path.to_string_lossy().into_owned();
    assert_eq!(
        no_mcp_at(&path),
        ["--strict-mcp-config", "--mcp-config", &shown]
    );
    assert_eq!(std::fs::read(&path).unwrap(), NO_MCP);
    // 被改过的写回去
    std::fs::write(&path, b"{}").unwrap();
    assert_eq!(no_mcp_at(&path).len(), 3);
    assert_eq!(std::fs::read(&path).unwrap(), NO_MCP);
}

#[cfg(windows)]
#[test]
fn 列模型读额度_路径经_cmd_传不过去时照旧起_mcp() {
    let temp = crate::files::tests::TempDir::new();
    assert!(no_mcp_at(&temp.0.join("a&b").join("no-mcp.json")).is_empty());
}

#[test]
fn 逐字输出的回复和一轮结束() {
    let (session, sink) = session();
    let mut handler = Handler::default();
    start_turn(&session);
    feed(
        &mut handler,
        &sink,
        &[
            json!({ "type": "system", "subtype": "init", "session_id": "s-1", "model": "claude-haiku-5-5",
                    "permissionMode": "acceptEdits", "slash_commands": ["compact"] }),
            stream(json!({ "type": "message_start", "message": { "id": "m1" } })),
            stream(
                json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "thinking", "thinking": "" } }),
            ),
            stream(
                json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "thinking_delta", "thinking": "想一想" } }),
            ),
            json!({ "type": "assistant", "parent_tool_use_id": null,
                    "message": { "id": "m1", "content": [{ "type": "thinking", "thinking": "想一想。" }] } }),
            stream(
                json!({ "type": "content_block_start", "index": 1, "content_block": { "type": "text", "text": "" } }),
            ),
            stream(
                json!({ "type": "content_block_delta", "index": 1, "delta": { "type": "text_delta", "text": "你" } }),
            ),
            stream(
                json!({ "type": "content_block_delta", "index": 1, "delta": { "type": "text_delta", "text": "好" } }),
            ),
        ],
    );
    let mid = state(&session);
    assert_eq!(mid.info.session, "s-1");
    assert_eq!(mid.info.mode, "edits");
    assert_eq!(mid.items.len(), 2);
    assert_eq!(
        mid.items[0].body,
        Body::Reasoning {
            text: "想一想。".into()
        }
    );
    assert_eq!(mid.items[0].status, ItemStatus::Done);
    assert_eq!(
        mid.items[1].body,
        Body::Assistant {
            text: "你好".into()
        }
    );
    assert!(mid.items[1].running());
    feed(
        &mut handler,
        &sink,
        &[
            json!({ "type": "assistant", "parent_tool_use_id": null,
                    "message": { "id": "m1", "content": [{ "type": "text", "text": "你好！" }] } }),
            json!({ "type": "result", "subtype": "success", "is_error": false,
                    "modelUsage": { "claude-haiku-5-5": { "contextWindow": 200000 } } }),
        ],
    );
    let done = state(&session);
    assert_eq!(done.items.len(), 3, "{:#?}", done.items);
    assert_eq!(
        done.items[1].body,
        Body::Assistant {
            text: "你好！".into()
        }
    );
    assert_eq!(done.items[1].status, ItemStatus::Done);
    assert!(matches!(
        done.items[2].body,
        Body::Turn {
            outcome: TurnEnd::Done,
            ..
        }
    ));
    assert_eq!(done.info.status, Status::Idle);
    assert_eq!(done.info.turn, None);
    assert_eq!(done.info.context.map(|c| c.max), Some(200000));
    assert!(handler.want_context);
}

#[test]
fn 批准改文件_改完带对比() {
    let (session, sink) = session();
    let mut handler = Handler::default();
    start_turn(&session);
    feed(
        &mut handler,
        &sink,
        &[
            stream(json!({ "type": "message_start", "message": { "id": "m2" } })),
            stream(json!({ "type": "content_block_start", "index": 0,
                           "content_block": { "type": "tool_use", "id": "toolu_1", "name": "Edit", "input": {} } })),
            json!({ "type": "assistant", "parent_tool_use_id": null, "message": { "id": "m2", "content": [{
                "type": "tool_use", "id": "toolu_1", "name": "Edit",
                "input": { "file_path": "/w/a.txt", "old_string": "a\nb", "new_string": "a\nB" } }] } }),
            json!({ "type": "control_request", "request_id": "r1", "request": {
                "subtype": "can_use_tool", "tool_name": "Edit", "display_name": "Edit",
                "input": { "file_path": "/w/a.txt", "old_string": "a\nb", "new_string": "a\nB" },
                "permission_suggestions": [{ "type": "setMode", "mode": "acceptEdits", "destination": "session" }],
                "tool_use_id": "toolu_1" } }),
        ],
    );
    let waiting = state(&session);
    assert_eq!(waiting.info.status, Status::Waiting);
    assert_eq!(waiting.asks.len(), 1);
    let ask = waiting.asks[0].clone();
    assert_eq!(ask.item, "toolu_1");
    let AskKind::Approve { choices, .. } = &ask.kind else {
        panic!("{ask:?}")
    };
    let kinds: Vec<ChoiceKind> = choices.iter().map(|c| c.kind).collect();
    assert_eq!(
        kinds,
        [ChoiceKind::Allow, ChoiceKind::Session, ChoiceKind::Deny]
    );
    let Body::Edit { files, .. } = &waiting.items[0].body else {
        panic!()
    };
    assert_eq!(files[0].hunks[0].lines, [" a", "-b", "+B"]);
    // 选「本会话都允许」：带上建议
    let pending = handler.asks.remove("r1").unwrap();
    let answer = Answer {
        choice: "s0".into(),
        ..Default::default()
    };
    let response = permission_response(&pending, &ask, &answer);
    assert_eq!(response["behavior"], "allow");
    assert_eq!(response["updatedPermissions"][0]["mode"], "acceptEdits");
    sink.answered("r1");
    feed(
        &mut handler,
        &sink,
        &[json!({ "type": "user", "parent_tool_use_id": null,
            "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "toolu_1", "content": "ok" }] },
            "tool_use_result": { "type": "update", "filePath": "/w/a.txt",
                "structuredPatch": [{ "oldStart": 1, "newStart": 1, "lines": [" a", "-b", "+B"] }] } })],
    );
    let done = state(&session);
    assert_eq!(done.info.status, Status::Running);
    assert_eq!(done.items[0].status, ItemStatus::Done);
    let Body::Edit { files, .. } = &done.items[0].body else {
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
}

#[test]
fn 拒绝了的命令() {
    let (session, sink) = session();
    let mut handler = Handler::default();
    start_turn(&session);
    feed(
        &mut handler,
        &sink,
        &[
            stream(json!({ "type": "message_start", "message": { "id": "m3" } })),
            json!({ "type": "assistant", "parent_tool_use_id": null, "message": { "id": "m3", "content": [{
                "type": "tool_use", "id": "toolu_2", "name": "Bash",
                "input": { "command": "rm -rf build", "description": "Clean" } }] } }),
            json!({ "type": "user", "parent_tool_use_id": null,
                "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "toolu_2",
                    "content": "The user doesn't want to proceed", "is_error": true }] },
                "tool_use_result": "User rejected tool use",
                "tool_result_meta": [{ "id": "toolu_2", "non_execution_kind": "user-rejected" }] }),
        ],
    );
    let state = state(&session);
    assert_eq!(state.items[0].status, ItemStatus::Declined);
    let Body::Command {
        command, detail, ..
    } = &state.items[0].body
    else {
        panic!()
    };
    assert_eq!(
        (command.as_str(), detail.as_str()),
        ("rm -rf build", "Clean")
    );
}

#[test]
fn 提问的回答按问题原文() {
    let pending = PendingAsk {
        tool: "AskUserQuestion".into(),
        input: json!({ "questions": [
            { "question": "用哪种？", "header": "方案", "options": [{ "label": "A" }, { "label": "B" }], "multiSelect": true }
        ] }),
        suggestions: Vec::new(),
        tool_use_id: "t".into(),
    };
    let ask = Ask {
        id: "r".into(),
        item: "t".into(),
        kind: AskKind::Question {
            questions: questions(&pending.input),
        },
    };
    let AskKind::Question { questions: qs } = &ask.kind else {
        panic!()
    };
    assert!(qs[0].multi);
    assert_eq!(qs[0].options.len(), 2);
    let answer = Answer {
        answers: vec![vec!["A".into(), "B".into()]],
        ..Default::default()
    };
    let response = permission_response(&pending, &ask, &answer);
    assert_eq!(response["behavior"], "allow");
    assert_eq!(response["updatedInput"]["answers"]["用哪种？"], "A, B");
    // 拒绝带着话
    let deny_answer = Answer {
        message: "先别".into(),
        ..Default::default()
    };
    let response = permission_response(&pending, &ask, &deny_answer);
    assert_eq!(response["behavior"], "deny");
    assert_eq!(response["message"], "先别");
}

#[test]
fn 排队的话交出去时成为新一轮() {
    let (session, sink) = session();
    let mut handler = Handler::default();
    start_turn(&session);
    // 干活时又说了一句：排着队
    {
        let mut core = session.core.locked();
        let mut info = core.state.info.clone();
        info.queued.push(fr_core::agent::Queued {
            id: "u9".into(),
            text: "接着".into(),
            images: 0,
            sent: true,
        });
        session.apply(&mut core, vec![fr_core::agent::Event::Info(Box::new(info))]);
    }
    session.queued_bodies.locked().insert(
        "u9".into(),
        Body::User {
            text: "接着".into(),
            images: Vec::new(),
        },
    );
    handler.queued.push("u9".into());
    feed(
        &mut handler,
        &sink,
        &[json!({ "type": "result", "subtype": "success", "is_error": false })],
    );
    assert_eq!(state(&session).info.status, Status::Idle);
    feed(
        &mut handler,
        &sink,
        &[json!({ "type": "user", "isReplay": true, "uuid": "u9",
                  "message": { "role": "user", "content": "接着" } })],
    );
    let state = state(&session);
    assert!(state.info.queued.is_empty());
    assert_eq!(state.info.status, Status::Running);
    let last = state.items.last().unwrap();
    assert_eq!(last.id, "u9");
    assert_eq!(last.turn, 2);
}

#[test]
fn 用量() {
    let (session, sink) = session();
    let mut handler = Handler::default();
    feed(
        &mut handler,
        &sink,
        &[
            json!({ "type": "rate_limit_event", "rate_limit_info": { "unifiedWindows": {
            "five_hour": { "utilization": 0.06, "resetsAt": 1000 },
            "seven_day": { "utilization": 0.78, "resetsAt": 2000 } } } }),
        ],
    );
    let mut limits = state(&session).info.limits;
    limits.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(limits.len(), 2);
    assert_eq!((limits[0].name.as_str(), limits[0].used), ("5h", 6));
    assert_eq!(
        (limits[1].name.as_str(), limits[1].used, limits[1].resets),
        ("7d", 78, Some(2000))
    );
}

#[test]
fn 用量到上限_重置后自动继续() {
    let reset = now_ms() / 1000 + 3600;
    let rejected = json!({ "type": "rate_limit_event", "rate_limit_info": {
        "status": "rejected", "resetsAt": reset, "rateLimitType": "five_hour",
        "unifiedWindows": { "five_hour": { "utilization": 1.0, "resetsAt": reset, "status": "rejected" } } } });
    let allowed = json!({ "type": "rate_limit_event", "rate_limit_info": {
        "status": "allowed", "resetsAt": reset,
        "unifiedWindows": { "five_hour": { "utilization": 0.4, "resetsAt": reset } } } });
    let refused = json!({ "type": "assistant", "parent_tool_use_id": null, "error": "rate_limit",
        "message": { "id": "d1", "model": "<synthetic>",
            "content": [{ "type": "text", "text": "You've hit your session limit" }] } });
    let failed = json!({ "type": "result", "subtype": "success", "is_error": true,
        "result": "You've hit your session limit" });
    let due = Some(reset + crate::agent::RESUME_MARGIN);

    // 到上限：这一轮结束时记下
    let (session, sink) = self::session();
    let mut handler = Handler::default();
    start_turn(&session);
    feed(
        &mut handler,
        &sink,
        &[rejected.clone(), refused.clone(), failed.clone()],
    );
    let after = state(&session);
    assert_eq!(after.info.resume, due);
    assert_eq!(after.info.status, Status::Idle);

    // 重置的时刻在这一轮结束后才报
    let (session, sink) = self::session();
    let mut handler = Handler::default();
    start_turn(&session);
    feed(&mut handler, &sink, &[refused.clone(), failed.clone()]);
    assert_eq!(state(&session).info.resume, None);
    feed(&mut handler, &sink, std::slice::from_ref(&rejected));
    assert_eq!(state(&session).info.resume, due);

    // 请求太频繁（没有哪项用量到上限）、别的出错：不自动继续
    let (session, sink) = self::session();
    let mut handler = Handler::default();
    start_turn(&session);
    feed(
        &mut handler,
        &sink,
        &[allowed.clone(), refused.clone(), failed.clone()],
    );
    assert_eq!(state(&session).info.resume, None);
    start_turn(&session);
    feed(&mut handler, &sink, &[rejected.clone(), failed.clone()]);
    assert_eq!(state(&session).info.resume, None);

    // 按了停止的不自动继续
    let (session, sink) = self::session();
    let mut handler = Handler {
        interrupted: true,
        ..Default::default()
    };
    start_turn(&session);
    feed(&mut handler, &sink, &[rejected, refused, failed]);
    assert_eq!(state(&session).info.resume, None);
}

#[test]
fn 本地命令的输出按行保留() {
    let (session, sink) = session();
    let mut handler = Handler::default();
    let text = "Current session: 39% used\nCurrent week: 15% used\n\nLast 24h\n  90%  Start fresh\n  Top skills: /a 7%\n\n## Context\n| a | b |\n|---|---|\n- item\n```\n  code\n```";
    feed(
        &mut handler,
        &sink,
        &[
            json!({ "type": "assistant", "parent_tool_use_id": null, "message": {
            "id": "d9", "model": "<synthetic>", "content": [{ "type": "text", "text": text }] } }),
        ],
    );
    let state = state(&session);
    let Body::Assistant { text } = &state.items.last().unwrap().body else {
        panic!("{:?}", state.items.last());
    };
    assert_eq!(
        text,
        "Current session: 39% used  \nCurrent week: 15% used\n\nLast 24h  \n\u{a0}\u{a0}90%  Start fresh  \n\u{a0}\u{a0}Top skills: /a 7%\n\n## Context\n| a | b |\n|---|---|\n- item\n```\n  code\n```"
    );
    // 模型写的不动
    assert_eq!(keep_lines("一行"), "一行");
}

#[test]
fn 工具的类别() {
    assert!(matches!(
        tool_body("Read", &json!({ "file_path": "/a", "offset": 10, "limit": 5 })),
        Body::Tool { class: ToolClass::Read, ref detail, .. } if detail == "10-15"
    ));
    assert!(matches!(
        tool_body("mcp__github__create_issue", &json!({ "title": "x" })),
        Body::Tool { class: ToolClass::Mcp, ref target, .. } if target == "github · create_issue"
    ));
    let Body::Todo { todos } = tool_body(
        "TodoWrite",
        &json!({ "todos": [{ "content": "a", "status": "completed" }, { "content": "b", "status": "in_progress" }] }),
    ) else {
        panic!()
    };
    assert_eq!(todos[0].state, TodoState::Done);
    assert_eq!(todos[1].state, TodoState::Active);
    assert_eq!(native_mode("full"), Some("bypassPermissions"));
    assert_eq!(our_mode("acceptEdits"), "edits");
}

fn start_args(command: &str, mode: &str) -> StartArgs {
    StartArgs {
        command: command.into(),
        cwd: std::path::PathBuf::from("."),
        term: String::new(),
        model: String::new(),
        effort: String::new(),
        mode: mode.into(),
        tier: String::new(),
        resume: String::new(),
        prefs: Default::default(),
    }
}

/// 没选模式时按「完全访问」启动（root 上退成「自动」），不交给配置里的 `defaultMode`（换了配置目录的
/// 多半没设）；选了的照选的。
#[test]
fn 没选模式时是完全访问() {
    let mode_of = |mode: &str| {
        let args = args(&start_args("claude", mode));
        let at = args.iter().position(|arg| arg == "--permission-mode")?;
        args.get(at + 1).cloned()
    };
    let full = if root() { "auto" } else { "bypassPermissions" };
    assert_eq!(mode_of("").as_deref(), Some(full));
    assert_eq!(mode_of("full").as_deref(), Some(full));
    assert_eq!(mode_of("auto").as_deref(), Some("auto"));
    assert_eq!(mode_of("supervised").as_deref(), Some("default"));
    assert_eq!(mode_of("edits").as_deref(), Some("acceptEdits"));
    assert_eq!(mode_of("plan").as_deref(), Some("plan"));
}

/// 入口名设成 kuai、关掉 Artifact 工具；按「自动」启动的不设；预设命令里设了的（命令前面、`--settings`）
/// 照预设的。
#[test]
fn 入口名和_artifact() {
    let env_of = |command: &str, mode: &str| {
        let env = launch_env(&start_args(command, mode));
        let get = |name: &str| {
            env.iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
        };
        (get("CLAUDE_CODE_ENTRYPOINT"), get("CLAUDE_CODE_ARTIFACT"))
    };
    let custom =
        |entry: &str, artifact: &str| (Some(entry.to_string()), Some(artifact.to_string()));
    if !root() {
        assert_eq!(env_of("claude", ""), custom("kuai", "0"));
        assert_eq!(env_of("claude", "full"), custom("kuai", "0"));
    }
    assert_eq!(env_of("claude", "supervised"), custom("kuai", "0"));
    assert_eq!(env_of("claude", "auto"), (None, None));
    assert_eq!(
        env_of("CLAUDE_CODE_ENTRYPOINT=sdk-cli claude", "edits"),
        custom("sdk-cli", "0")
    );
    assert_eq!(
        env_of("CLAUDE_CODE_ENTRYPOINT=sdk-cli claude", "auto"),
        (Some("sdk-cli".into()), None)
    );
    assert_eq!(
        env_of(
            r#"claude --settings '{"env":{"CLAUDE_CODE_ARTIFACT":"1","CLAUDE_CONFIG_DIR":"x"}}'"#,
            "edits"
        ),
        custom("kuai", "1")
    );
}

/// 快速模式只在选了时带 `--fast-mode on`（经 SDK 起的不看设置里的 `fastMode`），标准、没选都不带。
#[test]
fn 快速模式只在选了时带() {
    let fast_of = |tier: &str| {
        let args = args(&StartArgs {
            command: "claude".into(),
            cwd: std::path::PathBuf::from("."),
            term: String::new(),
            model: String::new(),
            effort: String::new(),
            mode: String::new(),
            tier: tier.into(),
            resume: String::new(),
            prefs: Default::default(),
        });
        let at = args.iter().position(|arg| arg == "--fast-mode")?;
        args.get(at + 1).cloned()
    };
    assert_eq!(fast_of(FAST).as_deref(), Some("on"));
    assert_eq!(fast_of(TIER_STANDARD), None);
    assert_eq!(fast_of(""), None);
}

/// 模型列表里支持快速模式的有「快速」一档；会话的速度跟着 Claude Code 报的状态走，选了快速却被拒
/// （账号没开额外用量）时写一句原因。数据照 2.1.337 的 `initialize`、`result` 编的。
#[test]
fn 快速模式的状态和用不了的原因() {
    let (session, sink) = session();
    let mut handler = Handler::default();
    handler.pending.insert("k1".into(), Pending::Init);
    let init = json!({ "type": "control_response", "response": {
        "subtype": "success", "request_id": "k1", "response": {
            "models": [
                { "value": "claude-opus-5-5", "displayName": "Opus 5.5", "supportsFastMode": true },
                { "value": "haiku", "displayName": "Haiku" }
            ],
            "fast_mode_state": "off", "fast_mode_disabled_reason": "sdk_opt_in_required"
        } } });
    feed(&mut handler, &sink, &[init]);
    let state = self::state(&session);
    let tiers: Vec<&str> = state.caps.models[0]
        .tiers
        .iter()
        .map(|tier| tier.id.as_str())
        .collect();
    assert_eq!(tiers, [FAST]);
    assert!(state.caps.models[1].tiers.is_empty());
    assert_eq!(state.info.tier, TIER_STANDARD);
    let notices = |session: &Session| {
        self::state(session)
            .items
            .iter()
            .filter(|item| matches!(item.body, Body::Notice { warn: true, .. }))
            .count()
    };
    assert_eq!(notices(&session), 0);

    // 换成快速：`apply_flag_settings` 回成功
    handler
        .pending
        .insert("k2".into(), Pending::Tier(FAST.into()));
    let ok = json!({ "type": "control_response", "response": { "subtype": "success", "request_id": "k2" } });
    feed(&mut handler, &sink, &[ok]);
    assert_eq!(self::state(&session).info.tier, FAST);

    // 快速的额度暂时用完（冷却）：选的还是快速
    let cooling = json!({ "type": "system", "subtype": "init", "session_id": "s1",
        "fast_mode_state": "cooldown" });
    feed(&mut handler, &sink, &[cooling]);
    assert_eq!(self::state(&session).info.tier, FAST);

    // 服务器拒了（没开额外用量）：改回标准，在这一轮结尾后面写一句（写在一轮里会把回答折起来）
    start_turn(&session);
    let refused = json!({ "type": "result", "subtype": "success", "is_error": false, "result": "OK",
        "fast_mode_state": "off", "fast_mode_disabled_reason": "extra_usage_disabled" });
    feed(&mut handler, &sink, std::slice::from_ref(&refused));
    let state = self::state(&session);
    assert_eq!(state.info.tier, TIER_STANDARD);
    assert_eq!(notices(&session), 1);
    let [.., end, notice] = state.items.as_slice() else {
        panic!("{:?}", state.items)
    };
    assert!(matches!(end.body, Body::Turn { .. }), "{end:?}");
    assert!(matches!(notice.body, Body::Notice { warn: true, .. }));
    // 同一次选择只说一次
    start_turn(&session);
    feed(&mut handler, &sink, &[refused]);
    assert_eq!(notices(&session), 1);

    // 换了不支持的模型、没说原因：只改速度，不写
    handler
        .pending
        .insert("k3".into(), Pending::Tier(FAST.into()));
    let ok = json!({ "type": "control_response", "response": { "subtype": "success", "request_id": "k3" } });
    feed(&mut handler, &sink, &[ok]);
    start_turn(&session);
    let off = json!({ "type": "result", "subtype": "success", "is_error": false, "result": "OK",
        "fast_mode_state": "off" });
    feed(&mut handler, &sink, &[off]);
    assert_eq!(self::state(&session).info.tier, TIER_STANDARD);
    assert_eq!(notices(&session), 1);
    assert!(fast_off_text(Some("model_not_allowed")).is_some());
    assert_eq!(fast_off_text(Some("pending")), None);

    // 开会话时就选了快速（`--fast-mode on`）：`initialize` 报开着，被拒时同样说一句
    let (session, sink) = self::session();
    sink.info(|info| info.tier = FAST.into());
    let mut handler = Handler::default();
    handler.pending.insert("k1".into(), Pending::Init);
    let init = json!({ "type": "control_response", "response": {
        "subtype": "success", "request_id": "k1", "response": { "fast_mode_state": "on" } } });
    feed(&mut handler, &sink, &[init]);
    assert_eq!(self::state(&session).info.tier, FAST);
    start_turn(&session);
    let refused = json!({ "type": "result", "subtype": "success", "is_error": false, "result": "OK",
        "fast_mode_state": "off", "fast_mode_disabled_reason": "extra_usage_disabled" });
    feed(&mut handler, &sink, &[refused]);
    assert_eq!(notices(&session), 1);
}

/// 换配置目录的预设（`claude --settings '{"env":{"CLAUDE_CONFIG_DIR":…}}'`）开成对话：参数不带，
/// 变量设给程序。拿一个打印变量的脚本当 Claude。
#[test]
fn settings_里设的环境变量交给程序() {
    use std::io::Read as _;
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    // 交叉编译的测试拿到别的电脑上跑，没有源码目录：用系统临时目录
    let base = match manifest.ancestors().nth(2) {
        Some(root) if manifest.is_dir() => root.join("target").join("tmp"),
        _ => std::env::temp_dir(),
    };
    let dir = base.join(format!("claude-settings-env-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    #[cfg(windows)]
    let program = {
        let path = dir.join("fake.cmd");
        std::fs::write(&path, "@echo off\r\necho [%CLAUDE_CONFIG_DIR%]\r\n").unwrap();
        path
    };
    #[cfg(unix)]
    let program = {
        use std::os::unix::fs::PermissionsExt as _;
        let path = dir.join("fake.sh");
        std::fs::write(&path, "#!/bin/sh\necho \"[$CLAUDE_CONFIG_DIR]\"\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    let start = StartArgs {
        command: format!(
            r#""{}" --settings '{{"env":{{"CLAUDE_CONFIG_DIR":"/x/.claude-x"}}}}'"#,
            program.display()
        ),
        cwd: dir.clone(),
        term: String::new(),
        model: String::new(),
        effort: String::new(),
        mode: String::new(),
        tier: String::new(),
        resume: String::new(),
        prefs: Default::default(),
    };
    let (tree, pipes) = spawn(&start, &[]).unwrap();
    drop(pipes.stdin);
    let mut out = String::new();
    pipes.stdout.unwrap().read_to_string(&mut out).unwrap();
    let _ = tree.wait();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(out.trim(), "[/x/.claude-x]");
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

#[test]
fn 程序没回答_标准错误有_gbk_的行_也报最后几行() {
    // 以前整段照 UTF-8 读，读不出来就只剩「Claude 未响应」
    let err = no_answer(&mut &crate::launch_env::gbk::stderr_bytes()[..]);
    let text = err.to_string();
    assert!(text.ends_with("last line"), "{text}");
    assert_eq!(text.lines().count(), 3, "{text}");
}

// ---------- 对话可靠性：重试、压缩、一轮的认法、停止、出错归类、用量上限、恢复时问压缩 ----------

fn notices(state: &State) -> Vec<String> {
    (state.items.iter())
        .filter_map(|item| match &item.body {
            Body::Notice { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn errors(state: &State) -> Vec<Body> {
    (state.items.iter())
        .filter(|item| matches!(item.body, Body::Error { .. }))
        .map(|item| item.body.clone())
        .collect()
}

fn retry_line(attempt: u64) -> Value {
    json!({ "type": "system", "subtype": "api_retry", "attempt": attempt, "max_retries": 10,
        "retry_delay_ms": 8000, "error_status": 529, "error": "server_error" })
}

#[test]
fn 重试时写原因和第几次_有了输出后在过程里留一行() {
    let (session, sink) = session();
    let mut handler = Handler::default();
    start_turn(&session);
    feed(&mut handler, &sink, &[retry_line(1), retry_line(2)]);
    let retry = state(&session).info.retry.expect("在重试");
    assert_eq!(
        (retry.attempt, retry.max, retry.fail),
        (2, 10, Fail::Overloaded)
    );
    assert!(retry.at.is_some_and(|at| at > now_ms()));
    feed(
        &mut handler,
        &sink,
        &[
            stream(json!({ "type": "message_start", "message": { "id": "m1" } })),
            stream(json!({ "type": "content_block_start", "index": 0,
                "content_block": { "type": "text", "text": "" } })),
            stream(json!({ "type": "content_block_delta", "index": 0,
                "delta": { "type": "text_delta", "text": "好了" } })),
        ],
    );
    let after = state(&session);
    assert_eq!(after.info.retry, None);
    assert_eq!(notices(&after), ["服务器过载，重试 2 次"]);
    // 留的那一行在回答前面
    let at = |pred: &dyn Fn(&Body) -> bool| after.items.iter().position(|item| pred(&item.body));
    assert!(
        at(&|body| matches!(body, Body::Notice { .. }))
            < at(&|body| matches!(body, Body::Assistant { .. }))
    );
}

#[test]
fn 重试用尽_出错的一条写原因和重试次数_合成的回复不当回答() {
    let (session, sink) = session();
    let mut handler = Handler::default();
    start_turn(&session);
    let text = "API Error: 529 overloaded_error";
    feed(
        &mut handler,
        &sink,
        &[
            retry_line(10),
            json!({ "type": "assistant", "parent_tool_use_id": null, "error": "server_error",
                "message": { "id": "d1", "model": "<synthetic>",
                    "content": [{ "type": "text", "text": text }] } }),
            json!({ "type": "result", "subtype": "success", "is_error": true, "result": text,
                "num_turns": 1 }),
        ],
    );
    let after = state(&session);
    assert!(!(after.items.iter()).any(|item| matches!(item.body, Body::Assistant { .. })));
    let errors = errors(&after);
    assert_eq!(errors.len(), 1);
    let Body::Error {
        text: said,
        fail,
        retries,
        ..
    } = &errors[0]
    else {
        unreachable!()
    };
    assert_eq!(
        (said.as_str(), *fail, *retries),
        (text, Fail::Overloaded, 10)
    );
    assert_eq!(after.info.retry, None);
    assert_eq!(after.info.turn, None);
}

#[test]
fn 出错按原话归类() {
    let fail = |text: &str, extra: Value| {
        let mut value = json!({ "type": "result", "is_error": true, "result": text });
        if let (Some(value), Some(extra)) = (value.as_object_mut(), extra.as_object()) {
            value.extend(extra.clone());
        }
        result_fail(&value, text)
    };
    assert_eq!(fail("Prompt is too long", json!({})), Fail::ContextFull);
    assert_eq!(
        fail("Error during compaction: Conversation too long.", json!({})),
        Fail::Compaction
    );
    assert_eq!(
        fail(
            "OAuth token has expired",
            json!({ "api_error_status": 401 })
        ),
        Fail::Auth
    );
    assert_eq!(
        fail("Invalid API key · Please run /login", json!({})),
        Fail::Auth
    );
    assert_eq!(
        fail("x", json!({ "subtype": "error_during_execution" })),
        Fail::Execution
    );
    assert_eq!(
        fail("API Error: Connection error.", json!({})),
        Fail::Network
    );
    assert_eq!(fail("别的", json!({})), Fail::Other);
    assert_eq!(error_fail("rate_limit", Some(429)), Fail::RateLimited);
    assert_eq!(error_fail("unknown", None), Fail::Network);
    assert_eq!(error_fail("authentication_failed", Some(401)), Fail::Auth);
}

#[test]
fn 一轮只按它自己的结果结束_后台任务的不算() {
    let (session, sink) = session();
    let mut handler = Handler {
        turn_ids: vec!["u1".into()],
        ..Default::default()
    };
    start_turn(&session);
    feed(
        &mut handler,
        &sink,
        &[
            json!({ "type": "result", "subtype": "success", "is_error": false, "result": "",
                "num_turns": 0, "origin": { "kind": "task-notification" } }),
            json!({ "type": "result", "subtype": "success", "is_error": false, "result": "别的",
                "num_turns": 1, "user_message_uuids": ["u9"], "user_message_uuid": "u9" }),
        ],
    );
    assert!(
        state(&session).info.turn.is_some(),
        "别人的结果不结束这一轮"
    );
    // 自己的：结束；没逐条报回答的用结果的话
    feed(
        &mut handler,
        &sink,
        &[
            json!({ "type": "result", "subtype": "success", "is_error": false, "result": "做完了",
                "num_turns": 2, "user_message_uuids": ["u1", "u2"], "user_message_uuid": "u1" }),
        ],
    );
    let after = state(&session);
    assert_eq!(after.info.turn, None);
    assert!(
        (after.items.iter())
            .any(|item| matches!(&item.body, Body::Assistant { text } if text == "做完了"))
    );
    assert!(handler.turn_ids.is_empty());
}

#[test]
fn 停止只停这一轮_没碰到这一轮的不再显示正在停止() {
    let ids: Vec<String> = (1..=12).map(|n| format!("u{n}")).collect();
    let request = interrupt_request(&ids);
    let named = request["for_user_message_uuids"].as_array().unwrap();
    assert_eq!(named.len(), STOP_IDS);
    assert_eq!(named[0], "u1");
    assert_eq!(named[STOP_IDS - 1], "u12");
    assert!(
        interrupt_request(&[])
            .get("for_user_message_uuids")
            .is_none()
    );

    let response = |turn: &str| {
        json!({ "type": "control_response", "response": {
            "subtype": "success", "request_id": "k1", "response": { "turn": turn } } })
    };
    // spared：这一轮照常（已经完了，在做的是别的）
    let (session, sink) = session();
    let mut handler = Handler::default();
    start_turn(&session);
    session.mark_stopping();
    handler.pending.insert("k1".into(), Pending::Interrupt);
    feed(&mut handler, &sink, &[response("spared")]);
    let after = state(&session);
    assert_eq!(after.info.stopping, None);
    assert!(after.info.turn.is_some());
    // idle：什么也没在做，这一轮按停下收尾
    handler.pending.insert("k1".into(), Pending::Interrupt);
    feed(&mut handler, &sink, &[response("idle")]);
    let after = state(&session);
    assert_eq!(after.info.turn, None);
    assert!(after.items.iter().any(|item| matches!(
        item.body,
        Body::Turn {
            outcome: TurnEnd::Stopped,
            ..
        }
    )));
}

#[test]
fn 压缩时显示正在压缩_压完写前后大小() {
    let (session, sink) = session();
    let mut handler = Handler::default();
    start_turn(&session);
    feed(
        &mut handler,
        &sink,
        &[json!({ "type": "system", "subtype": "status", "status": "compacting" })],
    );
    assert!(state(&session).info.compacting.is_some());
    feed(
        &mut handler,
        &sink,
        &[
            json!({ "type": "system", "subtype": "status", "status": null }),
            json!({ "type": "system", "subtype": "compact_boundary",
                "compact_metadata": { "trigger": "auto", "pre_tokens": 412000, "post_tokens": 19000 } }),
        ],
    );
    let after = state(&session);
    assert_eq!(after.info.compacting, None);
    assert_eq!(notices(&after), ["对话已压缩 · 上下文 412k → 19k"]);
}

#[test]
fn 用量到上限_写明哪一项_别的项的报告不覆盖() {
    let reset = now_ms() / 1000 + 3600;
    let (session, sink) = session();
    let mut handler = Handler::default();
    start_turn(&session);
    feed(
        &mut handler,
        &sink,
        &[
            json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected",
                "rateLimitType": "seven_day", "resetsAt": reset,
                "unifiedWindows": { "seven_day": { "utilization": 1.0, "resetsAt": reset, "status": "rejected" } } } }),
            json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "allowed",
                "rateLimitType": "five_hour", "resetsAt": reset - 100,
                "unifiedWindows": { "five_hour": { "utilization": 0.2, "resetsAt": reset - 100 } } } }),
            json!({ "type": "assistant", "parent_tool_use_id": null, "error": "rate_limit",
                "message": { "id": "d1", "model": "<synthetic>",
                    "content": [{ "type": "text", "text": "You've hit your weekly limit" }] } }),
            json!({ "type": "result", "subtype": "success", "is_error": true,
                "result": "You've hit your weekly limit" }),
        ],
    );
    let after = state(&session);
    let found = errors(&after);
    assert!(matches!(
        &found[..],
        [Body::Error { fail: Fail::Limit, limit, resets: Some(at), .. }] if limit == "7d" && *at == reset
    ));
    assert_eq!(after.info.resume, Some(reset + crate::agent::RESUME_MARGIN));

    // 只是请求太频繁（没有哪项被拒、原话不是用量）：按请求失败，不自动继续
    let (session, sink) = self::session();
    let mut handler = Handler::default();
    start_turn(&session);
    feed(
        &mut handler,
        &sink,
        &[
            json!({ "type": "assistant", "parent_tool_use_id": null, "error": "rate_limit",
                "message": { "id": "d1", "model": "<synthetic>",
                    "content": [{ "type": "text", "text": "API Error: Rate limit reached" }] } }),
            json!({ "type": "result", "subtype": "success", "is_error": true,
                "result": "API Error: Rate limit reached" }),
        ],
    );
    let after = state(&session);
    assert!(matches!(
        &errors(&after)[..],
        [Body::Error {
            fail: Fail::RateLimited,
            ..
        }]
    ));
    assert_eq!(after.info.resume, None);
}

#[test]
fn 恢复长对话时问要不要压缩_按设置答() {
    let dialog = json!({ "type": "control_request", "request_id": "r1", "request": {
        "subtype": "request_user_dialog", "dialog_kind": "resume_return",
        "payload": { "sessionAgeMinutes": 192, "estimatedTokens": 412000 } } });
    let answer = |replies: &[Value]| replies[0]["response"]["response"].clone();
    // 每次询问：问人
    let (session, sink) = session();
    let mut handler = Handler {
        prefs: Prefs::default().with(Some(Idle::Ask), None),
        ..Default::default()
    };
    assert!(feed(&mut handler, &sink, std::slice::from_ref(&dialog)).is_empty());
    let asks = state(&session).asks;
    assert!(matches!(
        &asks[..],
        [Ask { id, kind: AskKind::Compact { idle: 192, tokens: 412000 }, .. }] if id == "r1"
    ));
    // 没人在看（到点自动继续）：保留全部
    handler.dialog = None;
    handler.unattended = true;
    let replies = feed(&mut handler, &sink, std::slice::from_ref(&dialog));
    assert_eq!(answer(&replies)["result"], "continue");
    // 压缩后继续、保留全部：直接答
    for (idle, result) in [(Idle::Compact, "compact"), (Idle::Keep, "continue")] {
        let (_, sink) = self::session();
        let mut handler = Handler {
            prefs: Prefs::default().with(Some(idle), None),
            ..Default::default()
        };
        let replies = feed(&mut handler, &sink, std::slice::from_ref(&dialog));
        assert_eq!(answer(&replies)["behavior"], "completed");
        assert_eq!(answer(&replies)["result"], result);
    }
    // 别的询问：取消
    let (_, sink) = self::session();
    let mut handler = Handler::default();
    let other = json!({ "type": "control_request", "request_id": "r2", "request": {
        "subtype": "request_user_dialog", "dialog_kind": "something_else", "payload": {} } });
    let replies = feed(&mut handler, &sink, &[other]);
    assert_eq!(answer(&replies)["behavior"], "cancelled");
}
