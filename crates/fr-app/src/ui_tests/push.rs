//! 排着队的话：点「立即发送」马上交给程序，不等手上的干完。

use super::*;

#[gpui_kit::test]
async fn 干活时排着的话_点立即发送马上轮到它(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "push");
    let (command, config) = fake_claude(&ui);
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;

    // 第一句要干很久
    let cwd = repo.to_string_lossy().into_owned();
    let open = serde_json::json!({
        "agent": "claude",
        "command": command,
        "key": fr_core::task::term_key(&cwd, 1),
        "cwd": cwd,
        "text": "kuai-push-slow",
    });
    ui.kuai(&["api", "chat.open", &open.to_string()]);
    let (id, _) = first_terminal(&ui, handle, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).chat_shown(cx))
        .await;
    wait(cx, "假 Claude Code 收到第一句", |_| {
        fake_recorded(&config, "kuai-push-slow")
    })
    .await;

    // 排着两句：只在最后一句下面有「立即发送」
    for text in ["kuai-push-one", "kuai-push-two"] {
        let ask = serde_json::json!({"id": id, "text": text, "images": []});
        ui.kuai(&["api", "chat.send", &ask.to_string()]);
    }
    cx.wait_for(handle, WAIT, |window, _| shown(window, "chat-push"))
        .await;
    assert!(!fake_recorded(&config, "kuai-push-two"));
    in_window(cx, handle, |window, cx| window.click("chat-push", cx));
    wait(cx, "两句都轮到了", |_| {
        fake_recorded(&config, "kuai-push-one") && fake_recorded(&config, "kuai-push-two")
    })
    .await;
    cx.wait_for(handle, WAIT, |window, _| !shown(window, "chat-push"))
        .await;
    // 不是等第一句干完才轮到的
    assert!(!fake_recorded(&config, "收到：kuai-push-slow"));
    ui.kuai(&["session", "close", &id, "-y"]);
    ui.finish(cx);
}
