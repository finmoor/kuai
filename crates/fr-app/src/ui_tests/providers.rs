//! 插件的更新、对话页的「更换提供方」。

use super::mcp::label;
use super::*;
use crate::testkit::{click_top, cut, until};

/// 装上并启用另一份做 Claude Code 的插件（见 [`alt_plugin`]），返回它的来源目录。
fn enabled_alt(ui: &Ui) -> PathBuf {
    let source = alt_plugin(ui);
    ui.kuai(&["plugin", "add", &source.to_string_lossy(), "-y"]);
    ui.kuai(&["plugin", "enable", "claude-alt", "-y"]);
    source
}

#[gpui_kit::test]
async fn 对话页认不出界面_能更换提供方也能切换到终端(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "unseen");
    let (command, _) = fake_claude(&ui);
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;
    enabled_alt(&ui);

    let cwd = repo.to_string_lossy().into_owned();
    let mut args = vec!["session", "new", "--cwd", &cwd, "-q", "--"];
    args.extend(command.split(' '));
    ui.kuai(&args);
    let (id, _) = first_terminal(&ui, handle, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "hub-talk"))
        .await;
    in_window(cx, handle, |window, cx| window.click("hub-talk", cx));
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).chat_shown(cx))
        .await;
    assert!(!in_window(cx, handle, |window, _| shown(
        window,
        "chat-unseen-terminal"
    )));

    // 程序换了一屏谁也认不出的界面：过几秒顶上出一条。有第二家能做，给「更换提供方」
    in_window(cx, handle, |window, cx| {
        window.input("/blur", cx);
        window.press("enter", cx);
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, "chat-unseen-swap"))
        .await;

    // 这时发消息发不出去：报错旁边也给「更换提供方」
    in_window(cx, handle, |window, cx| {
        assert!(!shown(window, "chat-notice-swap"));
        window.input("hello", cx);
        window.press("enter", cx);
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, "chat-notice-swap"))
        .await;

    // 到「AI 程序」页，点开了这一家、标着「画面和操作」
    in_window(cx, handle, |window, cx| {
        window.click("chat-notice-swap", cx)
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "group-pointed"))
        .await;

    // 回到会话，切换到终端
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, "chat-unseen-terminal")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("chat-unseen-terminal", cx)
    });
    cx.wait_for(handle, WAIT, |_, cx| !ws.read(cx).chat_shown(cx))
        .await;
    ui.kuai(&["session", "close", &id, "-y"]);
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 来源改了_检查更新后出有新版本_更新后接着用(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    let source = enabled_alt(&ui);
    let row = plugin_row(&ui, "claude-alt");
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| {
            ws.open_host_section(crate::manager::Section::Plugins, window, cx)
        })
    });
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, ("plugin-more", row))
    })
    .await;
    // 没有新版本的，「更新」在菜单里；只有这一台主机：没有「复制到…」
    in_window(cx, handle, |window, cx| {
        assert!(!shown(window, ("plugin-update", row)));
        window.click(("plugin-more", row), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "plugin-menu-update")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        assert!(!shown(window, "plugin-menu-copy"));
        window.press("escape", cx)
    });

    // 来源里出了新版本
    let manifest = source.join("plugin.toml");
    let text = read(&manifest);
    let line = (text.lines().find(|line| line.starts_with("version = "))).unwrap();
    std::fs::write(&manifest, text.replacen(line, "version = \"99.0.0\"", 1)).unwrap();
    in_window(cx, handle, |window, cx| window.click("plugins-check", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("plugin-newer", row))
    })
    .await;
    let version = |ui: &Ui| plugin_of(ui, "claude-alt").unwrap().version;
    assert_ne!(version(&ui), "99.0.0", "只是检查，没更新");

    in_window(cx, handle, |window, cx| {
        window.click(("plugin-update", row), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        plugin_on(window, row) == Some(true) && !shown(window, ("plugin-newer", row))
    })
    .await;
    assert_eq!(version(&ui), "99.0.0");
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 插件的设置_没填对说明是哪一项_存下后密码不回显(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    let source = alt_plugin(&ui);
    let manifest = source.join("plugin.toml");
    let fields =
        "\n[[setting]]\nid = \"token\"\nlabel = \"令牌\"\nkind = \"secret\"\nrequired = true\n";
    std::fs::write(&manifest, read(&manifest) + fields).unwrap();
    ui.kuai(&["plugin", "add", &source.to_string_lossy(), "-y"]);
    let row = plugin_row(&ui, "claude-alt");
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| {
            ws.open_host_section(crate::manager::Section::Plugins, window, cx)
        })
    });
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, ("plugin-settings", row))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("plugin-settings", row), cx)
    });
    cx.wait_for(handle, WAIT, settled("ok")).await;

    // 必填的空着：说明是哪一项，不关
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "plugin-settings-error")
    })
    .await;
    // 第一格已经选中，直接输入；正好断线：不关，写着原因
    in_window(cx, handle, |window, cx| {
        window.input("s3cret", cx);
        cut(&app, cx);
        window.click("ok", cx);
    });
    until(cx, handle, "写着没连着", |window, _| {
        (window.try_find("plugin-settings-error"))
            .is_some_and(|one| one.label().is_some_and(|label| *label == *"主机未连接"))
    })
    .await;
    // 填过的：点外面不关，Esc 先问
    in_window(cx, handle, |window, cx| {
        let at = gpui_kit::point(gpui_kit::px(5.), gpui_kit::px(400.));
        window.pointer_down(at, gpui_kit::MouseButton::Left, cx);
        window.pointer_up(at, gpui_kit::MouseButton::Left, cx);
    });
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    until(cx, handle, "问要不要放弃", |window, _| {
        window.find_all("ok").len() == 2
    })
    .await;
    in_window(cx, handle, |window, cx| click_top(window, "cancel", cx));
    until(cx, handle, "接着填", settled("ok")).await;
    ui.local_ready(&app, cx).await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    until(cx, handle, "存下了，框关了", |window, _| {
        !shown(window, "ok") && ready(window, ("plugin-settings", row))
    })
    .await;
    assert_eq!(plugin_of(&ui, "claude-alt").unwrap().set, ["token"]);
    let list = ui.kuai(&["plugin", "list", "--json"]);
    assert!(!list.contains("s3cret"), "密码不给各端");
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 插件里的路径_一台主机一行_在这台上填那台的(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    let server = ui.server();
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    ui.kuai(&["host", "add", "server", "ops@server", "-q"]);
    let source = alt_plugin(&ui);
    let manifest = source.join("plugin.toml");
    let fields = "\n[[setting]]\nid = \"dir\"\nlabel = \"目录\"\nlocal = true\n\
                  \n[[setting]]\nid = \"list\"\nlabel = \"清单\"\n";
    std::fs::write(&manifest, read(&manifest) + fields).unwrap();
    ui.kuai(&["plugin", "add", &source.to_string_lossy(), "-y"]);
    let row = plugin_row(&ui, "claude-alt");
    // 认识了那台才有它的一行
    let known = || plugin_of(&ui, "claude-alt").is_some_and(|one| one.settings.len() == 3);
    cx.wait_for(handle, WAIT, |_, _| known()).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| {
            ws.open_host_section(crate::manager::Section::Plugins, window, cx)
        })
    });
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, ("plugin-settings", row))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("plugin-settings", row), cx)
    });
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, |window, cx| {
        let host = |at: usize| label(window, ("plugin-field-host", at));
        assert_eq!(host(1), "server");
        assert!(!host(0).is_empty() && !shown(window, ("plugin-field-host", 2usize)));
        window.input("C:/here", cx);
        window.click(("plugin-field", 1usize), cx);
        window.input("/srv/there", cx);
        window.click("ok", cx);
    });
    until(cx, handle, "存下了，框关了", |window, _| {
        !shown(window, "ok")
    })
    .await;
    let values = plugin_of(&ui, "claude-alt").unwrap().values;
    let mut kept: Vec<_> = values
        .iter()
        .map(|(id, value)| (id.contains('@'), value.clone()))
        .collect();
    kept.sort_by_key(|(far, _)| *far);
    assert_eq!(
        kept,
        [(false, "C:/here".into()), (true, "/srv/there".into())]
    );
    drop(server);
    ui.finish(cx);
}
