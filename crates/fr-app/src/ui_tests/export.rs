//! 会话菜单里的「导出对话…」：选存到哪、写出来的文件。

use super::*;

#[gpui_kit::test]
async fn 右键会话导出对话_取消了还能再导出_存成_markdown(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "export");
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
        "text": "kuai-export-test",
    });
    ui.kuai(&["api", "chat.open", &open.to_string()]);
    let (id, _) = first_terminal(&ui, handle, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    // 回答进了记录、kuaid 认出它连着对话，再导出
    wait(cx, "假 Claude Code 回答", |_| {
        fake_recorded(&config, "收到：kuai-export-test")
    })
    .await;
    let mut seen = String::new();
    for _ in 0..150 {
        seen = ui.kuai(&["api", "talk.inspect", "{}"]);
        if seen.contains("\"bound\": \"bound\"") {
            break;
        }
        cx.executor().timer(Duration::from_millis(100)).await;
    }
    assert!(seen.contains("\"bound\": \"bound\""), "{seen}");
    cx.wait_for(handle, WAIT, |window, _| shown(window, "hub-talk"))
        .await;

    cx.wait_for(handle, WAIT, |window, _| {
        side_row(window, "hub-term").is_some()
    })
    .await;
    let row = in_window(cx, handle, |window, _| side_row(window, "hub-term")).unwrap();
    in_window(cx, handle, |window, cx| {
        window.right_click(("hub-term", row), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "menu-rename"))
        .await;
    in_window(cx, handle, |window, cx| {
        click_label(window, "导出对话…", cx)
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "export-chat-ok"))
        .await;

    // 第一次在保存框里取消：对话框还在，按钮能再点。第二次存下来
    let file = ui.dir.join("out.md");
    for picked in [None, Some(file.clone())] {
        cx.wait_for(handle, WAIT, |window, _| ready(window, "export-chat-ok"))
            .await;
        in_window(cx, handle, |window, cx| window.click("export-chat-ok", cx));
        let asked = cx.clone();
        wait(cx, "问存到哪", move |_| asked.did_prompt_for_new_path()).await;
        cx.simulate_new_path_selection(|_| picked);
    }
    cx.wait_for(handle, WAIT, |window, _| !shown(window, "export-chat-ok"))
        .await;
    let saved = read(&file);
    assert!(
        saved.contains("kuai-export-test") && saved.contains("收到：kuai-export-test"),
        "{saved}"
    );
    ui.kuai(&["session", "close", &id, "-y"]);
    ui.finish(cx);
}
