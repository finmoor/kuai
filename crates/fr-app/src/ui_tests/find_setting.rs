//! 搜索设置：清单里的每一项都到得了那一页，页上找得到写着它的那一行。

use super::*;
use fr_front::find_setting::{every, find};

#[gpui_kit::test]
async fn 搜到的每一项_到了那一页都点得亮(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let (handle, workspace, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    // 有几项开着记忆、开着网页才有
    ui.kuai(&["memory", "on"]);
    let all = cx.read(|cx| every(&workspace.read(cx).setting_scope(cx)));
    assert!(all.len() > 60, "{}", all.len());
    let mut lost = Vec::new();
    for one in all {
        in_window(cx, handle, |window, cx| {
            workspace.update(cx, |this, cx| this.open_setting(&one, window, cx))
        });
        let mut found = false;
        for _ in 0..60 {
            in_window(cx, handle, |window, _| window.refresh());
            cx.run_until_parked();
            found = cx.read(fr_ui::lit::seen);
            if found {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if !found {
            lost.push(format!("{} › {}", one.page, one.mark));
        }
    }
    assert!(lost.is_empty(), "页上没有：{lost:#?}");
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 设置里搜索_点一条到那一页_框里的字留着(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let (handle, workspace, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    in_window(cx, handle, |window, cx| window.click("open-settings", cx));
    cx.wait_for(handle, WAIT, settled("tab-admin")).await;
    in_window(cx, handle, |window, cx| {
        click_label(window, "搜索设置", cx);
        window.input("二维码", cx);
    });
    let row = "settings-found-phones-添加手机";
    cx.wait_for(handle, WAIT, settled(row)).await;
    let scope = cx.read(|cx| workspace.read(cx).setting_scope(cx));
    assert_eq!(find("二维码", &scope)[0].page, "phones");
    in_window(cx, handle, |window, cx| window.click(row, cx));
    cx.wait_for(handle, WAIT, settled("phone-add")).await;
    assert!(in_window(cx, handle, |window, _| ready(window, row)));
    ui.finish(cx);
}
