//! 旁问（`/btw`）：答案在输入框上方的卡片里，不进对话。

use fr_core::agent::Status;
use fr_core::session_state::TermState;
use fr_term::term_board::{BoardHandle, TermId};

use super::*;

#[gpui_kit::test]
async fn btw_的答案在卡片里_能翻_能追问_能交给子任务_发话时收起(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "aside");
    let (command, config) = fake_claude(&ui);
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    settings.notify_terminal_stopped = false;
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;
    let cwd = repo.to_string_lossy().into_owned();
    let open = serde_json::json!({
        "agent": "claude",
        "command": command,
        "key": fr_core::task::term_key(&cwd, 1),
        "cwd": cwd,
        "text": "slow 慢慢来",
    });
    ui.kuai(&["api", "chat.open", &open.to_string()]);
    let (id, _) = first_terminal(&ui, handle, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).chat_shown(cx))
        .await;
    let state = |cx: &gpui_kit::App| {
        let id = TermId {
            machine: LOCAL.to_string(),
            term: id.clone(),
        };
        let row = cx.global::<BoardHandle>().0.read(cx).row(&id)?;
        let talk = row.talk.as_ref().map(|talk| talk.status);
        Some((talk?, row.state))
    };
    let working = Some((Status::Running, TermState::Running));
    wait(cx, "在干活", |cx| state(cx) == working).await;

    // 干活时问：不打断，不算在等人
    let ask = |text: &'static str, cx: &mut TestAppContext| {
        drafts::write(handle, "输入消息", text, cx);
        in_window(cx, handle, |window, cx| window.press("enter", cx));
    };
    // 命令菜单开着：第一下回车选中它，第二下才发
    let reopen = |cx: &mut TestAppContext| {
        ask("/btw", cx);
        cx.run_until_parked();
        in_window(cx, handle, |window, cx| window.press("enter", cx));
    };
    ask("/btw 第一个", cx);
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "chat-aside-answer-b1")
    })
    .await;
    wait(cx, "还在干活", |cx| state(cx) == working).await;
    in_window(cx, handle, |window, _| {
        assert!(!shown(window, "chat-aside-prev"), "只有一条不用翻");
    });

    // 「追问」往输入框里填好，再问一条；翻回前一条，它没有「交给子任务」
    in_window(cx, handle, |window, cx| window.click("chat-aside-more", cx));
    in_window(cx, handle, |window, cx| {
        window.input("第二个", cx);
        window.press("enter", cx);
    });
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "chat-aside-answer-b2") && shown(window, "chat-aside-fork")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("chat-aside-prev", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "chat-aside-answer-b1") && !shown(window, "chat-aside-fork")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("chat-aside-next", cx));
    cx.wait_for(handle, WAIT, |window, _| shown(window, "chat-aside-fork"))
        .await;
    in_window(cx, handle, |window, cx| window.click("chat-aside-fork", cx));
    wait(cx, "交给了子任务", |_| {
        std::fs::read_to_string(config.join("acts.log"))
            .is_ok_and(|text| text.contains("fork: 第二个"))
    })
    .await;
    cx.wait_for(handle, WAIT, |window, _| !shown(window, "chat-aside"))
        .await;

    // 只写 `/btw` 重新打开；主对话要确认时收成一行，点开看得到
    reopen(cx);
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "chat-aside-answer-b2")
    })
    .await;
    ui.kuai(&["session", "cancel", &id]);
    wait(cx, "停下了", |cx| {
        state(cx).is_some_and(|(talk, _)| talk == Status::Idle)
    })
    .await;
    assert!(!fake_recorded(&config, "/btw"), "不进对话");
    ask("普通的一句", cx);
    cx.wait_for(handle, WAIT, |window, _| !shown(window, "chat-aside"))
        .await;
    wait(cx, "交到了", |_| {
        fake_recorded(&config, "收到：普通的一句")
    })
    .await;
    reopen(cx);
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "chat-aside-answer-b2")
    })
    .await;
    ui.kuai(&["session", "send", &id, "run: echo hi", "--enter"]);
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "chat-aside-head") && !shown(window, "chat-aside-answer-b2")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("chat-aside-head", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "chat-aside-answer-b2")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("chat-aside-close", cx)
    });
    cx.wait_for(handle, WAIT, |window, _| !shown(window, "chat-aside"))
        .await;
    ui.kuai(&["session", "close", &id, "-y"]);
    ui.finish(cx);
}
