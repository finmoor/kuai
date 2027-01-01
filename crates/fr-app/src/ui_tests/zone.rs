//! 时区：主机和我不在一个时区时，标题栏和弹层里的时间、设置里选时区、任务按谁的时区。标题栏窄了怎么收也在这里。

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
async fn 标题栏只写我的时间_点时区去改_主机的时间在弹层里(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    let (handle, _, app) = apart(&mut ui, cx);
    ui.local_ready(&app, cx).await;
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, "host-status").contains('%')
    })
    .await;
    let said = in_window(cx, handle, |window, _| label(window, "host-status"));
    assert!(
        said.contains("上海 UTC+8") && !said.contains("洛杉矶"),
        "{said}"
    );

    in_window(cx, handle, |window, cx| window.click("host-status", cx));
    cx.wait_for(handle, WAIT, settled("host-status-zone")).await;
    let row = in_window(cx, handle, |window, _| {
        label(window, ("host-status-row", 0usize))
    });
    assert!(row.contains("洛杉矶 UTC-"), "{row}");
    in_window(cx, handle, |window, cx| {
        window.click("host-status-zone", cx)
    });
    cx.wait_for(handle, WAIT, settled("zone")).await;
    assert!(!in_window(cx, handle, |window, _| shown(
        window,
        "host-status-zone"
    )));

    // 搜到洛杉矶，选它：和主机一样了，弹层里只有我的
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
        label(window, "host-status").contains("洛杉矶 UTC-")
    })
    .await;
    cx.read(|cx| assert_eq!(app.read(cx).settings.zone, HOST));
    in_window(cx, handle, |window, cx| window.click("host-status", cx));
    cx.wait_for(handle, WAIT, settled("host-status-zone")).await;
    assert!(!in_window(cx, handle, |window, _| shown(
        window,
        ("host-status-row", 0usize)
    )));
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 窗口窄了逐级收_时间一直在_谁也不叠着谁(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    let (handle, _, app) = apart(&mut ui, cx);
    ui.local_ready(&app, cx).await;
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, "host-status").contains('%')
    })
    .await;
    // 多一个能关的标签：最挤的样子
    in_window(cx, handle, |window, cx| window.click("open-settings", cx));
    cx.wait_for(handle, WAIT, settled("tab-admin")).await;
    let mut at = |width: f32| {
        cx.simulate_window_resize(handle, size(px(width), px(800.)));
        // 量出来的位置下一帧才用上
        for _ in 0..4 {
            in_window(cx, handle, |window, _| window.refresh());
            cx.run_until_parked();
        }
        in_window(cx, handle, |window, _| {
            let of = |id: &'static str| window.find(id).bounds();
            let (ssh, admin, status) = (of("page-ssh"), of("tab-admin"), of("host-status"));
            let gap = window.viewport_size().width - of("open-settings").right();
            assert!(status.size.width > px(70.), "{width}：{status:?}");
            assert!(ssh.right() <= admin.left(), "{width}：{ssh:?} {admin:?}");
            assert!(
                admin.right() <= status.left(),
                "{width}：{admin:?} {status:?}"
            );
            (f32::from(ssh.size.width), f32::from(gap))
        })
    };
    let (full, gap) = at(1400.);
    let mut last = full;
    for width in [1200., 1060., 980., 860., 780., 720.] {
        let (ssh, now) = at(width);
        assert!(ssh <= last, "{width}：{ssh}/{last}");
        assert!((now - gap).abs() < 1., "{width}：{now}/{gap}");
        last = ssh;
    }
    // 没有中文字体的（CI 的 Linux）字窄，最窄也放得下
    assert!(last < full || cfg!(not(windows)), "{last}/{full}");
    // 拉宽了照旧写着字
    assert_eq!(at(1400.).0, full);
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
