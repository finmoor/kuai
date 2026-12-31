//! 时区：主机和我不在一个时区时，标题栏的两只钟、设置里选时区、任务按谁的时区。

use super::*;
use fr_core::zone::Zone;
use fr_ui::app_state::AppState;

const MINE: &str = "Asia/Shanghai";
const HOST: &str = "America/Los_Angeles";

fn label(window: &gpui_kit::Window, id: impl Into<gpui_kit::ElementId>) -> String {
    (window.try_find(id))
        .and_then(|one| one.label().map(|label| label.to_string()))
        .unwrap_or_default()
}

/// 主机在 [`HOST`]，设置里选了 [`MINE`]。
fn apart(
    ui: &mut Ui,
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, Entity<Workspace>, Entity<AppState>) {
    ui.var("FR_KUAID_ZONE", HOST);
    let mut settings = Ui::settings();
    settings.zone = MINE.into();
    fr_ui::clock::apply(&settings);
    ui.workspace(settings, cx)
}

#[gpui_kit::test]
async fn 标题栏两只钟_点开能去改时区_选了和主机一样的只剩我的(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    let (handle, _, app) = apart(&mut ui, cx);
    ui.local_ready(&app, cx).await;
    cx.wait_for(handle, WAIT, |window, _| ready(window, "host-clock"))
        .await;
    let said = in_window(cx, handle, |window, _| label(window, "host-clock"));
    assert!(
        said.contains("上海 UTC+8") && said.contains("洛杉矶 UTC-"),
        "{said}"
    );

    in_window(cx, handle, |window, cx| window.click("host-clock", cx));
    cx.wait_for(handle, WAIT, settled("host-clock-change"))
        .await;
    in_window(cx, handle, |window, cx| {
        window.click("host-clock-change", cx)
    });
    cx.wait_for(handle, WAIT, settled("zone")).await;
    assert!(!in_window(cx, handle, |window, _| shown(
        window,
        "host-clock-change"
    )));

    // 搜到洛杉矶，选它：和主机一样了
    in_window(cx, handle, |window, cx| window.click("zone", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, ("zone-item", 1usize))
    })
    .await;
    in_window(cx, handle, |window, cx| window.input("洛杉矶", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, ("zone-item", 1usize)).starts_with("洛杉矶")
    })
    .await;
    in_window(cx, handle, |window, cx| window.press("enter", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        let said = label(window, "host-clock");
        said.contains("洛杉矶 UTC-") && !said.contains('\n')
    })
    .await;
    cx.read(|cx| assert_eq!(app.read(cx).settings.zone, HOST));
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 我的钟一直显示_窗口窄了只收主机的_不把右边的按钮挤出去(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    let (handle, _, app) = apart(&mut ui, cx);
    ui.local_ready(&app, cx).await;
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, "host-clock").contains('\n')
    })
    .await;
    // 钟多宽，设置按钮的右边离窗口右边多远
    let sizes = |window: &gpui_kit::Window| {
        let settings = window.find("open-settings").bounds();
        (
            f32::from(window.find("host-clock").bounds().size.width),
            f32::from(window.viewport_size().width - settings.right()),
        )
    };
    let mut at = |width: f32| {
        cx.simulate_window_resize(handle, size(px(width), px(800.)));
        // 量出来的位置下一帧才用上
        for _ in 0..3 {
            in_window(cx, handle, |window, _| window.refresh());
            cx.run_until_parked();
        }
        in_window(cx, handle, |window, _| sizes(window))
    };
    let (both, gap) = at(1400.);
    for width in [1060., 1059., 980., 860., 720.] {
        let (clock, now) = at(width);
        assert_eq!(clock < both, width < 1060., "{width}：{clock}/{both}");
        assert!(clock > 40., "{width}：{clock}");
        assert!((now - gap).abs() < 1., "{width}：{now}/{gap}");
    }
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 新任务按我的时区_原来的照旧按主机的(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.var("FR_KUAID_ZONE", HOST);
    let add = |args: &[&str]| {
        let same = [
            "task",
            "add",
            "-q",
            "--job",
            "command git --version",
            "--enabled",
            "yes",
        ];
        ui.kuai(&[&same, args].concat()).trim().to_string()
    };
    let old = add(&["--name", "old", "--schedule", "daily 09:00"]);
    let (handle, ws, app) = apart(&mut ui, cx);
    ui.local_ready(&app, cx).await;
    let own = old.clone();
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).knows_task(&own, cx))
        .await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.select_task(&old, window, cx))
    });
    cx.wait_for(handle, WAIT, settled("task-edit")).await;
    // 照我的写，标明按主机的
    let when = in_window(cx, handle, |window, _| label(window, "task-when"));
    let now = fr_ui::clock::now().timestamp();
    let (mine, host) = (Zone::named(MINE).unwrap(), Zone::named(HOST).unwrap());
    let nine = host.secs_of(&fr_core::schedule::Wall {
        hour: 9,
        minute: 0,
        ..host.wall_at(now)
    });
    let there = mine.wall_at(nine);
    assert!(when.contains(&format!("{:02}:00", there.hour)), "{when}");
    assert!(
        when.contains("主机 前一天 09:00") && when.contains("按主机时区"),
        "{when}"
    );

    // 编辑它：时区是主机的；新建的是我的
    in_window(cx, handle, |window, cx| window.click("task-edit", cx));
    cx.wait_for(handle, WAIT, settled("task-save")).await;
    in_window(cx, handle, |window, cx| {
        window.click(("task-page", 1usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, "task-zone").contains("主机")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("task-save", cx));
    cx.wait_for(handle, WAIT, |window, _| !shown(window, "task-save"))
        .await;
    in_window(cx, handle, |window, cx| window.click("task-new", cx));
    cx.wait_for(handle, WAIT, settled("task-save")).await;
    in_window(cx, handle, |window, cx| {
        window.click(("task-page", 1usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, "task-zone").contains("我的时区")
    })
    .await;
    let task: serde_json::Value =
        serde_json::from_str(&ui.kuai(&["task", "show", &old, "--json"])).unwrap();
    assert_eq!(task["zone"].as_str().unwrap_or_default(), "");
    ui.finish(cx);
}
