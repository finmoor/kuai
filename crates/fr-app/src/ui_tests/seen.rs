//! 会话看没看过由主机记：别处看过的，这边不再算有新回复；这边看过的，主机记下。

use fr_core::protocol::TermInfo;
use fr_term::term_board::{BoardHandle, TermId};

use super::*;

/// 本机上的会话 `id` 有没有新回复。列表里还没有它、还没答完时也是 false。
fn unread(cx: &gpui_kit::App, id: &str) -> bool {
    let id = TermId {
        machine: LOCAL.to_string(),
        term: id.to_string(),
    };
    let board = cx.global::<BoardHandle>().0.read(cx);
    board.row(&id).is_some_and(|row| row.unread())
}

/// 主机记着会话 `id` 最近一次答完以后有人看过。
fn host_seen(ui: &Ui, id: &str) -> bool {
    let list = ui.kuai(&["session", "list", "--json"]);
    let list: serde_json::Value = serde_json::from_str(&list).unwrap();
    let item = (list["items"].as_array().into_iter().flatten())
        .find(|item| item["term"] == id)
        .unwrap_or_else(|| panic!("主机上没有 {id}：{list}"));
    let info: TermInfo = serde_json::from_value(item.clone()).unwrap();
    info.seen()
}

#[gpui_kit::test]
async fn 别处看过的会话这边不再提示_这边看过的主机记下(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "seen");
    let (command, _) = fake_claude(&ui);
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;

    // 两个会话各答完一句，窗口在 Git 页，都没看
    let cwd = repo.to_string_lossy().into_owned();
    let mut ids = Vec::new();
    for number in 1..=2 {
        let open = serde_json::json!({
            "agent": "claude",
            "command": command,
            "key": fr_core::task::term_key(&cwd, number),
            "cwd": cwd,
            "text": format!("kuai-seen-{number}"),
        });
        let opened = ui.kuai(&["api", "chat.open", &open.to_string()]);
        let opened: serde_json::Value = serde_json::from_str(&opened).unwrap();
        ids.push(opened["id"].as_str().unwrap().to_string());
    }
    let [there, here] = &ids[..] else {
        unreachable!()
    };
    wait(cx, "两个会话都有新回复", |cx| {
        unread(cx, there) && unread(cx, here)
    })
    .await;
    assert!(!host_seen(&ui, there) && !host_seen(&ui, here));

    // 在别的电脑上看了一个：这边只去掉这一个。电脑忙得心跳超时的那一会儿两个都是「状态未知」，不算
    let seen = serde_json::json!({"ids": [there]});
    ui.kuai(&["api", "session.seen", &seen.to_string()]);
    wait(cx, "只去掉别处看过的", |cx| {
        !unread(cx, there) && unread(cx, here)
    })
    .await;

    // 在这边选中另一个，再回到 Git 页：主机记下
    in_window(cx, handle, |window, cx| {
        window.activate_window();
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| term_rows(window).len() == 2)
        .await;
    for row in in_window(cx, handle, |window, _| term_rows(window)) {
        in_window(cx, handle, |window, cx| window.click(("hub-term", row), cx));
        cx.run_until_parked();
        if cx.read(|cx| ws.read(cx).shown_term_id(cx)).as_deref() == Some(here) {
            break;
        }
    }
    assert_eq!(
        cx.read(|cx| ws.read(cx).shown_term_id(cx)).as_deref(),
        Some(here.as_str())
    );
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.show_side(false, window, cx))
    });
    wait(cx, "这边看过的去掉", |cx| !unread(cx, here)).await;
    wait(cx, "主机记下", |_| host_seen(&ui, here)).await;

    for id in &ids {
        ui.kuai(&["session", "close", id, "-y"]);
    }
    ui.finish(cx);
}
