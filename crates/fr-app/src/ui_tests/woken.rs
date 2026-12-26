//! 会话从休眠恢复：连上对话之前接着显示原来那份对话，不先露出终端、空白的页面。

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;

use super::*;
use crate::testkit::{dump, settled, until};

#[gpui_kit::test]
async fn 休眠的会话点继续_到连上对话为止一直看得到对话(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "woken");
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
        "text": "kuai-woken-test",
    });
    ui.kuai(&["api", "chat.open", &open.to_string()]);
    let (id, _) = first_terminal(&ui, handle, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    wait(cx, "假 Claude Code 回答", |_| {
        fake_recorded(&config, "收到：kuai-woken-test")
    })
    .await;
    let said = |window: &gpui_kit::Window| dump(window).contains("chat-said");
    until(cx, handle, "对话页", |window, _| {
        shown(window, "chat-mode") && said(window)
    })
    .await;

    wait(cx, "答完了", |_| {
        let seen = ui.kuai(&["session", "show", &id, "--json"]);
        let seen: serde_json::Value = serde_json::from_str(&seen).unwrap();
        seen["talk"]["status"] == "idle"
    })
    .await;
    ui.kuai(&["session", "sleep", &id]);
    until(cx, handle, "休眠，盖着对话", |window, cx| {
        said(window) && ws.read(cx).shown_covers(cx) == [true]
    })
    .await;
    // 右下角的提示让到横幅上面，不盖住「继续」
    in_window(cx, handle, |window, cx| {
        let note = Notification::info("kuai-woken-note").autohide(false);
        window.push_notification(note, cx);
    });
    until(cx, handle, "提示画好了", settled("notification")).await;
    until(cx, handle, "「继续」", settled("asleep-continue")).await;
    in_window(cx, handle, |window, _| {
        let (note, button) = (window.find("notification"), window.find("asleep-continue"));
        let (note, button) = (note.bounds(), button.bounds());
        assert!(!note.intersects(&button), "{note:?} 盖住 {button:?}");
    });
    in_window(cx, handle, |window, cx| window.click("asleep-continue", cx));
    let mut frames = 0;
    loop {
        let (talking, back) = in_window(cx, handle, |window, _| {
            (said(window), shown(window, "chat-mode"))
        });
        assert!(talking, "第 {frames} 次看，对话没了");
        if back {
            break;
        }
        frames += 1;
        assert!(frames < 1500, "没连上对话");
        cx.executor().timer(Duration::from_millis(20)).await;
    }
    ui.finish(cx);
}
