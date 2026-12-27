//! 新建会话页选仓库：工作区列在标题那一行，放不下的收进「+N」，选着的一定露着。

use super::*;
use crate::testkit::{click_label, find_label, until};

/// `id` 开头、后面是第几个的那些的名字，按从左到右。
fn named(window: &gpui_kit::Window, id: &'static str) -> Vec<String> {
    let mut found: Vec<_> = (0..20usize)
        .flat_map(|at| window.find_all((id, at)))
        .filter(|one| one.visible())
        .map(|one| {
            (
                one.bounds().left(),
                one.label().unwrap_or_default().to_string(),
            )
        })
        .collect();
    found.sort_by(|a, b| f32::from(a.0).total_cmp(&f32::from(b.0)));
    found.into_iter().map(|(_, label)| label).collect()
}

#[gpui_kit::test]
async fn 选仓库的工作区_放不下的收起来_从里面选的露出来(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "spaces-main");
    let (handle, ws) = open_changes(&ui, Ui::settings(), &repo, cx).await;
    let names: Vec<String> = (1..=12).map(|n| format!("第 {n} 个工作区")).collect();
    for (n, name) in names.iter().enumerate() {
        let own = ui.git_repo(&format!("space-{n}"), &[]);
        ui.kuai(&["workspace", "add", name]);
        ui.kuai(&["workspace", "add-repo", name, own.to_str().unwrap()]);
    }
    // 空着的不列
    ui.kuai(&["workspace", "add", "空着的"]);
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.pick_new_terminal(window, cx))
    });
    until(cx, handle, "收起来的在「+N」里", |window, _| {
        shown(window, "new-space-more")
    })
    .await;
    let last = names[11].clone();
    let before = in_window(cx, handle, |window, _| named(window, "new-space"));
    assert_eq!(before[0], "全部", "{before:?}");
    assert!(before.len() > 2 && !before.contains(&last), "{before:?}");
    in_window(cx, handle, |window, cx| window.click("new-space-more", cx));
    let row = last.clone();
    until(cx, handle, "菜单开了", move |window, _| {
        find_label(window, &row).is_some()
    })
    .await;
    in_window(cx, handle, |window, _| {
        assert!(find_label(window, "空着的").is_none())
    });
    let row = last.clone();
    in_window(cx, handle, move |window, cx| click_label(window, &row, cx));
    let row = last.clone();
    until(cx, handle, "选的露出来了", move |window, _| {
        named(window, "new-space").contains(&row)
    })
    .await;
    // 下面换成它的仓库，选着的也换成它里面的
    until(cx, handle, "只列它的", |window, _| {
        named(window, "new-repo-card") == ["space-11"]
    })
    .await;
    ui.finish(cx);
}
