//! 换走再换回来的会话：先画上次看到的，不是空白。

use super::*;
use crate::testkit::{dump, until};

#[gpui_kit::test]
async fn 换回看过的会话_一开始就有内容(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "recent");
    let (command, config) = fake_claude(&ui);
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;
    let cwd = repo.to_string_lossy().into_owned();
    let open = |number: u32| {
        let ask = serde_json::json!({
            "agent": "claude",
            "command": command,
            "key": fr_core::task::term_key(&cwd, number),
            "cwd": cwd,
            "text": format!("kuai-recent-{number}"),
        });
        let opened = ui.kuai(&["api", "chat.open", &ask.to_string()]);
        let opened: serde_json::Value = serde_json::from_str(&opened).unwrap();
        opened["id"].as_str().unwrap().to_string()
    };
    let ids = [open(1), open(2)];
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    wait(cx, "都答了", |_| {
        (1..3).all(|at| fake_recorded(&config, &format!("收到：kuai-recent-{at}")))
    })
    .await;
    until(cx, handle, "两行", |window, _| {
        term_rows(window).len() == 2
    })
    .await;
    let said = |window: &gpui_kit::Window| dump(window).contains("chat-said");
    let on = |ws: &Workspace, cx: &gpui_kit::App| {
        (ws.shown_term_id(cx)).and_then(|id| ids.iter().position(|own| *own == id))
    };
    // 点另一行，等它有内容
    let mut seen = Vec::new();
    for round in 0..3 {
        let at = in_window(cx, handle, |window, cx| {
            let now = on(ws.read(cx), cx);
            for row in term_rows(window) {
                window.click(("hub-term", row), cx);
                if on(ws.read(cx), cx) != now {
                    break;
                }
            }
            on(ws.read(cx), cx)
        });
        let mut looks = 0;
        loop {
            let (shown, talking) = in_window(cx, handle, |window, cx| {
                let shown = on(ws.read(cx), cx) == at && ws.read(cx).chat_shown(cx);
                (shown, said(window))
            });
            if shown && seen.contains(&at) {
                assert!(talking, "第 {round} 次换过去，开头是空白");
            }
            looks += 1;
            if shown && talking && looks > 5 {
                break;
            }
            assert!(looks < 1500, "没读到对话");
            cx.executor().timer(Duration::from_millis(20)).await;
        }
        seen.push(at);
    }
    assert!(seen[2] == seen[0] || seen[2] == seen[1], "{seen:?}");
    ui.finish(cx);
}
