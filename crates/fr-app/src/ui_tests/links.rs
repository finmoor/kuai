//! 终端里的链接。

use gpui_kit::{Capslock, Focusable as _, Modifiers, ModifiersChangedEvent, PlatformInput};

use super::*;
use crate::testkit::wait_some;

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
