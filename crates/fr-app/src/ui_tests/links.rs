//! 终端的画面：里面的链接，跟着哪边的大小。

use gpui_kit::{
    Capslock, Focusable as _, Modifiers, ModifiersChangedEvent, MouseButton, PlatformInput,
};

use super::*;
use crate::testkit::{press, until, wait_some};

#[gpui_kit::test]
async fn 鼠标停在网址上不动_按下松开_ctrl_线跟着变_焦点在不在终端里都一样(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "links");
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;

    let url = "https://example.com/a";
    let cwd = repo.to_string_lossy().into_owned();
    ui.kuai(&["session", "new", "--cwd", &cwd, "-q", "--", "echo", url]);
    let (id, _) = first_terminal(&ui, handle, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    cx.wait_for(handle, WAIT, |_, cx| {
        ws.read(cx).shown_term_id(cx).as_deref() == Some(id.as_str())
    })
    .await;
    let term = in_window(cx, handle, |_, cx| ws.read(cx).shown_term(cx)).expect("没有终端");

    // 鼠标停在网址上：画虚线
    let at = wait_some(cx, "终端里印出网址", |cx| {
        term.read(cx).place_of(url)
    })
    .await;
    in_window(cx, handle, |window, cx| window.pointer_move(at, None, cx));
    let line = |cx: &mut TestAppContext| in_window(cx, handle, |_, cx| term.read(cx).link_solid());
    wait(cx, "停着的虚线", |cx| {
        term.read(cx).link_solid() == Some(false)
    })
    .await;

    // 焦点在终端里、左栏上（F6）、左栏的改名框里（F2）
    let mut last = None;
    for place in ["终端", "左栏", "改名框"] {
        in_window(cx, handle, |window, cx| {
            let focus = term.read(cx).focus_handle(cx);
            match place {
                "终端" => focus.focus(window, cx),
                "左栏" => window.press("f6", cx),
                _ => window.press("f2", cx),
            }
            window.render_frame(cx);
            let now = window.focused(cx);
            assert!(now.is_some() && now != last, "焦点没到{place}");
            assert_eq!(focus.is_focused(window), place == "终端");
            last = now;
        });
        for control in [true, false] {
            in_window(cx, handle, |window, cx| {
                let event = ModifiersChangedEvent {
                    modifiers: Modifiers {
                        control,
                        ..Default::default()
                    },
                    capslock: Capslock::default(),
                };
                window.dispatch_event(PlatformInput::ModifiersChanged(event), cx);
            });
            assert_eq!(
                line(cx),
                Some(control),
                "焦点在{place}，按着 Ctrl {control}"
            );
        }
    }

    ui.kuai(&["session", "close", &id, "-y"]);
    ui.finish(cx);
}

/// 别处定过大小的终端，点进去这边把大小要过来。主机还没回话时列表又推来一次原来的大小：不能把画面
/// 拆了重建，开着的右键菜单、选着的字会跟着没。
#[gpui_kit::test]
async fn 点进别处定过大小的终端_列表还没跟上时画面不重建(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "resized");
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;
    let cwd = repo.to_string_lossy().into_owned();
    ui.kuai(&["session", "new", "--cwd", &cwd, "-q", "--", "echo", "KUI-7"]);
    let (id, _) = first_terminal(&ui, handle, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    until(cx, handle, "会话页显示这个终端", |_, cx| {
        ws.read(cx).shown_term_id(cx).as_deref() == Some(id.as_str())
    })
    .await;
    let term = in_window(cx, handle, |_, cx| ws.read(cx).shown_term(cx)).expect("没有终端");
    let at = wait_some(cx, "终端里印出来", |cx| {
        term.read(cx).place_of("KUI-7")
    })
    .await;
    let resync = |cx: &mut TestAppContext| {
        in_window(cx, handle, |window, cx| {
            let cols = ws.update(cx, |ws, cx| ws.resync_sessions(window, cx));
            let shown = ws.read(cx).shown_term(cx).map(|term| term.entity_id());
            (cols, shown == Some(term.entity_id()))
        })
    };
    let (old, same) = resync(cx);
    assert!(same);

    in_window(cx, handle, |window, cx| {
        press(window, at, MouseButton::Left, cx)
    });
    // 这几步中间没有等：列表还是原来的
    assert_eq!(resync(cx), (old, true));
    let mut told = old;
    for _ in 0..200 {
        cx.executor().timer(Duration::from_millis(50)).await;
        let (cols, same) = resync(cx);
        assert!(same, "列表报 {cols} 列时画面重建了");
        told = cols;
        if told != old {
            break;
        }
    }
    assert_ne!(told, old, "大小没要过来");
    ui.kuai(&["session", "close", &id, "-y"]);
    ui.finish(cx);
}
