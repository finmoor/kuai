//! 左栏每一行、对话每轮最下面写几点做完的。

use fr_ui::settings::SessionShow;
use gpui_kit::Window;

use super::mcp::label;
use super::*;
use crate::testkit::until;

/// 名字以 `tail` 结尾、编号以 `head` 开头的那个。
fn ends(window: &Window, head: &str, tail: &str) -> bool {
    window.elements().iter().any(|one| {
        one.visible()
            && (one.path().last()).is_some_and(|id| id.to_string().starts_with(head))
            && one.label().is_some_and(|own| own.ends_with(tail))
    })
}

#[gpui_kit::test]
async fn 左栏写做完的时间_没看过的带蓝点_对话每轮最下面写几点完成(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "times");
    let (command, _) = fake_claude(&ui);
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    settings.session_show = SessionShow::Chat;
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;
    let cwd = repo.to_string_lossy().into_owned();
    let open = serde_json::json!({
        "agent": "claude",
        "command": command,
        "key": fr_core::task::term_key(&cwd, 1),
        "cwd": cwd,
        "text": "kuai-times",
    });
    ui.kuai(&["api", "chat.open", &open.to_string()]);

    // 窗口在 Git 页没看过：那一行写着几点做完的，带蓝点
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    until(cx, handle, "左栏写着时间和蓝点", |window, _| {
        let time = label(window, "row-time");
        time.len() == 5 && time.contains(':') && shown(window, "fresh")
    })
    .await;

    let row = in_window(cx, handle, |window, _| term_rows(window)[0]);
    in_window(cx, handle, |window, cx| window.click(("hub-term", row), cx));
    until(
        cx,
        handle,
        "这一轮最下面写着几点完成、能复制",
        |window, _| {
            ends(window, "chat-end-", " 完成")
                && (window.elements().iter()).any(|one| {
                    (one.path().last()).is_some_and(|id| id.to_string().starts_with("chat-copy-"))
                })
        },
    )
    .await;
    let id = in_window(cx, handle, |_, cx| ws.read(cx).shown_term_id(cx));
    if let Some(id) = id {
        ui.kuai(&["session", "close", &id, "-y"]);
    }
    ui.finish(cx);
}
