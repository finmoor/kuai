//! 标题栏右边的更新小牌：放不下字时只留图标，不把关闭按钮挤出去。

use super::*;
use crate::testkit::{shown, until};
use crate::update::{Asset, Release, Stage};

/// 设置按钮的右边离窗口右边多远；它右边只有窗口自己的按钮，挤出去了就变小。
fn right_gap(window: &gpui_kit::Window) -> f32 {
    let settings = window.find("open-settings").bounds();
    f32::from(window.viewport_size().width - settings.right())
}

/// 小牌多宽。
fn pill(window: &gpui_kit::Window) -> f32 {
    f32::from(window.find("update-pill").bounds().size.width)
}

#[gpui_kit::test]
async fn 更新小牌放不下时只留图标_关闭按钮不被挤出去(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "pill");
    let (handle, _ws) = open_changes(&ui, Ui::settings(), &repo, cx).await;
    let gap = in_window(cx, handle, |window, _| right_gap(window));
    cx.update(|cx| {
        let updater = cx.global::<crate::windows::Shared>().updater.clone();
        updater.update(cx, |updater, cx| {
            updater.stage = Stage::Available(Release {
                version: semver::Version::parse(
                    "3.10.0-preview.10+20261227.build.7.with.a.long.name",
                )
                .unwrap(),
                date: None,
                notes: Vec::new(),
                chinese: None,
                asset: Asset {
                    name: String::new(),
                    url: String::new(),
                    size: 0,
                    sha256: None,
                },
            });
            cx.notify();
        });
    });
    // 占用、时间读回来得有早有晚，占的地方不一样：放宽到怎样都够
    cx.simulate_window_resize(handle, size(px(1800.), px(800.)));
    until(cx, handle, "够宽时带字", |window, _| {
        shown(window, "update-pill") && pill(window) > 100.
    })
    .await;
    in_window(cx, handle, |window, cx| {
        // 多一个能关的标签，标题栏更满
        window.click("open-settings", cx);
    });
    let mut bare = false;
    for width in (1000..1800).rev().step_by(20) {
        cx.simulate_window_resize(handle, size(px(width as f32), px(800.)));
        // 量出来的位置下一帧才用上
        for _ in 0..3 {
            in_window(cx, handle, |window, _| window.refresh());
            cx.run_until_parked();
        }
        let (now, wide) = in_window(cx, handle, |window, _| (right_gap(window), pill(window)));
        assert!((now - gap).abs() < 1.5, "窗口宽 {width}：{now}，原来 {gap}");
        // 只留图标以后，再窄也不会又带上字
        assert!(!bare || wide < 40., "窗口宽 {width}：小牌宽 {wide}");
        bare = wide < 40.;
    }
    assert!(bare, "窄到 1000 时只留图标");
    ui.finish(cx);
}
