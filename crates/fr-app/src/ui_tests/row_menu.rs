//! 会话页左栏行尾的「⋯」：移上去才有，点开和右键是同一个菜单。

use super::*;
use crate::testkit::{find_label, until};

#[gpui_kit::test]
async fn 左栏会话和仓库行尾的菜单都点得开(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "row-menu");
    seed_asleep(&ui, &repo, &[1]);
    let (handle, ws) = open_changes(&ui, Ui::settings(), &repo, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    until(cx, handle, "会话那一行", |window, _| {
        side_row(window, "hub-term").is_some()
    })
    .await;
    for (row, more) in [("hub-term", "hub-more"), ("hub-repo", "hub-repo-more")] {
        let at = in_window(cx, handle, |window, _| side_row(window, row)).unwrap();
        in_window(cx, handle, |window, cx| {
            assert!(
                find_label(window, "固定").is_none(),
                "{row}：菜单没点就开着"
            );
            window.hover((row, at), cx);
        });
        until(cx, handle, "移上去出来的「⋯」", |window, _| {
            shown(window, (more, at))
        })
        .await;
        in_window(cx, handle, |window, cx| window.click((more, at), cx));
        until(cx, handle, "菜单开了", |window, _| {
            find_label(window, "固定").is_some()
        })
        .await;
        in_window(cx, handle, |window, cx| window.press("escape", cx));
        until(cx, handle, "菜单关了", |window, _| {
            find_label(window, "固定").is_none()
        })
        .await;
    }
    ui.finish(cx);
}
