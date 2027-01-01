//! 新建会话页选仓库：顶栏正中间的工作区、转台、名称按钮点开的弹层，三处联动。

use fr_ui::settings::SessionShow;
use gpui_kit::{App, Window};

use super::mcp::label;
use super::picks::tap;
use super::*;
use crate::testkit::until;

/// `id` 开头、后面是第几个的那些的名字，按先后。
fn named(window: &Window, id: &'static str) -> Vec<String> {
    (0..40usize)
        .map(|at| label(window, (id, at)))
        .take_while(|name| !name.is_empty())
        .collect()
}

/// 名称按钮写着 `name`，弹层关着。
fn picked(name: &'static str) -> impl FnMut(&mut Window, &mut App) -> bool {
    move |window, _| !shown(window, "repo-pick") && label(window, "new-repo") == name
}

/// 顶栏选着的工作区是 `name`。
fn space_on(window: &Window, name: &str) -> bool {
    (0..40usize).any(|at| {
        label(window, ("new-space", at)) == name
            && (window.try_find(("new-space", at))).is_some_and(|one| one.selected() == Some(true))
    })
}

#[gpui_kit::test]
async fn 工作区和弹层联动_换了只列它里面的_搜索不分工作区(
    cx: &mut TestAppContext,
) {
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
    until(cx, handle, "顶栏的工作区都到了", |window, _| {
        named(window, "new-space").len() == 6
    })
    .await;
    in_window(cx, handle, |window, _| {
        let chips = named(window, "new-space");
        assert_eq!(chips[0], "全部", "{chips:?}");
        assert!(!chips.contains(&"空着的".to_string()), "{chips:?}");
    });
    let open = async |cx: &mut TestAppContext| {
        until(cx, handle, "名称按钮", settled("new-repo")).await;
        in_window(cx, handle, |window, cx| window.click("new-repo", cx));
        until(cx, handle, "弹层开了", settled("repo-pick")).await;
    };
    open(cx).await;
    in_window(cx, handle, |window, _| {
        assert!(!shown(window, ("repo-space", 0usize)), "弹层里不再摆工作区");
        assert!(!shown(window, "repo-all"), "只选一个的没有全选");
    });

    tap(cx, handle, "repo-row", "spaces-main").await;
    until(cx, handle, "选了打开着的仓库", picked("spaces-main")).await;

    // 弹层开着时点顶栏的工作区：不关，只列它里面的，选着的不在里面就换过去
    open(cx).await;
    tap(cx, handle, "new-space", "第 1 个工作区").await;
    until(cx, handle, "只列它里面的", |window, _| {
        shown(window, "repo-pick")
            && named(window, "repo-row") == ["临时会话", "space-1"]
            && label(window, "new-repo") == "space-1"
    })
    .await;
    tap(cx, handle, "repo-row", "space-1").await;
    until(cx, handle, "选了它，弹层关了", picked("space-1")).await;

    // 打字搜的是全部，回车选头一个，顶栏跟着换过去
    open(cx).await;
    in_window(cx, handle, |window, cx| window.input("space-3", cx));
    until(cx, handle, "别的工作区的也搜得到", |window, _| {
        named(window, "repo-row") == ["space-3"]
    })
    .await;
    in_window(cx, handle, |window, cx| window.press("enter", cx));
    until(cx, handle, "换成了它", picked("space-3")).await;
    until(cx, handle, "顶栏跟着换过去", |window, _| {
        space_on(window, "第 3 个工作区")
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 转台_点方块换_首条消息空着时左右键也换_写了字只移光标(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    ui.kuai(&["workspace", "add", "甲"]);
    for name in ["belt-b", "belt-c"] {
        let own = ui.git_repo(name, &[]);
        ui.kuai(&["workspace", "add-repo", "甲", own.to_str().unwrap()]);
    }
    let (handle, _ws) =
        super::drafts::ready_to_open(&mut ui, "belt-a", SessionShow::Chat, cx).await;
    let name =
        |cx: &mut TestAppContext| in_window(cx, handle, |window, _| label(window, "new-repo"));

    tap(cx, handle, "belt-tile", "belt-b").await;
    until(cx, handle, "点哪个换到哪个", picked("belt-b")).await;

    // 焦点回到首条消息；空着时左右键换仓库
    in_window(cx, handle, |window, cx| window.press("right", cx));
    until(cx, handle, "换到了右边的", |window, _| {
        label(window, "new-repo") != "belt-b"
    })
    .await;
    in_window(cx, handle, |window, cx| window.press("left", cx));
    until(cx, handle, "换回来了", picked("belt-b")).await;

    // 写了字的只移光标
    super::drafts::write(handle, "首条消息", "说几句", cx);
    in_window(cx, handle, |window, cx| window.press("left", cx));
    cx.run_until_parked();
    assert_eq!(name(cx), "belt-b");
    ui.finish(cx);
}
