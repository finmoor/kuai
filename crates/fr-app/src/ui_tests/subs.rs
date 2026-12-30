//! 派出去的子任务：列在输入框上面，点进去看它自己的那个对话，边做边更新。

use fr_core::session_state::TermState;
use fr_term::term_board::{BoardHandle, TermId};
use gpui_kit::SharedString;

use super::*;
use crate::testkit::until;

/// 列着的头一个子任务
const SUB: (&str, usize) = ("chat-sub", 0);

#[gpui_kit::test]
async fn 子任务列在输入框上面_点进去看它的对话_它和后台命令在跑算在干活(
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
    // 主对话早就答完了，左栏这一行照样是在干活（筷子），子任务做完才变
    let row = |cx: &gpui_kit::App| {
        let id = TermId {
            machine: LOCAL.to_string(),
            term: id.clone(),
        };
        let row = cx.global::<BoardHandle>().0.read(cx).row(&id).unwrap();
        let idle =
            (row.talk.as_ref()).is_some_and(|talk| talk.status == fr_core::agent::Status::Idle);
        (idle, row.state == TermState::Running)
    };
    wait(cx, "主对话答完了，还算在干活", |cx| {
        row(cx) == (true, true)
    })
    .await;
    say("kuaihelper-2", "end_turn");
    cx.wait_for(handle, WAIT, |window, _| !shown(window, SUB))
        .await;
    wait(cx, "子任务做完了，不算在干活了", |cx| {
        row(cx) == (true, false)
    })
    .await;

    // 放到后台的命令还在跑：一样，跑完才变
    let record = main_record(&config);
    let write = |line: serde_json::Value| {
        use std::io::Write as _;
        let mut file = (std::fs::OpenOptions::new().append(true))
            .open(&record)
            .unwrap();
        writeln!(file, "{line}").unwrap();
    };
    let now = || chrono::Utc::now().to_rfc3339();
    write(
        serde_json::json!({"type": "user", "uuid": "job-1", "parentUuid": null,
        "timestamp": now(), "toolUseResult": {"backgroundTaskId": "b1"},
        "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t1",
            "content": "running in background"}]}}),
    );
    wait(cx, "后台命令在跑，算在干活", |cx| {
        row(cx) == (true, true)
    })
    .await;
    write(
        serde_json::json!({"type": "attachment", "uuid": "job-2", "parentUuid": "job-1",
        "timestamp": now(), "attachment": {"type": "task_status", "taskId": "b1",
            "status": "completed"}}),
    );
    wait(cx, "跑完了，不算在干活了", |cx| {
        row(cx) == (true, false)
    })
    .await;
    ui.kuai(&["session", "close", &id, "-y"]);
    ui.finish(cx);
}

/// 子任务的对话里有输入框：发的话到了它那里，停的是它；两边没发出去的字各留各的。
#[gpui_kit::test]
async fn 子任务的对话里能发话_能停下它(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "subs-say");
    let (command, config) = fake_claude(&ui);
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    // 测试的窗口不在前台：主对话说完时右下角会提示有新回复，盖住发送按钮
    settings.notify_terminal_stopped = false;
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
    // 主对话说完了，子任务还在跑
    wait(cx, "主对话说完了", |_| {
        fake_recorded(&config, "收到：spawn kuaihelper")
    })
    .await;
    drafts::write(handle, "输入消息", "给主对话的", cx);

    // 点进去：没有模型、模式；它在干活，框里没字，按钮是停止
    in_window(cx, handle, |window, cx| window.click(SUB, cx));
    until(cx, handle, "能停下它", |window, _| {
        shown(window, "chat-side-name") && shown(window, "chat-stop")
    })
    .await;
    assert!(in_window(cx, handle, |window, _| {
        !shown(window, "chat-model") && !shown(window, "chat-mode")
    }));
    let hint = "给子任务发消息";
    drafts::write(handle, hint, "看看 b.txt", cx);
    in_window(cx, handle, |window, cx| window.press("enter", cx));
    let record = side_record(&config, "kuaihelper");
    let said = |what: &str| {
        let text = std::fs::read_to_string(&record).unwrap_or_default();
        text.contains(what)
    };
    until(cx, handle, "话到了它那里", |_, _| said("看看 b.txt")).await;
    assert!(!fake_recorded(&config, "收到：看看 b.txt"));
    // 命令是对主对话的：不交，放回来
    drafts::write(handle, hint, "/clear", cx);
    in_window(cx, handle, |window, cx| window.press("enter", cx));
    until(cx, handle, "命令放回来了", |window, cx| {
        shown(window, "chat-notice-close") && ws.read(cx).typed(cx) == "/clear"
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.press("ctrl-a", cx);
        window.press("backspace", cx);
    });

    // 没写完就返回：两边各留各的
    drafts::write(handle, hint, "还没写完", cx);
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    until(cx, handle, "回到主对话", |window, cx| {
        !shown(window, "chat-side-name") && ws.read(cx).typed(cx) == "给主对话的"
    })
    .await;
    let kept = drafts::on_disk(&ui, cx);
    let kept = &kept["sessions"][LOCAL];
    assert_eq!(
        kept[format!("{id}/kuaihelper")]["text"],
        "还没写完",
        "{kept}"
    );
    in_window(cx, handle, |window, cx| window.click(SUB, cx));
    until(cx, handle, "没写完的还在", |window, cx| {
        shown(window, "chat-send") && ws.read(cx).typed(cx) == "还没写完"
    })
    .await;
    // 派它的那句、刚说给它的都在
    let text = std::fs::read_to_string(&record).unwrap_or_default();
    let line = text.lines().find(|line| line.contains("看看 b.txt"));
    let line: serde_json::Value = serde_json::from_str(line.unwrap()).unwrap();
    let mine = SharedString::from(format!("chat-said-{}", line["uuid"].as_str().unwrap()));
    until(cx, handle, "两句都在", |window, _| {
        shown(window, "chat-said-kuaihelper-0") && shown(window, mine.clone())
    })
    .await;

    // 主对话的终端换回来了：主对话的话还是给主对话的
    let reply = ui.kuai(&["session", "send", &id, "给主对话说一句", "--wait"]);
    assert!(reply.contains("收到：给主对话说一句"), "{reply}");
    assert!(!said("给主对话说一句"));

    // 光标自己进了输入框
    in_window(cx, handle, |window, cx| window.input("了", cx));
    until(cx, handle, "接着打", |_, cx| {
        ws.read(cx).typed(cx) == "还没写完了"
    })
    .await;
    // 清空了才能停；停下以后不再列，只看
    in_window(cx, handle, |window, cx| {
        window.press("ctrl-a", cx);
        window.press("backspace", cx);
    });
    until(cx, handle, "能停下它", |window, _| {
        shown(window, "chat-stop")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("chat-stop", cx);
    });
    until(cx, handle, "停下了，只能看", |window, _| {
        said("[Request interrupted") && !shown(window, "chat-stop") && !shown(window, "chat-send")
    })
    .await;
    // 没发的字不跟着输入框消失：留着给人看、复制，回车也不发
    in_window(cx, handle, |window, cx| {
        let sub = TermId {
            machine: LOCAL.to_string(),
            term: format!("{id}/kuaihelper"),
        };
        fr_chat::chat::append(&sub, "来不及发的", window, cx)
    });
    until(cx, handle, "字还看得到", |window, cx| {
        shown(window, "chat-send") && ws.read(cx).typed(cx) == "来不及发的"
    })
    .await;
    in_window(cx, handle, |window, cx| window.press("enter", cx));
    assert_eq!(
        in_window(cx, handle, |_, cx| ws.read(cx).typed(cx)),
        "来不及发的"
    );
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    until(cx, handle, "不再列", |window, cx| {
        !shown(window, SUB) && ws.read(cx).typed(cx) == "给主对话的"
    })
    .await;
    ui.kuai(&["session", "close", &id, "-y"]);
    ui.finish(cx);
}

/// 假 Claude Code 主对话的记录文件。
fn main_record(config: &Path) -> PathBuf {
    let projects = std::fs::read_dir(config.join("projects")).unwrap();
    (projects.flatten())
        .filter_map(|project| std::fs::read_dir(project.path()).ok())
        .flat_map(|files| files.flatten())
        .map(|file| file.path())
        .find(|file| file.extension().is_some_and(|ext| ext == "jsonl"))
        .unwrap()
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
