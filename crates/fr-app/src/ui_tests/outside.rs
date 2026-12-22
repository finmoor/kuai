//! 会话里点到仓库外的文件：找到它所在的仓库登记、打开；不在仓库里的按普通目录打开，能初始化。

use fr_ui::settings::RepoEntry;

use super::*;

/// 列表里的仓库（`kuai repo list`）里有没有以 `name` 结尾的。
fn listed(ui: &Ui, name: &str) -> bool {
    let list = ui.kuai(&["repo", "list", "--json"]).replace("\\\\", "/");
    list.contains(&format!("/{name}\""))
}

#[gpui_kit::test]
async fn 点仓库外的文件_在仓库里的登记并打开_不在的按普通目录打开_初始化后成仓库(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.outside_repos();
    let repo = changed_repo(&ui, "home");
    let other = changed_repo(&ui, "other");
    let tree = ui.dir.join("other-tree");
    let at = tree.to_string_lossy().into_owned();
    git(&other, &["worktree", "add", "-q", "--detach", &at]);
    let notes = ui.dir.join("notes");
    std::fs::create_dir_all(notes.join("deep")).unwrap();
    std::fs::write(notes.join("todo.md"), "todo\n").unwrap();
    std::fs::write(notes.join("deep/more.txt"), "more\n").unwrap();
    let (handle, ws) = open_changes(&ui, Ui::settings(), &repo, cx).await;

    let session = RepoEntry {
        server: None,
        path: repo.to_string_lossy().into_owned(),
    };
    let click = |cx: &mut TestAppContext, path: PathBuf| {
        let dir = path.is_dir();
        let path = path.to_string_lossy().into_owned();
        in_window(cx, handle, |window, cx| {
            ws.update(cx, |ws, cx| {
                ws.open_sessions(window, cx);
                ws.open_session_path(&session, path, None, dir, window, cx)
            })
        });
    };
    let on = |ws: &Workspace, cx: &gpui_kit::App, page: &str, name: &str| {
        ws.front_page(cx) == page
            && (ws.front_repo_path())
                .is_some_and(|path| path.replace('\\', "/").ends_with(&format!("/{name}")))
    };

    // 会话所在的仓库里的：照旧到这个仓库的文件页
    click(cx, PathBuf::from("a.txt"));
    cx.wait_for(handle, WAIT, |_, cx| on(ws.read(cx), cx, "files", "home"))
        .await;

    // 列表里没有的仓库里的：登记，到它的文件页
    assert!(!listed(&ui, "other"));
    click(cx, other.join("a.txt"));
    cx.wait_for(handle, WAIT, |window, cx| {
        on(ws.read(cx), cx, "files", "other") && shown(window, ("open-file", 0usize))
    })
    .await;
    wait(cx, "登记进列表", |_| listed(&ui, "other")).await;

    // 它的工作树里的：打开，不登记
    click(cx, tree.join("a.txt"));
    cx.wait_for(handle, WAIT, |_, cx| {
        on(ws.read(cx), cx, "files", "other-tree")
    })
    .await;

    // 不在仓库里的：按它所在的目录打开，列得出目录；里面更深的还在这一个标签页里
    click(cx, notes.join("todo.md"));
    cx.wait_for(handle, WAIT, |window, cx| {
        on(ws.read(cx), cx, "files", "notes") && shown(window, ("tree-row", 1usize))
    })
    .await;
    click(cx, notes.join("deep/more.txt"));
    cx.wait_for(handle, WAIT, |_, cx| on(ws.read(cx), cx, "files", "notes"))
        .await;
    assert!(!listed(&ui, "notes") && !listed(&ui, "other-tree"));

    // Git 页说它不是仓库；初始化以后就是平常的 Git 页，也登记了
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.show_side(false, window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, "repo-init"))
        .await;
    in_window(cx, handle, |window, cx| window.click("repo-init", cx));
    cx.wait_for(handle, WAIT, |window, cx| {
        on(ws.read(cx), cx, "git", "notes")
            && !shown(window, "repo-init")
            && find_in(window, "unstaged", FIRST_FILE).is_some()
    })
    .await;
    wait(cx, "登记进列表", |_| listed(&ui, "notes")).await;

    // 左栏收着时点目录：目录只在左栏的树里看得到，展开
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.show_side(true, window, cx))
    });
    let tree = |window: &gpui_kit::Window| shown(window, ("tree-row", 0usize));
    cx.wait_for(handle, WAIT, |window, _| tree(window)).await;
    in_window(cx, handle, |window, cx| window.click("side-toggle", cx));
    cx.wait_for(handle, WAIT, |window, _| !tree(window)).await;
    click(cx, other.clone());
    cx.wait_for(handle, WAIT, |window, cx| {
        on(ws.read(cx), cx, "files", "other") && tree(window)
    })
    .await;
    ui.finish(cx);
}
