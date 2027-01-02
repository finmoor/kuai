//! 程序列的步骤：这一轮在干活时写在输入框上面，点开是整份清单，停下了就收走。

use super::*;
use crate::testkit::until;

const STEPS: &str = "chat-steps";

#[gpui_kit::test]
async fn 步骤写在输入框上面_点开是清单_停下了收走(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "steps");
    let (command, config) = fake_claude(&ui);
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;

    let cwd = repo.to_string_lossy().into_owned();
    let open = serde_json::json!({
        "agent": "claude",
        "command": command,
        "key": fr_core::task::term_key(&cwd, 1),
        "cwd": cwd,
        "text": "endless",
    });
    ui.kuai(&["api", "chat.open", &open.to_string()]);
    let (id, _) = first_terminal(&ui, handle, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    until(cx, handle, "在干活，还没有步骤", |window, cx| {
        ws.read(cx).chat_shown(cx) && shown(window, "chat-stop") && !shown(window, STEPS)
    })
    .await;

    let record = subs::main_record(&config);
    let list = |nth: usize, states: [&str; 3]| {
        use std::io::Write as _;
        let text = std::fs::read_to_string(&record).unwrap();
        let last = (text.lines().rev())
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .find_map(|line| line["uuid"].as_str().map(str::to_string));
        let todos: Vec<_> = (states.iter().zip(["改接口", "补测试", "写说明"]))
            .map(|(state, text)| serde_json::json!({"content": text, "status": state}))
            .collect();
        let line = serde_json::json!({"type": "assistant", "uuid": format!("list-{nth}"),
            "parentUuid": last, "timestamp": chrono::Utc::now().to_rfc3339(),
            "message": {"role": "assistant", "model": "claude-fake", "content": [
                {"type": "tool_use", "id": format!("toolu_list_{nth}"), "name": "TodoWrite",
                 "input": {"todos": todos}}]}});
        let mut file = (std::fs::OpenOptions::new().append(true))
            .open(&record)
            .unwrap();
        writeln!(file, "{line}").unwrap();
    };
    let says = |window: &gpui_kit::Window, what: &str| {
        let row = window.try_find(STEPS);
        row.and_then(|one| one.label().map(|label| label == what)) == Some(true)
    };
    list(1, ["completed", "in_progress", "pending"]);
    until(cx, handle, "写着做到哪一步", |window, _| {
        says(window, "1/3 补测试") && !shown(window, "chat-steps-list")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click(STEPS, cx));
    until(cx, handle, "点开是清单", |window, _| {
        shown(window, "chat-steps-list")
    })
    .await;
    // 做到下一步了：跟着变，还开着
    list(2, ["completed", "completed", "in_progress"]);
    until(cx, handle, "做到下一步了", |window, _| {
        says(window, "2/3 写说明") && shown(window, "chat-steps-list")
    })
    .await;
    ui.kuai(&["session", "cancel", &id]);
    until(cx, handle, "停下了就收走", |window, _| {
        !shown(window, STEPS) && !shown(window, "chat-stop")
    })
    .await;
    ui.kuai(&["session", "close", &id, "-y"]);
    ui.finish(cx);
}
