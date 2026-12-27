//! 派出去的子任务：列在输入框上面，点进去看它自己的那个对话，边做边更新。

use super::*;

/// 列着的头一个子任务
const SUB: (&str, usize) = ("chat-sub", 0);

#[gpui_kit::test]
async fn 子任务列在输入框上面_点进去看它的对话_做完了不再列(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "subs");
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
        "text": "spawn kuaihelper",
    });
    ui.kuai(&["api", "chat.open", &open.to_string()]);
    let (id, _) = first_terminal(&ui, handle, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).chat_shown(cx))
        .await;
    cx.wait_for(handle, WAIT, |window, _| shown(window, SUB))
        .await;
    let name = in_window(cx, handle, |window, _| {
        (window.try_find(SUB)).and_then(|one| one.label().map(|label| label.to_string()))
    });
    assert_eq!(name.as_deref(), Some("kuaihelper"));

    // 点进去：它自己的对话，派它的那句当用户说的
    in_window(cx, handle, |window, cx| window.click(SUB, cx));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "chat-side-name") && shown(window, "chat-said-kuaihelper-0")
    })
    .await;

    // 又说了一段：跟着出来
    let record = side_record(&config, "kuaihelper");
    let say = |uuid: &str, stop: &str| {
        use std::io::Write as _;
        let line = serde_json::json!({"type": "assistant", "uuid": uuid, "isSidechain": true,
            "timestamp": chrono::Utc::now().to_rfc3339(),
            "message": {"role": "assistant", "model": "claude-fake", "stop_reason": stop,
                "content": [{"type": "text", "text": uuid}]}});
        let mut file = (std::fs::OpenOptions::new().append(true))
            .open(&record)
            .unwrap();
        writeln!(file, "{line}").unwrap();
    };
    say("kuaihelper-1", "tool_use");
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "chat-said-kuaihelper-1:0")
    })
    .await;

    // 返回主对话，还列着；做完了就不列了
    in_window(cx, handle, |window, cx| window.click("chat-side-back", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        !shown(window, "chat-side-name") && shown(window, SUB)
    })
    .await;
    say("kuaihelper-2", "end_turn");
    cx.wait_for(handle, WAIT, |window, _| !shown(window, SUB))
        .await;
    ui.kuai(&["session", "close", &id, "-y"]);
    ui.finish(cx);
}

/// 假 Claude Code 派出去的子任务 `name` 的记录文件。
fn side_record(config: &Path, name: &str) -> PathBuf {
    let projects = std::fs::read_dir(config.join("projects")).unwrap();
    let sessions = (projects.flatten())
        .filter_map(|project| std::fs::read_dir(project.path()).ok())
        .flat_map(|sessions| sessions.flatten());
    (sessions.map(|session| session.path().join("subagents")))
        .map(|dir| dir.join(format!("agent-{name}.jsonl")))
        .find(|file| file.exists())
        .unwrap()
}
