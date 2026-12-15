//! ACP 的通知和请求怎么变成条目（喂 JSON，不启动程序）。数据照 agy 1.5.27 实际发的编的。

use super::*;
use crate::agent::{Session, Sink};
use crate::launch_env::gbk::{gbk, stderr_bytes};
use crate::sync::LockExt as _;
use fr_core::agent::{Fail, Info, Question, State, Status};

fn session() -> (Arc<Session>, Sink) {
    let session = Session::build(
        "a3".into(),
        fr_core::program::Program::AGY,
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
    let opened = json!({ "modes": { "currentModeId": "default", "availableModes":
        [{ "id": "default" }, { "id": "accept-edits" }, { "id": "auto" }, { "id": "plan" }] } });
    let options = Options::read(Flavor::Agy, &opened);
    let ids: Vec<String> = options
        .caps_modes()
        .into_iter()
        .map(|mode| mode.id)
        .collect();
    assert_eq!(ids, ["supervised", "edits", "auto", "plan", "full"]);
    assert_eq!(options.theirs("full").as_deref(), Some("auto"));
    assert_eq!(options.theirs("supervised").as_deref(), Some("default"));
    assert_eq!(options.ours("accept-edits").as_deref(), Some("edits"));
    assert!(!options.native_full());
    // agy 没选模式时照原来的用 auto；没报模式的照它已知的几种
    assert_eq!(options.default_mode(), "auto");
    let bare = Options::read(Flavor::Agy, &json!({}));
    let ids: Vec<String> = bare.caps_modes().into_iter().map(|mode| mode.id).collect();
    assert_eq!(ids, ["supervised", "edits", "plan", "auto", "full"]);
    assert!(
        bare.caps_modes()
            .iter()
            .any(|mode| mode.id == "auto" && mode.default)
    );
    // 没报模式的也认 `session/set_mode`，没列出来的模式照它已知的写法发
    assert!(bare.sets_mode() && !bare.has_modes);
    assert_eq!(bare.theirs("edits").as_deref(), Some("accept-edits"));
    assert_eq!(bare.theirs("full").as_deref(), Some("auto"));
    // 别家的写法在 agy 上不认：列了 `yolo` 完全访问也还是 `auto` 加我们放行
    let odd = json!({ "modes": { "currentModeId": "default", "availableModes":
        [{ "id": "default" }, { "id": "plan" }, { "id": "yolo" }, { "id": "build" }] } });
    let odd = Options::read(Flavor::Agy, &odd);
    let ids: Vec<String> = odd.caps_modes().into_iter().map(|mode| mode.id).collect();
    assert_eq!(ids, ["supervised", "plan", "full"]);
    assert!(!odd.native_full());
    assert_eq!(odd.theirs("full").as_deref(), Some("auto"));
    assert_eq!(odd.ours("yolo"), None);
    // 通用的程序认这些写法，没报模式的不发
    let generic = Options::read(Flavor::Generic, &json!({}));
    assert!(!generic.sets_mode());
    assert_eq!(generic.ours("yolo").as_deref(), Some("full"));
    // 模型：老的接口，深度并进模型名
    let opened = json!({ "models": { "currentModelId": "gemini-4-hydrogen-high", "availableModels": [
        { "modelId": "gemini-4-hydrogen-high", "name": "Gemini 4 Hydrogen (High)" },
        { "modelId": "gemini-4-hydrogen-low", "name": "Gemini 4 Hydrogen (Low)" } ] } });
    let options = Options::read(Flavor::Agy, &opened);
    assert!(options.effort_in_model());
    assert_eq!(
        (options.model.as_str(), options.effort.as_str()),
        ("gemini-4-hydrogen", "high")
    );
    assert_eq!(
        options.model_request("s", "gemini-4-hydrogen", "low").1["modelId"],
        "gemini-4-hydrogen-low"
    );
}

/// Qwen Code 0.29.10 的 `session/new` 回答（模型用的是假的服务）：config options 和老的
/// `models`、`modes` 都报，通用程序认前者。
fn qwen_opened() -> Value {
    json!({
        "sessionId": "11ca",
        "models": { "currentModelId": "$runtime|openai|fake-model(openai)", "availableModels": [
            { "modelId": "$runtime|openai|fake-model(openai)", "name": "fake-model" } ] },
        "modes": { "currentModeId": "auto", "availableModes": [
            { "id": "plan", "name": "Plan" }, { "id": "default", "name": "Default" },
            { "id": "auto-edit", "name": "Auto Edit" }, { "id": "auto", "name": "Auto" },
            { "id": "yolo", "name": "YOLO" } ] },
        "configOptions": [
            { "id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "auto",
              "options": [ { "value": "plan", "name": "Plan" }, { "value": "default", "name": "Default" },
                           { "value": "auto-edit", "name": "Auto Edit" }, { "value": "auto", "name": "Auto" },
                           { "value": "yolo", "name": "YOLO" } ] },
            { "id": "model", "name": "Model", "category": "model", "type": "select",
              "currentValue": "$runtime|openai|fake-model(openai)",
              "options": [ { "value": "$runtime|openai|fake-model(openai)", "name": "fake-model" } ] },
            { "id": "workflow_mode", "name": "Workflow mode", "type": "select", "currentValue": "off",
              "options": [ { "value": "off", "name": "Off" }, { "value": "on", "name": "On" } ] }
        ]
    })
}

#[test]
fn 通用程序照_config_options_读模型和模式() {
    let options = Options::read(Flavor::Generic, &qwen_opened());
    assert_eq!(options.model_config.as_deref(), Some("model"));
    assert_eq!(options.mode_config.as_deref(), Some("mode"));
    assert_eq!(options.models.len(), 1);
    assert_eq!(options.models[0].name, "fake-model");
    assert!(options.models[0].default && options.models[0].efforts.is_empty());
    let modes = options.caps_modes();
    let ids: Vec<&str> = modes.iter().map(|mode| mode.id.as_str()).collect();
    // 程序自己有 yolo：完全访问交给它，不由我们放行
    assert_eq!(ids, ["plan", "supervised", "edits", "auto", "full"]);
    assert!(options.native_full());
    assert_eq!(options.theirs("full").as_deref(), Some("yolo"));
    assert_eq!(options.theirs("edits").as_deref(), Some("auto-edit"));
    // 没选模式：照程序现在的
    assert_eq!(options.default_mode(), "auto");
    assert!(modes.iter().any(|mode| mode.id == "auto" && mode.default));
    let (method, params) = options.mode_request("s", "yolo");
    assert_eq!(method, "session/set_config_option");
    assert_eq!(
        params,
        json!({ "sessionId": "s", "configId": "mode", "value": "yolo" })
    );
    let (method, params) = options.model_request("s", "m2", "high");
    assert_eq!(method, "session/set_config_option");
    assert_eq!(params["value"], "m2");
    // 没有单独的思考深度：不能选
    assert_eq!(
        options.effort_change("s", "high", true),
        Err("fake-model 不支持思考深度".to_string())
    );
    assert!(!options.effort_in_model());
}

#[test]
fn 通用程序_思考深度单独一项_分组的模型摊平() {
    let opened = json!({ "configOptions": [
        { "id": "m", "name": "Model", "category": "model", "type": "select", "currentValue": "b",
          "options": [ { "group": "g1", "name": "One", "options": [ { "value": "a", "name": "A" } ] },
                       { "group": "g2", "name": "Two", "options": [ { "value": "b", "name": "B" } ] } ] },
        { "id": "effort", "name": "Reasoning", "category": "thought_level", "type": "select", "currentValue": "medium",
          "options": [ { "value": "low", "name": "Low" }, { "value": "medium", "name": "Medium" }, { "value": "high", "name": "High" } ] },
        { "id": "fast", "name": "Fast", "type": "boolean", "currentValue": false }
    ] });
    let options = Options::read(Flavor::Generic, &opened);
    let ids: Vec<&str> = options
        .models
        .iter()
        .map(|model| model.id.as_str())
        .collect();
    assert_eq!(ids, ["a", "b"]);
    assert!(options.models[1].default);
    // 程序报的几档是现在的模型 b 的：只标给 b。a 有哪几档要换过去才知道
    assert!(options.models[0].efforts.is_empty());
    assert_eq!(options.models[1].efforts, ["low", "medium", "high"]);
    assert_eq!(options.models[1].effort, "medium");
    assert_eq!(
        (options.model.as_str(), options.effort.as_str()),
        ("b", "medium")
    );
    let (_, params) = options.effort_change("s", "high", true).unwrap();
    assert_eq!(
        params,
        json!({ "sessionId": "s", "configId": "effort", "value": "high" })
    );
    // 现在的模型没有的档：不发，说没有；刚换了模型还不知道新模型有哪几档时照发
    assert_eq!(
        options.effort_change("s", "max", true),
        Err("B 不支持思考深度 max".to_string())
    );
    assert!(options.effort_change("s", "max", false).is_ok());
    // 没报模式：只有「每次询问」（照程序的）和完全访问（我们放行），完全访问不用改程序的模式
    let ids: Vec<String> = options
        .caps_modes()
        .into_iter()
        .map(|mode| mode.id)
        .collect();
    assert_eq!(ids, ["supervised", "full"]);
    assert_eq!(options.theirs("full"), None);
    assert_eq!(options.theirs("supervised"), None);
}

#[test]
fn 通用程序_只有老接口时照老的() {
    let mut opened = qwen_opened();
    opened.as_object_mut().unwrap().remove("configOptions");
    let options = Options::read(Flavor::Generic, &opened);
    assert_eq!(options.model_config, None);
    assert_eq!(options.model, "$runtime|openai|fake-model(openai)");
    let (method, params) = options.model_request("s", "x-high", "high");
    // 通用程序的模型名不拆深度
    assert_eq!(method, "session/set_model");
    assert_eq!(params["modelId"], "x-high");
    let (method, params) = options.mode_request("s", "plan");
    assert_eq!(method, "session/set_mode");
    assert_eq!(params["modeId"], "plan");
}

#[test]
fn 程序报了新的设置_界面跟着换() {
    let (session, sink) = session();
    let opened = qwen_opened();
    let mut handler = Handler {
        options: Options::read(Flavor::Generic, &opened),
        legacy: legacy_part(&opened),
        ..Default::default()
    };
    let mut configs = opened["configOptions"].clone();
    configs[0]["currentValue"] = json!("plan");
    configs[1]["options"] = json!([
        { "value": "$runtime|openai|fake-model(openai)", "name": "fake-model" },
        { "value": "other", "name": "Other" } ]);
    configs[1]["currentValue"] = json!("other");
    update(
        &mut handler,
        &sink,
        json!({ "sessionUpdate": "config_option_update", "configOptions": configs }),
    );
    let state = state(&session);
    assert_eq!(state.info.model, "other");
    assert_eq!(state.info.mode, "plan");
    assert_eq!(state.caps.models.len(), 2);
    assert_eq!(handler.options.mode, "plan");
}

#[test]
fn 设置的回答并进开会话的回答() {
    let mut opened = qwen_opened();
    let params = json!({ "sessionId": "s", "configId": "mode", "value": "plan" });
    // 回答没带整份的：照请求改
    merge_set(
        &mut opened,
        "session/set_config_option",
        &params,
        &json!({}),
    );
    assert_eq!(opened["configOptions"][0]["currentValue"], "plan");
    merge_set(
        &mut opened,
        "session/set_config_option",
        &params,
        &json!({ "configOptions": [] }),
    );
    assert_eq!(opened["configOptions"], json!([]));
    merge_set(
        &mut opened,
        "session/set_model",
        &json!({ "modelId": "x" }),
        &Value::Null,
    );
    assert_eq!(opened["models"]["currentModelId"], "x");
}

#[test]
fn 要先登录时说怎么登录() {
    let init = json!({ "authMethods": [
        { "id": "copilot-login", "name": "Log in with Copilot CLI", "description": "Run `copilot login` in the terminal" },
        { "id": "x", "name": "Other" } ] });
    let hint = auth_hint(&init);
    assert!(hint.contains("- Log in with Copilot CLI：Run `copilot login` in the terminal"));
    assert!(hint.contains("- Other"));
    assert!(!auth_hint(&json!({})).is_empty());
    assert_eq!(
        agent_name(&json!({ "agentInfo": { "name": "qwen-code", "title": "Qwen Code" } })),
        "Qwen Code"
    );
    assert_eq!(
        agent_name(&json!({ "agentInfo": { "name": "kimi" } })),
        "kimi"
    );
    let kimi = Program::by_id("kimi").unwrap();
    assert_eq!(acp_args(kimi, "kimi acp"), ["acp"]);
    assert_eq!(acp_args(Program::ACP, "qwen --acp"), ["--acp"]);
    assert_eq!(acp_args(Program::AGY, "agy --x"), ["acp"]);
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
    handler.on_prompt_done(
        &sink,
        &Value::Null,
        Some(("quota exceeded".into(), Fail::Limit)),
    );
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
            .any(|item| matches!(&item.body, Body::Error { text, .. } if text == "quota exceeded"))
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

#[test]
fn 目录的点点按字面去掉() {
    // 按路径的各段比，不比字符串：Windows 上分隔符会变成 `\`。
    let tidy = |path: &str| tidy_path(std::path::Path::new(path));
    assert_eq!(tidy("/a/b/../../c/./d"), std::path::Path::new("/c/d"));
    assert_eq!(tidy("/../a"), std::path::Path::new("/a"));
    assert_eq!(tidy("a/../../b"), std::path::Path::new("../b"));
}

/// OpenCode 1.19.6 `opencode acp` 的 `session/new`：模式只在 config options 里，`build` 和 `plan`。
#[test]
fn 认不出的现用模式当每次询问() {
    let opened = json!({ "configOptions": [
        { "id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "opencode/big-pickle",
          "options": [ { "value": "opencode/big-pickle", "name": "Big Pickle" } ] },
        { "id": "mode", "name": "Session Mode", "category": "mode", "type": "select", "currentValue": "build",
          "options": [ { "value": "build", "name": "build" }, { "value": "plan", "name": "plan" } ] } ] });
    let options = Options::read(Flavor::Generic, &opened);
    let modes: Vec<(String, bool)> = (options.caps_modes().into_iter())
        .map(|mode| (mode.id, mode.default))
        .collect();
    assert_eq!(
        modes,
        [
            ("supervised".into(), true),
            ("plan".into(), false),
            ("full".into(), false)
        ]
    );
    // 完全访问：程序没有，用它的 build、要批准的我们放行
    assert_eq!(options.theirs("full").as_deref(), Some("build"));
    // 别的程序自己起名的现用模式
    let mut opened = opened;
    opened["configOptions"][1] = json!({ "id": "mode", "category": "mode", "type": "select",
        "currentValue": "agent", "options": [ { "value": "agent", "name": "Agent" }, { "value": "plan", "name": "Plan" } ] });
    let options = Options::read(Flavor::Generic, &opened);
    assert_eq!(options.theirs("supervised").as_deref(), Some("agent"));
    assert_eq!(options.default_mode(), "supervised");
}

#[test]
fn 没装的程序_给出安装命令() {
    let qwen = missing_program("qwen", false);
    assert!(
        qwen.contains("npm install -g @qwen-code/qwen-code"),
        "{qwen}"
    );
    let kimi = missing_program("kimi", true);
    assert!(kimi.contains("install.ps1"), "{kimi}");
    let other = missing_program("foo", false);
    assert!(other.contains("foo"), "{other}");
}

/// agy 1.5.30 的握手两套都报：老的模型列表（深度写在名字里）、模式，和新的 config options（模型、
/// 思考深度 `thought_level`、模式分开）。agy 只认老的那套：换深度还是换模型名，新的那套的通知也不管。
fn agy_1_5_30_opened() -> Value {
    let models = [
        ("gemini-4-hydrogen-low", "Gemini 4 Hydrogen (Low)"),
        ("gemini-4-hydrogen-medium", "Gemini 4 Hydrogen (Medium)"),
        ("gemini-4-hydrogen-high", "Gemini 4 Hydrogen (High)"),
        ("gemini-4-helium-low", "Gemini 4 Helium (Low)"),
        ("gemini-4-helium-high", "Gemini 4 Helium (High)"),
    ]
    .map(|(id, name)| json!({ "modelId": id, "name": name }));
    let select = |values: &[&str]| -> Vec<Value> {
        values
            .iter()
            .map(|v| json!({ "value": v, "name": v }))
            .collect()
    };
    let modes =
        ["default", "accept-edits", "plan", "auto"].map(|id| json!({ "id": id, "name": id }));
    json!({
        "sessionId": "s1",
        "models": { "availableModels": models, "currentModelId": "gemini-4-hydrogen-high" },
        "modes": {
            "availableModes": modes,
            "currentModeId": "auto",
        },
        "configOptions": [
            { "id": "model", "name": "Model", "category": "model", "type": "select",
              "currentValue": "gemini-4-hydrogen",
              "options": select(&["gemini-4-hydrogen", "gemini-4-helium"]) },
            { "id": "thought_level", "name": "Thinking", "category": "thought_level", "type": "select",
              "currentValue": "high", "options": select(&["low", "medium", "high"]) },
            { "id": "mode", "name": "Mode", "category": "mode", "type": "select",
              "currentValue": "auto", "options": select(&["default", "accept-edits", "plan", "auto"]) },
        ],
    })
}

#[test]
fn agy_两套设置都报时_换深度还是换模型名() {
    let opened = agy_1_5_30_opened();
    let options = Options::read(Flavor::Agy, &opened);
    assert!(options.effort_in_model(), "深度跟着模型名走");
    assert_eq!(
        (options.model.as_str(), options.effort.as_str()),
        ("gemini-4-hydrogen", "high")
    );
    assert_eq!(options.models[0].efforts, ["low", "medium", "high"]);
    assert_eq!(options.models[1].efforts, ["low", "high"]);
    // 换深度、换模型都是 `session/set_model`，名字里带深度
    assert_eq!(
        options.model_request("s1", "gemini-4-hydrogen", "low"),
        (
            "session/set_model",
            json!({ "sessionId": "s1", "modelId": "gemini-4-hydrogen-low" })
        )
    );
    assert!(options.effort_change("s1", "low", true).is_err());
    assert_eq!(
        options.mode_request("s1", "plan"),
        (
            "session/set_mode",
            json!({ "sessionId": "s1", "modeId": "plan" })
        )
    );
    // 同样的回答，通用的程序照新的那套
    let generic = Options::read(Flavor::Generic, &opened);
    assert!(!generic.effort_in_model());
    assert_eq!(
        generic.effort_change("s1", "low", true).unwrap().0,
        "session/set_config_option"
    );

    // agy 发 `config_option_update`（新的那套变了）：不管，显示照老的那套
    let (session, sink) = session();
    let mut handler = Handler {
        options: options.clone(),
        legacy: legacy_part(&opened),
        ..Default::default()
    };
    sink.info(|info| {
        info.model = "gemini-4-hydrogen".into();
        info.effort = "high".into();
        info.mode = "auto".into();
    });
    update(
        &mut handler,
        &sink,
        json!({ "sessionUpdate": "config_option_update", "configOptions": [
            { "id": "model", "category": "model", "type": "select", "currentValue": "gemini-4-helium",
              "options": [{ "value": "gemini-4-helium", "name": "x" }] },
            { "id": "mode", "category": "mode", "type": "select", "currentValue": "default",
              "options": [{ "value": "default", "name": "x" }] },
        ] }),
    );
    assert_eq!(handler.options, options);
    let info = state(&session).info;
    assert_eq!(
        (
            info.model.as_str(),
            info.effort.as_str(),
            info.mode.as_str()
        ),
        ("gemini-4-hydrogen", "high", "auto")
    );
}

#[test]
fn 标准错误里有_gbk_的行_不会读到那里就停() {
    // 以前按 UTF-8 一行行读，碰到 GBK 那行就停了，只剩第一行
    use std::io::BufRead as _;
    let old: Vec<String> = (BufReader::new(&stderr_bytes()[..]).lines())
        .map_while(Result::ok)
        .collect();
    assert_eq!(old, ["starting"]);
    // 现在按字节读：解不出来的有损解，后面的行都在
    let tail = Mutex::new(Vec::new());
    keep_tail(&stderr_bytes()[..], &tail, crate::launch_env::text_of);
    let tail = lock(&tail).clone();
    assert_eq!(tail.len(), 4, "{tail:?}");
    assert_eq!(tail[0], "starting");
    assert_eq!(tail[3], "last line");
}

#[test]
fn 中文_windows_上找不到程序_还是说怎么装() {
    // 系统代码页是 GBK 时（中文 Windows 上 text_of 就这样解）
    let tail = Tail::default();
    keep_tail(&stderr_bytes()[..], &tail.lines, gbk);
    tail.finish();
    assert_eq!(
        tail.settled(),
        [
            "starting",
            "'kuai-no-such' 不是内部或外部命令，也不是可运行的程序",
            "或批处理文件。",
            "last line",
        ]
    );
    let err = failure(anyhow::anyhow!("程序没有回答"), &tail, "kuai-no-such --acp");
    assert_eq!(err.to_string(), missing_program("kuai-no-such", true));
}

/// 真的 Windows 接口按 936（GBK）解，跟 cmd 在中文系统上写的对得上。
#[cfg(windows)]
#[test]
fn windows_按代码页_936_解_cmd_的报错() {
    let text =
        crate::launch_env::code_page_text(crate::launch_env::gbk::GBK_NOT_FOUND, 936).unwrap();
    assert_eq!(
        text,
        "'kuai-no-such' 不是内部或外部命令，也不是可运行的程序\r\n或批处理文件。\r\n"
    );
}

/// 照协议的例子编的表单：文字（必填）、单选（`oneOf`）、多选、是否（不必填）、整数。
fn form_request(id: u64) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": "elicitation/create", "params": {
        "sessionId": "s", "toolCallId": "c9", "mode": "form",
        "message": "Set up the new project",
        "requestedSchema": { "type": "object", "required": ["name", "lang", "tags"], "properties": {
            "name": { "type": "string", "title": "Project name", "minLength": 1 },
            "lang": { "type": "string", "title": "Language",
                      "oneOf": [{ "const": "rs", "title": "Rust" }, { "const": "py", "title": "Python" }] },
            "tags": { "type": "array", "title": "Tags", "minItems": 1,
                      "items": { "type": "string", "enum": ["cli", "web", "lib"] } },
            "public": { "type": "boolean", "title": "Public", "default": false },
            "port": { "type": "integer", "title": "Port", "minimum": 1, "maximum": 65535 }
        } } } })
}

#[test]
fn 中途提问的表单_列成问题() {
    let (session, sink) = session();
    let mut handler = Handler {
        running: true,
        ..Default::default()
    };
    assert!(handler.on_request(&sink, &form_request(11)).is_empty());
    let state = state(&session);
    let ask = &state.asks[0];
    assert_eq!(ask.id, "e11");
    assert_eq!(ask.item, "c9");
    let AskKind::Question { questions } = &ask.kind else {
        panic!("{:?}", ask.kind);
    };
    let ids: Vec<&str> = questions.iter().map(|q| q.id.as_str()).collect();
    assert_eq!(ids, ["name", "lang", "tags", "public", "port"]);
    assert!(questions[0].text.starts_with("Set up the new project\n\n"));
    assert!(questions[0].other && questions[0].options.is_empty());
    let labels = |q: &Question| {
        q.options
            .iter()
            .map(|o| o.label.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(labels(&questions[1]), ["Rust", "Python"]);
    assert!(!questions[1].multi && !questions[1].other);
    assert_eq!(labels(&questions[2]), ["cli", "web", "lib"]);
    assert!(questions[2].multi);
    assert!(
        questions[2].text.contains("至少选择 1 项"),
        "{}",
        questions[2].text
    );
    assert_eq!(labels(&questions[3]), ["是", "否", "留空"]);
    assert!(
        questions[3].text.contains("默认 false"),
        "{}",
        questions[3].text
    );
    assert!(questions[4].other);
    assert_eq!(labels(&questions[4]), ["留空"]);
    assert!(questions[4].text.contains("整数") && questions[4].text.contains("1–65535"));
    let PendingAsk::Form { fields, .. } = &handler.asks["e11"] else {
        panic!("不是表单");
    };
    // 答了照类型转回去
    let content = elicit::content(
        fields,
        &[
            vec!["kuai".into()],
            vec!["Rust".into()],
            vec!["cli".into(), "lib".into()],
            vec!["是".into()],
            vec!["8080".into()],
        ],
    )
    .unwrap();
    assert_eq!(
        content,
        json!({ "name": "kuai", "lang": "rs", "tags": ["cli", "lib"], "public": true, "port": 8080 })
    );
    // 不必填的选「不填」、空着：不带
    let content = elicit::content(
        fields,
        &[
            vec!["kuai".into()],
            vec!["Python".into()],
            vec!["web".into()],
            vec!["留空".into()],
            vec![],
        ],
    )
    .unwrap();
    assert_eq!(
        content,
        json!({ "name": "kuai", "lang": "py", "tags": ["web"] })
    );
    // 填得不对的报错
    let wrong =
        |answers: Vec<Vec<String>>| elicit::content(fields, &answers).unwrap_err().to_string();
    let base = || {
        vec![
            vec!["kuai".to_string()],
            vec!["Rust".to_string()],
            vec!["cli".to_string()],
            vec![],
            vec![],
        ]
    };
    let mut answers = base();
    answers[4] = vec!["80.5".into()];
    assert!(wrong(answers).contains("Port"));
    let mut answers = base();
    answers[0] = vec!["  ".into()];
    assert!(wrong(answers).contains("Project name"));
}

#[test]
fn 中途提问的链接_列成卡片_程序做完了收起来() {
    let (session, sink) = session();
    let mut handler = Handler {
        running: true,
        ..Default::default()
    };
    let request = json!({ "jsonrpc": "2.0", "id": 12, "method": "elicitation/create", "params": {
        "sessionId": "s", "mode": "url", "elicitationId": "el-1",
        "url": "https://example.com/authorize", "message": "Authorize GitHub access" } });
    assert!(handler.on_request(&sink, &request).is_empty());
    let ask = state(&session).asks[0].clone();
    match &ask.kind {
        AskKind::Approve {
            title,
            detail,
            choices,
            custom,
        } => {
            assert!(custom, "照原样写标题、按钮写选项的说法");
            assert_eq!(title, "Authorize GitHub access");
            assert!(detail.contains("https://example.com/authorize"));
            assert_eq!(choices[0].id, "accept");
            assert_eq!(choices[1].kind, ChoiceKind::Deny);
        }
        other => panic!("{other:?}"),
    }
    // 别的编号的不管
    assert!(
        handler
            .on_complete(&sink, &json!({ "elicitationId": "other" }))
            .is_empty()
    );
    let replies = handler.on_complete(&sink, &json!({ "elicitationId": "el-1" }));
    assert_eq!(replies[0]["id"], 12);
    assert_eq!(replies[0]["result"]["action"], "accept");
    assert!(state(&session).asks.is_empty());
    assert!(handler.asks.is_empty());
    // 认不得的模式（没说过支持的）：照规范回参数不对，不列卡片
    let replies = handler.on_request(
        &sink,
        &json!({ "id": 13, "method": "elicitation/create", "params": { "mode": "_browser", "message": "x" } }),
    );
    assert_eq!(replies[0]["id"], 13);
    assert_eq!(replies[0]["error"]["code"], -32602);
    assert!(replies[0].get("result").is_none());
    assert!(state(&session).asks.is_empty());
}

/// 握手时程序问人（[`Io::ask_person`]）：等人回答的那一段不算在握手的时限里。
#[test]
fn 握手等人回答时不计时() {
    // 一个真的进程（这个测试程序自己，什么都不跑就退出）：要的只是它的 Killer
    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", "没有这个测试"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let (tree, _pipes) = fr_core::exec::Tree::spawn(&mut cmd).unwrap();
    let killer = tree.killer();
    let wait = Duration::from_millis(300);
    let hold = Arc::new(AtomicBool::new(false));
    // 没在等人：过了时限算没响应
    let err = within_for(&killer, wait, &hold, || {
        std::thread::sleep(Duration::from_millis(900));
        Ok(())
    })
    .unwrap_err();
    assert!(err.to_string().contains(tr("程序未响应")), "{err:#}");
    // 等人回答的那一段不算；答完了重新算
    let held = hold.clone();
    within_for(&killer, wait, &hold, || {
        held.store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(900));
        held.store(false, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(100));
        Ok(())
    })
    .unwrap();
    killer.end();
}

#[test]
fn 中途提问只对通用的程序说() {
    let agy = initialize_params(Flavor::Agy);
    assert!(agy["clientCapabilities"].get("elicitation").is_none());
    let generic = initialize_params(Flavor::Generic);
    assert_eq!(
        generic["clientCapabilities"]["elicitation"],
        json!({ "form": {}, "url": {} })
    );
}

#[test]
fn 登录方式_标准的_qwen_的_copilot_的都认() {
    // 标准写法、Qwen Code 写在 _meta 的、Copilot CLI 写在 _meta.terminal-auth 的、程序自己办的
    let init = json!({"authMethods": [
        {"id": "oauth", "name": "Sign in", "description": "Opens a browser"},
        {"id": "term", "name": "Terminal", "type": "terminal", "args": ["login"], "env": {"A": "1"}},
        {"id": "qwen-oauth", "name": "Qwen OAuth", "_meta": {"type": "terminal", "args": ["--auth"]}},
        {"id": "copilot-login", "name": "",
         "_meta": {"terminal-auth": {"command": "copilot", "args": ["login"], "label": "Copilot"}}},
        {"name": "没有编号的不要"}
    ]});
    let methods = login::methods(&init);
    let got: Vec<_> = methods
        .iter()
        .map(|m| (m.id.as_str(), m.name.as_str(), m.terminal.clone()))
        .collect();
    let terminal = |run: login::Run, args: &[&str], env: &[(&str, &str)]| {
        Some(login::Terminal {
            run,
            args: args.iter().map(|w| w.to_string()).collect(),
            env: (env.iter())
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect(),
        })
    };
    assert_eq!(
        got,
        [
            ("oauth", "Sign in", None),
            (
                "term",
                "Terminal",
                terminal(login::Run::Whole, &["login"], &[("A", "1")])
            ),
            (
                "qwen-oauth",
                "Qwen OAuth",
                terminal(login::Run::Program, &["--auth"], &[])
            ),
            (
                "copilot-login",
                "copilot-login",
                terminal(login::Run::Given("copilot".into()), &["login"], &[])
            ),
        ]
    );
    assert_eq!(methods[0].description, "Opens a browser");
    assert!(login::methods(&json!({})).is_empty());
}

#[test]
fn 程序的提示和压缩对话_写成提示() {
    let caps = &initialize_params(Flavor::Generic)["clientCapabilities"];
    assert_eq!(caps["session"], json!({ "notices": {}, "compaction": {} }));
    assert!(
        initialize_params(Flavor::Agy)["clientCapabilities"]
            .get("session")
            .is_none()
    );
    let (session, sink) = session();
    let mut handler = Handler::default();
    let notices = |session: &Session| -> Vec<(String, bool)> {
        (state(session).items.iter())
            .filter_map(|item| match &item.body {
                Body::Notice { text, warn } => Some((text.clone(), *warn)),
                _ => None,
            })
            .collect()
    };
    update(
        &mut handler,
        &sink,
        json!({ "sessionUpdate": "notice", "severity": "warning",
        "title": "Rate limited", "description": "Retrying in 10s" }),
    );
    update(
        &mut handler,
        &sink,
        json!({ "sessionUpdate": "notice", "severity": "info",
        "title": "Indexed 120 files" }),
    );
    update(
        &mut handler,
        &sink,
        json!({ "sessionUpdate": "notice", "severity": "info", "title": " " }),
    );
    // 压缩：开始的不说；做完了说一次（同一次又报一遍不再说）；没做成的带原因
    let compaction = |id: &str, status: &str| json!({ "sessionUpdate": "compaction_update", "compactionId": id, "status": status });
    update(&mut handler, &sink, compaction("c1", "in_progress"));
    update(&mut handler, &sink, compaction("c1", "completed"));
    update(&mut handler, &sink, compaction("c1", "completed"));
    let mut failed = compaction("c2", "failed");
    failed["error"] = json!("context too small");
    update(&mut handler, &sink, failed);
    // 做完了以后才来的摘要不再收
    let chunk = |id: &str, text: &str| {
        json!({ "sessionUpdate": "compaction_summary_chunk",
        "compactionId": id, "content": { "type": "text", "text": text } })
    };
    update(&mut handler, &sink, chunk("c1", "summary"));
    // 留下的摘要跟提示一起显示：一块一块来的接起来
    update(&mut handler, &sink, compaction("c3", "in_progress"));
    update(&mut handler, &sink, chunk("c3", "Fixed the login "));
    update(&mut handler, &sink, chunk("c3", "bug."));
    update(&mut handler, &sink, compaction("c3", "completed"));
    // 带了整份 `summary` 的换掉攒的
    update(&mut handler, &sink, chunk("c4", "draft"));
    let mut whole = compaction("c4", "completed");
    whole["summary"] = json!([
        { "type": "text", "text": "Final " },
        { "type": "text", "text": "summary." },
    ]);
    update(&mut handler, &sink, whole);
    // `summary` 是 null 的清掉攒的；取消的不说
    update(&mut handler, &sink, chunk("c5", "draft"));
    let mut cleared = compaction("c5", "completed");
    cleared["summary"] = Value::Null;
    update(&mut handler, &sink, cleared);
    update(&mut handler, &sink, chunk("c6", "draft"));
    update(&mut handler, &sink, compaction("c6", "cancelled"));
    update(&mut handler, &sink, compaction("c6", "completed"));
    // 太长的截掉
    let mut long = compaction("c7", "completed");
    long["summary"] = json!([{ "type": "text", "text": "长".repeat(SUMMARY_MAX + 10) }]);
    update(&mut handler, &sink, long);
    assert!(handler.summaries.is_empty());
    assert_eq!(
        notices(&session),
        [
            ("Rate limited\nRetrying in 10s".to_string(), true),
            ("Indexed 120 files".to_string(), false),
            ("对话已压缩".to_string(), false),
            ("压缩对话失败：context too small".to_string(), true),
            ("对话已压缩\nFixed the login bug.".to_string(), false),
            ("对话已压缩\nFinal summary.".to_string(), false),
            ("对话已压缩".to_string(), false),
            (format!("对话已压缩\n{}…", "长".repeat(SUMMARY_MAX)), false),
        ]
    );
}

/// 回答里的错误带上 `data` 里的细节（有的程序只说「Internal error」）；重复的不写两遍。
#[test]
fn 错误带上细节() {
    let text = |error: Value| error_text(&error);
    assert_eq!(
        text(json!({
            "code": -32603,
            "message": "Internal error",
            "data": { "details": "401 invalid access token or token expired" },
        })),
        "Internal error: 401 invalid access token or token expired"
    );
    assert_eq!(
        text(json!({ "message": "Bad request", "data": "model not found" })),
        "Bad request: model not found"
    );
    assert_eq!(
        text(json!({ "message": "Quota", "data": { "message": "Quota exceeded today" } })),
        "Quota exceeded today"
    );
    assert_eq!(
        text(json!({ "message": "quota exceeded", "data": { "detail": "quota" } })),
        "quota exceeded"
    );
    assert_eq!(
        text(json!({ "message": "quota exceeded", "data": { "code": 7 } })),
        "quota exceeded"
    );
    assert_eq!(text(json!({ "code": -32000 })), "error");
}
