//! 分支：离开分离的 HEAD、强制删除分支前，列出别处没有的提交。

use gpui_kit::MouseButton;

use super::*;
use crate::testkit::{click_label, find_label, press, until};

/// 在 `repo` 上提交一次，返回确认框里列的那一行。
fn commit(repo: &Path, message: &str) -> String {
    git(repo, &["commit", "-q", "--allow-empty", "-m", message]);
    let id = git(repo, &["rev-parse", "HEAD"]);
    format!("{} {message}", &id[..8])
}

/// 仓库现在在哪个分支上；分离的是 `HEAD`。
fn head(repo: &Path) -> String {
    git(repo, &["rev-parse", "--abbrev-ref", "HEAD"])
        .trim()
        .to_string()
}

async fn open(
    ui: &Ui,
    repo: &Path,
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, Entity<Workspace>) {
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    let dir = repo.to_string_lossy().into_owned();
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_local_dir(dir, window, cx))
    });
    (handle, ws)
}

/// 在左栏里的分支 `branch` 的右键菜单里点 `what`。菜单照打开那时列：刚在外面切换、提交的界面还没看到，没有
/// 这一条，关掉再打开。
async fn on_branch(cx: &mut TestAppContext, handle: AnyWindowHandle, branch: &str, what: &str) {
    let since = std::time::Instant::now();
    loop {
        until(cx, handle, "左栏里的分支", |window, _| {
            find_label(window, branch).is_some()
        })
        .await;
        in_window(cx, handle, |window, cx| {
            let at = find_label(window, branch).unwrap();
            press(window, at, MouseButton::Right, cx);
        });
        for _ in 0..20 {
            let found = in_window(cx, handle, |window, cx| {
                window.render_frame(cx);
                find_label(window, what).is_some()
            });
            if found {
                return in_window(cx, handle, |window, cx| click_label(window, what, cx));
            }
            cx.executor().timer(Duration::from_millis(50)).await;
        }
        assert!(since.elapsed() < WAIT, "{branch} 的菜单里没有「{what}」");
        in_window(cx, handle, |window, cx| window.press("escape", cx));
    }
}

/// 等确认框列出 `line`，点里面的按钮 `button`，等它收起。
async fn choose(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    line: &str,
    button: impl Into<gpui_kit::ElementId>,
) {
    let button = button.into();
    until(cx, handle, "确认框列出提交", |window, _| {
        find_label(window, line).is_some()
    })
    .await;
    cx.wait_for(handle, WAIT, settled("cancel")).await;
    in_window(cx, handle, |window, cx| window.click(button, cx));
    until(cx, handle, "确认框收起", |window, _| {
        find_label(window, line).is_none()
    })
    .await;
}

#[gpui_kit::test]
async fn 离开分离的_head_先列出提交_取消_新建分支留住_直接切换(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let repo = ui.git_repo("away", &[]);
    commit(&repo, "头一个");
    git(&repo, &["checkout", "-q", "--detach"]);
    let first = commit(&repo, "分离时的提交");
    let (handle, _ws) = open(&ui, &repo, cx).await;

    on_branch(cx, handle, "main", "切换到 main").await;
    choose(cx, handle, &first, "cancel").await;
    assert_eq!(head(&repo), "HEAD");

    // 新建分支留住它，再切换
    on_branch(cx, handle, "main", "切换到 main").await;
    choose(cx, handle, &first, ("choice", 1usize)).await;
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    wait(cx, "切到 main", |_| head(&repo) == "main").await;
    let kept = ["branch", "--contains", &first[..8]];
    assert_eq!(git(&repo, &kept).trim(), "分离时的提交");
    cx.wait_for(handle, WAIT, closed).await;

    // 又分离、又提交：直接切换，不留
    git(&repo, &["checkout", "-q", "--detach"]);
    let second = commit(&repo, "不要了的");
    on_branch(cx, handle, "main", "切换到 main").await;
    choose(cx, handle, &second, ("choice", 0usize)).await;
    wait(cx, "切到 main", |_| head(&repo) == "main").await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 分离时检出远程分支_只问一次(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let far = ui.dir.join("far.git");
    let far = far.to_string_lossy().into_owned();
    let repo = ui.git_repo("once", &[]);
    commit(&repo, "头一个");
    git(&repo, &["init", "-q", "--bare", &far]);
    git(&repo, &["remote", "add", "origin", &far]);
    git(&repo, &["push", "-q", "-u", "origin", "main"]);
    git(&repo, &["checkout", "-q", "--detach"]);
    let line = commit(&repo, "分离时的提交");
    let (handle, _ws) = open(&ui, &repo, cx).await;
    // 左栏里本地的在前，远程的在后
    let last = |window: &gpui_kit::Window| {
        let all: Vec<_> = (window.elements().iter())
            .filter(|one| one.visible() && one.label() == Some("main"))
            .map(|one| one.bounds().center())
            .collect();
        (all.len() > 1).then(|| *all.last().unwrap())
    };
    until(cx, handle, "左栏里远程的 main", |window, _| {
        last(window).is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| {
        let at = last(window).unwrap();
        press(window, at, MouseButton::Left, cx);
        window.press("enter", cx);
    });
    choose(cx, handle, &line, ("choice", 0usize)).await;
    wait(cx, "切到 main", |_| head(&repo) == "main").await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 强制删除分支_列出只在它上面的提交(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let repo = ui.git_repo("solo", &[]);
    commit(&repo, "头一个");
    git(&repo, &["checkout", "-q", "-b", "side"]);
    let line = commit(&repo, "只在这条分支上");
    git(&repo, &["checkout", "-q", "main"]);
    let (handle, _ws) = open(&ui, &repo, cx).await;

    on_branch(cx, handle, "side", "删除…").await;
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    // git 说没合并：列出会丢的提交再问
    choose(cx, handle, &line, ("choice", 0usize)).await;
    wait(cx, "分支删掉", |_| {
        git(&repo, &["branch", "--format=%(refname:short)"]).trim() == "main"
    })
    .await;
    ui.finish(cx);
}
