//! 没发出去的字：看着休眠的会话、发着的时候关窗口、写着新建会话页时别的会话开好了、窗口换了主机，都不丢。

use fr_term::term_board::TermId;

use super::*;
use crate::testkit::until;

fn settings() -> Settings {
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    settings
}

fn local(term: &str) -> TermId {
    TermId {
        machine: LOCAL.to_string(),
        term: term.to_string(),
    }
}

/// 存在盘上的草稿。
pub(super) fn on_disk(ui: &Ui, cx: &mut TestAppContext) -> serde_json::Value {
    cx.update(fr_chat::chat::kept::flush);
    std::fs::read(ui.dir.join("settings.drafts.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// 点进提示文字以 `hint` 开头的输入框（窗口不在前台时光标不会自己进去），打字。
pub(super) fn write(
    handle: AnyWindowHandle,
    hint: &'static str,
    text: &'static str,
    cx: &mut TestAppContext,
) {
    in_window(cx, handle, move |window, cx| {
        let all = window.elements();
        let input = (all.iter()).find(|one| one.label().is_some_and(|own| own.starts_with(hint)));
        let at = input.expect("输入框").bounds().center();
        crate::testkit::press(window, at, gpui_kit::MouseButton::Left, cx);
        window.input(text, cx);
    });
}

#[gpui_kit::test]
async fn 休眠的会话只看不写_它没发的字留着(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "slept-draft");
    seed_asleep(&ui, &repo, &[1, 2]);
    let (handle, ws) = open_changes(&ui, settings(), &repo, cx).await;
    in_window(cx, handle, |window, cx| {
        fr_chat::chat::append(&local("t1"), "没发的", window, cx);
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    until(cx, handle, "两行", |window, _| {
        term_rows(window).len() == 2
    })
    .await;
    // 每一行都看一遍，盖上存着的对话再走
    for at in [0usize, 1, 0, 1] {
        in_window(cx, handle, |window, cx| {
            let row = term_rows(window)[at];
            window.click(("hub-term", row), cx)
        });
        cx.executor().timer(Duration::from_millis(100)).await;
        until(cx, handle, "盖上了", |_, cx| {
            ws.read(cx).shown_covers(cx) == [true]
        })
        .await;
    }
    // 接一段：接在原来那段后面
    in_window(cx, handle, |window, cx| {
        fr_chat::chat::append(&local("t1"), "又一段", window, cx)
    });
    let kept = on_disk(&ui, cx);
    assert_eq!(
        kept["sessions"][LOCAL]["t1"]["text"], "没发的\n\n又一段",
        "{kept}"
    );
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 发着的时候关了窗口_没发成的放回来_还能再发(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "send-close");
    let (command, config) = fake_claude(&ui);
    // 上次留下的草稿带着一张后来删了的图：发不成
    let gone = ui.dir.join("gone.png");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let kept = serde_json::json!({
        "sessions": {LOCAL: {"t1": {"text": "kuai-close", "files": [gone], "at": now}}}
    });
    std::fs::write(ui.dir.join("settings.drafts.json"), kept.to_string()).unwrap();
    let (handle, ws) = open_changes(&ui, settings(), &repo, cx).await;
    let id = starts::open(&ui, handle, &ws, &repo, &command, cx).await;
    assert_eq!(id, "t1");
    wait(cx, "起来了", |_| {
        fake_recorded(&config, "收到：kuai-start-test")
    })
    .await;
    assert_eq!(cx.read(|cx| ws.read(cx).typed(cx)), "kuai-close");

    // 按下发送，窗口马上关
    write(handle, "输入消息", "吗", cx);
    in_window(cx, handle, |window, cx| window.press("enter", cx));
    in_window(cx, handle, |window, cx| {
        assert_eq!(ws.read(cx).typed(cx), "");
        window.remove_window()
    });
    cx.executor().timer(Duration::from_millis(500)).await;
    let (handle, ws) = ui.window(cx);
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    until(cx, handle, "字放回来了", |_, cx| {
        ws.read(cx).chat_shown(cx) && ws.read(cx).typed(cx) == "kuai-close吗"
    })
    .await;
    // 去掉那张图：发得出去，不是一直「正在发送」
    in_window(cx, handle, |window, cx| {
        window.click(("chat-draft", 0usize), cx)
    });
    write(handle, "输入消息", "？", cx);
    in_window(cx, handle, |window, cx| window.press("enter", cx));
    wait(cx, "再发一次", |_| {
        fake_recorded(&config, "收到：kuai-close吗？")
    })
    .await;
    ui.finish(cx);
}

/// 开好窗口，新建会话页选的是只开终端、开在仓库里。
async fn ready_to_write(
    ui: &mut Ui,
    name: &str,
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, Entity<Workspace>) {
    ready_to_open(ui, name, Default::default(), cx).await
}

/// 同上，AI 会话照 `show` 显示。
pub(super) async fn ready_to_open(
    ui: &mut Ui,
    name: &str,
    show: fr_ui::settings::SessionShow,
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, Entity<Workspace>) {
    ui.isolate_shell();
    let repo = changed_repo(ui, name);
    let (command, config) = fake_claude(ui);
    let config = config.to_string_lossy();
    let added = ui.kuai(&[
        "preset",
        "add",
        "--name",
        "fake",
        "--program",
        "claude",
        "--home",
        &config,
        "--command",
        &command,
        "--json",
    ]);
    let added: serde_json::Value = serde_json::from_str(&added).unwrap();
    let mut settings = settings();
    settings.session_show = show;
    let mut view = HostView::default();
    view.form.preset = Some(added["id"].as_str().unwrap().to_string());
    view.form.terminal = true;
    settings.host_views.insert(LOCAL.to_string(), view);
    let (handle, ws) = open_changes(ui, settings, &repo, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.terminal_in_active(window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "overview-new-repo"))
        .await;
    // 新建会话页打开时照列着的预设选
    wait(cx, "预设读到了", |cx| {
        (fr_ui::presets::all(LOCAL, cx).iter()).any(|one| one.name == "fake")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("overview-new-repo", cx)
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "new-begin"))
        .await;
    (handle, ws)
}

#[gpui_kit::test]
async fn 新建会话页写了一半_会话开好了不换走_去看别的再回来接着写(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    let (handle, ws) = ready_to_write(&mut ui, "half", cx).await;
    let writing = |text: &'static str| {
        let ws = ws.clone();
        move |window: &mut gpui_kit::Window, cx: &mut gpui_kit::App| {
            shown(window, "new-begin") && ws.read(cx).typed(cx) == text
        }
    };
    // 开着一个的工夫又点「新建」写起来
    in_window(cx, handle, |window, cx| {
        window.click("new-begin", cx);
    });
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.pick_new_terminal(window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "new-begin"))
        .await;
    write(handle, "首条消息", "写着的", cx);
    let (first, _) = first_terminal(&ui, handle, cx).await;
    until(
        cx,
        handle,
        "左栏多一行，页面没换走",
        |window, cx| term_rows(window).len() == 1 && writing("写着的")(window, cx),
    )
    .await;

    // 点开那个会话，再回来
    in_window(cx, handle, |window, cx| {
        let row = term_rows(window)[0];
        window.click(("hub-term", row), cx)
    });
    until(cx, handle, "换成了会话", |window, cx| {
        !shown(window, "new-begin")
            && ws.read(cx).shown_term_id(cx).as_deref() == Some(first.as_str())
    })
    .await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.pick_new_terminal(window, cx))
    });
    until(cx, handle, "字还在", writing("写着的")).await;
    assert_eq!(on_disk(&ui, cx)["fresh"][LOCAL]["text"], "写着的");

    // 关了窗口再开（测试手里的也放掉，页面才真的没了）
    drop(ws);
    in_window(cx, handle, |window, _| window.remove_window());
    let (handle, ws) = ui.window(cx);
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.pick_new_terminal(window, cx))
    });
    until(cx, handle, "新窗口里接着写", |window, cx| {
        shown(window, "new-begin") && ws.read(cx).typed(cx) == "写着的"
    })
    .await;
    // 真的开始了：再点「新建」是空的
    in_window(cx, handle, |window, cx| window.click("new-begin", cx));
    until(cx, handle, "开出来了", |window, _| {
        term_rows(window).len() == 2 && !shown(window, "new-begin")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.pick_new_terminal(window, cx))
    });
    until(cx, handle, "空的", |window, cx| {
        shown(window, "new-begin") && ws.read(cx).typed(cx).is_empty()
    })
    .await;
    assert!(on_disk(&ui, cx)["fresh"][LOCAL].is_null());
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 开始以后换了主机_不拉回来_点前往字还在(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    let (handle, ws) = ready_to_write(&mut ui, "moved", cx).await;
    let other = ui.idle_host();
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).knows_host(&other, cx))
        .await;
    write(handle, "首条消息", "交给它的", cx);
    in_window(cx, handle, |window, cx| {
        window.click("new-begin", cx);
    });
    in_window(cx, handle, |window, cx| {
        let to = other.clone();
        ws.update(cx, |ws, cx| ws.set_host(to, window, cx));
    });
    until(cx, handle, "说没启动", |window, _| {
        shown(window, "new-session-go")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        assert_eq!(ws.read(cx).host_id(), other);
        assert!(!shown(window, "new-begin"));
    });
    cx.wait_for(handle, WAIT, settled("new-session-go")).await;
    in_window(cx, handle, |window, cx| window.click("new-session-go", cx));
    until(cx, handle, "回到写着的那一页", |window, cx| {
        let ws = ws.read(cx);
        ws.host_id() == LOCAL && shown(window, "new-begin") && ws.typed(cx) == "交给它的"
    })
    .await;
    ui.finish(cx);
}
