//! 新建会话页选仓库：「其他…」点开弹层，上面一排工作区，点了只列它里面的；打字筛，回车选头一个。

use super::mcp::label;
use super::picks::tap;
use super::*;
use crate::testkit::until;

/// `id` 开头、后面是第几个的那些的名字，按先后。
fn named(window: &gpui_kit::Window, id: &'static str) -> Vec<String> {
    (0..40usize)
        .map(|at| label(window, (id, at)))
        .take_while(|name| !name.is_empty())
        .collect()
}

#[gpui_kit::test]
async fn 选仓库_照工作区筛_打字筛_选了就关(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "spaces-main");
    let (handle, ws) = open_changes(&ui, Ui::settings(), &repo, cx).await;
    for n in 0..4 {
        let (name, own) = (
            format!("第 {n} 个工作区"),
            ui.git_repo(&format!("space-{n}"), &[]),
        );
        ui.kuai(&["workspace", "add", &name]);
        ui.kuai(&["workspace", "add-repo", &name, own.to_str().unwrap()]);
    }
    // 空着的不列
    ui.kuai(&["workspace", "add", "空着的"]);
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.pick_new_terminal(window, cx))
    });
    let open = async |cx: &mut TestAppContext| {
        until(cx, handle, "「其他…」", settled("new-repo")).await;
        in_window(cx, handle, |window, cx| window.click("new-repo", cx));
        until(cx, handle, "弹层开了", settled("repo-pick")).await;
    };
    open(cx).await;
    until(cx, handle, "四个工作区都到了", |window, _| {
        named(window, "repo-space").len() == 6
    })
    .await;
    in_window(cx, handle, |window, _| {
        let tabs = named(window, "repo-space");
        assert_eq!(tabs[0], "全部", "{tabs:?}");
        assert!(!tabs.contains(&"空着的".to_string()), "{tabs:?}");
        assert!(!shown(window, "repo-all"), "只选一个的没有全选");
    });

    // 点一个工作区：只列它里面的，选了就关，下面的卡片换成它
    tap(cx, handle, "repo-space", "第 1 个工作区").await;
    until(cx, handle, "只列它里面的", |window, _| {
        named(window, "repo-row") == ["space-1"]
    })
    .await;
    tap(cx, handle, "repo-row", "space-1").await;
    let picked = |name: &'static str| {
        move |window: &mut gpui_kit::Window, _: &mut gpui_kit::App| {
            !shown(window, "repo-pick")
                && (0..6usize)
                    .filter_map(|at| window.try_find(("new-repo-card", at)))
                    .any(|one| one.label() == Some(name) && one.selected() == Some(true))
        }
    };
    until(cx, handle, "选了它，弹层关了", picked("space-1")).await;

    // 打字筛的是全部，回车选头一个
    open(cx).await;
    tap(cx, handle, "repo-space", "全部").await;
    in_window(cx, handle, |window, cx| window.input("space-3", cx));
    until(cx, handle, "只剩一个", |window, _| {
        named(window, "repo-row") == ["space-3"]
    })
    .await;
    in_window(cx, handle, |window, cx| window.press("enter", cx));
    until(cx, handle, "换成了它", picked("space-3")).await;
    ui.finish(cx);
}
