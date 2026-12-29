//! 额度用完停下的会话：对话里「重置后继续」的开关，设置里的「额度重置后自动继续」。

use super::*;

#[gpui_kit::test]
async fn 额度用完停下_在对话里打开重置后继续_就接着说(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    // SAFETY: 同 `Ui::new`。重置后马上继续，不多等
    unsafe { std::env::set_var("FR_KUAID_TASK_RESUME", "0") };
    let repo = changed_repo(&ui, "go-on");
    let (command, config) = fake_claude(&ui);
    // 早就重置过了
    let usage = serde_json::json!({"rate_limits": {"limits": [
        {"group": "session", "percent": 100, "resets_at": "2026-01-01T00:00:00Z"}]}});
    std::fs::write(config.join("usage.json"), usage.to_string()).unwrap();
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;
    unsafe { std::env::remove_var("FR_KUAID_TASK_RESUME") };

    // 主机上关了：停下以后开关是关着的，不动
    ui.kuai(&["quota", "auto-continue", "off"]);
    let cwd = repo.to_string_lossy().into_owned();
    let open = serde_json::json!({
        "agent": "claude",
        "command": command,
        "key": fr_core::task::term_key(&cwd, 1),
        "cwd": cwd,
        "text": "full",
    });
    ui.kuai(&["api", "chat.open", &open.to_string()]);
    let (id, _) = first_terminal(&ui, handle, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    cx.wait_for(handle, WAIT, settled("chat-go-on")).await;
    cx.executor().timer(Duration::from_secs(3)).await;
    assert!(!fake_recorded(&config, "继续"));

    in_window(cx, handle, |window, cx| window.click("chat-go-on", cx));
    wait(cx, "替人说了继续", |_| fake_recorded(&config, "继续")).await;
    // 接着说了，那一行没有开关了
    cx.wait_for(handle, WAIT, |window, _| !shown(window, "chat-go-on"))
        .await;
    ui.kuai(&["session", "close", &id, "-y"]);
    ui.finish(cx);
}
