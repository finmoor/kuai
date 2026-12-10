//! 界面的自动化测试：照用户的做法点一遍，核对界面和结果。工具在 `testkit` 里，写法见
//! docs/界面测试.md「自动化测试」。修界面的问题先在这里写一个失败的测试复现。

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::test::{TestAppContextExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, Entity, TestAppContext};

use crate::machines::LOCAL;
use crate::settings::{HostView, Settings};
use crate::testkit::{Ui, WAIT, click_label, dump, find_in, git, in_window, ready, shown, wait};
use crate::workspace::Workspace;

/// 本地修改列表里的第一个文件
const FIRST_FILE: (&str, usize) = ("change-file", 0);

/// 建一个仓库：`a.txt` 提交过（`one`），工作区里改成了 `two`。
fn changed_repo(ui: &Ui, name: &str) -> PathBuf {
    let repo = ui.git_repo(name, &[]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["add", "a.txt"]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    std::fs::write(repo.join("a.txt"), "two\n").unwrap();
    repo
}

/// 开窗口（用 `settings`）、打开仓库的本地修改，等未暂存里出现第一个文件。
async fn open_changes(
    ui: &Ui,
    settings: Settings,
    repo: &Path,
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, Entity<Workspace>) {
    // 打开仓库时直接显示本地修改
    // SAFETY: 界面测试拿着锁一个一个跑（见 `Ui`）
    unsafe { std::env::set_var("FR_TEST_VIEW", "changes") };
    let (handle, ws, app) = ui.workspace(settings, cx);
    ui.local_ready(&app, cx).await;
    let dir = repo.to_string_lossy().into_owned();
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_local_dir(dir, window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| {
        find_in(window, "unstaged", FIRST_FILE).is_some()
    })
    .await;
    (handle, ws)
}

/// 等测试的 kuaid 里出现终端，返回它的编号和 `session list` 里的那一条。
async fn first_terminal(
    ui: &Ui,
    handle: AnyWindowHandle,
    cx: &mut TestAppContext,
) -> (String, serde_json::Value) {
    let mut listed = String::new();
    for _ in 0..200 {
        listed = ui.kuai(&["session", "list", "--json"]);
        let list: serde_json::Value = serde_json::from_str(&listed).unwrap_or_default();
        if let Some(item) = list["items"].get(0)
            && let Some(term) = item["term"].as_str()
        {
            return (term.to_string(), item.clone());
        }
        cx.executor().timer(Duration::from_millis(100)).await;
    }
    let elements = in_window(cx, handle, |window, _| dump(window));
    panic!("kuaid 里没有终端：{listed}\n{elements}");
}

/// 建一个合并停在冲突上的仓库：`a.txt` 在 main 上改成 `main`，在 other 上改成 `other`，在 main 上
/// 合并 other。
fn conflicted_repo(ui: &Ui, name: &str) -> PathBuf {
    let repo = ui.git_repo(name, &[]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["add", "a.txt"]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    git(&repo, &["checkout", "-q", "-b", "other"]);
    std::fs::write(repo.join("a.txt"), "other\n").unwrap();
    git(&repo, &["commit", "-q", "-am", "other"]);
    git(&repo, &["checkout", "-q", "main"]);
    std::fs::write(repo.join("a.txt"), "main\n").unwrap();
    git(&repo, &["commit", "-q", "-am", "main"]);
    // 有冲突，git 以非 0 退出（`git` 要求成功）
    let merged = std::process::Command::new("git")
        .args(["merge", "-q", "other"])
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(!merged.status.success(), "合并没有冲突");
    repo
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

#[gpui_kit::test]
async fn 开窗口连上本机的_kuaid_点齿轮打开设置页(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    let visible = in_window(cx, handle, |window, cx| {
        window.render_frame(cx);
        window
            .try_find("open-settings")
            .map(|button| button.visible())
    });
    if visible != Some(true) {
        let elements = in_window(cx, handle, |window, _| dump(window));
        panic!("标题栏上没有看得见的齿轮：{visible:?}\n{elements}");
    }
    in_window(cx, handle, |window, cx| window.click("open-settings", cx));
    wait(cx, "设置页打开", move |cx| {
        ws.read(cx).showing_settings()
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 双击暂存再写说明提交_提交进了仓库(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let repo = changed_repo(&ui, "stage-commit");
    let (handle, _) = open_changes(&ui, Ui::settings(), &repo, cx).await;

    in_window(cx, handle, |window, cx| {
        window.within("unstaged").double_click(FIRST_FILE, cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        find_in(window, "staged", FIRST_FILE).is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| {
        click_label(window, "提交说明", cx);
        window.input("测试提交", cx);
        window.click("commit", cx);
    });
    let log = repo.clone();
    wait(cx, "提交进了仓库", move |_| {
        git(&log, &["log", "-1", "--format=%s"]).trim() == "测试提交"
    })
    .await;
    assert_eq!(git(&repo, &["status", "--porcelain"]), "");
    assert_eq!(read(&repo.join("a.txt")), "two\n");
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 丢弃确认后文件复原_点通知里的撤销又回来(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let repo = changed_repo(&ui, "discard-undo");
    let (handle, _) = open_changes(&ui, Ui::settings(), &repo, cx).await;

    // 选中文件，在右边改动的标题上点「丢弃」，确认框里点「丢弃」
    in_window(cx, handle, |window, cx| {
        window.within("unstaged").click(FIRST_FILE, cx)
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "discard-file"))
        .await;
    in_window(cx, handle, |window, cx| window.click("discard-file", cx));
    cx.wait_for(handle, WAIT, |window, _| shown(window, "ok"))
        .await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    let file = repo.join("a.txt");
    let at = file.clone();
    wait(cx, "文件复原", move |_| read(&at) == "one\n").await;

    // 通知是滑进来的（动画按真实的时间走）：等它停稳、看得见
    cx.wait_for(handle, WAIT, |window, _| shown(window, "undo-discard"))
        .await;
    in_window(cx, handle, |window, cx| window.click("undo-discard", cx));
    let at = file.clone();
    wait(cx, "撤销后改动回来", move |_| read(&at) == "two\n").await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 新建会话页不选仓库开终端_kuaid_里有了会话(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    // 新建页上次选的是只开终端、不选仓库。shell 是 kuaid 挑的（Windows 上是 PowerShell），不往里
    // 打字：它会把输入记进这台电脑真的历史
    let mut settings = Ui::settings();
    let mut view = HostView::default();
    view.form.preset = Some(String::new());
    view.form.repo = Some(String::new());
    view.form.terminal = true;
    settings.host_views.insert(LOCAL.to_string(), view);
    let (handle, _ws, app) = ui.workspace(settings, cx);
    ui.local_ready(&app, cx).await;

    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "overview-new-empty")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("overview-new-empty", cx)
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "new-begin"))
        .await;
    in_window(cx, handle, |window, cx| window.click("new-begin", cx));
    let (_, item) = first_terminal(&ui, handle, cx).await;
    assert_eq!(item["alive"], true, "{item}");
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 仓库里新建终端会话_打的命令在主机上运行(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "terminal");
    let mut settings = Ui::settings();
    // 命令提示符、sh 不把输入记进历史文件
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let mut view = HostView::default();
    view.form.preset = Some(String::new());
    view.form.terminal = true;
    settings.host_views.insert(LOCAL.to_string(), view);
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;

    // 到这个仓库的会话，新建
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.terminal_in_active(window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "overview-new-repo"))
        .await;
    in_window(cx, handle, |window, cx| {
        window.click("overview-new-repo", cx)
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "new-begin"))
        .await;
    in_window(cx, handle, |window, cx| window.click("new-begin", cx));

    // 开在仓库里；shell 起来了（画面上有了提示符）再打字：起来之前打的会丢
    let (id, item) = first_terminal(&ui, handle, cx).await;
    let cwd = item["cwd"].as_str().unwrap_or_default().replace('\\', "/");
    let want = repo.to_string_lossy().replace('\\', "/");
    assert!(cwd.eq_ignore_ascii_case(&want), "{cwd} != {want}");
    let capture = |ui: &Ui| ui.kuai(&["session", "capture", &id, "-n", "50"]);
    wait(cx, "终端里出现提示符", |_| {
        !capture(&ui).trim().is_empty()
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.input("echo kuai-ui-test", cx);
        window.press("enter", cx);
    });
    wait(cx, "命令的输出", |_| {
        capture(&ui)
            .lines()
            .any(|line| line.trim() == "kuai-ui-test")
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 冲突在合并编辑器里全部采纳传入_提交合并(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let repo = conflicted_repo(&ui, "conflict");
    let (handle, _) = open_changes(&ui, Ui::settings(), &repo, cx).await;

    // 选中有冲突的文件，「解决冲突…」，合并编辑器里「全部采纳传入」，「保存并标记为已解决」
    in_window(cx, handle, |window, cx| {
        window.within("unstaged").click(FIRST_FILE, cx)
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, "merge-editor"))
        .await;
    in_window(cx, handle, |window, cx| window.click("merge-editor", cx));
    cx.wait_for(handle, WAIT, |window, _| ready(window, "merge-all-theirs"))
        .await;
    in_window(cx, handle, |window, cx| {
        window.click("merge-all-theirs", cx)
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, "merge-save"))
        .await;
    in_window(cx, handle, |window, cx| window.click("merge-save", cx));
    let at = repo.clone();
    wait(cx, "冲突解决了、暂存了", move |_| {
        git(&at, &["ls-files", "-u"]).is_empty()
            && git(&at, &["diff", "--cached", "--name-only"]).trim() == "a.txt"
    })
    .await;
    assert_eq!(read(&repo.join("a.txt")), "other\n");

    // 横幅上的「提交合并」：说明框空着，用 git 准备的合并说明
    cx.wait_for(handle, WAIT, |window, _| ready(window, "op-continue"))
        .await;
    in_window(cx, handle, |window, cx| window.click("op-continue", cx));
    let at = repo.clone();
    wait(cx, "提交成合并", move |_| {
        git(&at, &["log", "-1", "--format=%P"])
            .split_whitespace()
            .count()
            == 2
    })
    .await;
    let subject = git(&repo, &["log", "-1", "--format=%s"]);
    assert!(subject.starts_with("Merge branch 'other'"), "{subject}");
    assert_eq!(git(&repo, &["status", "--porcelain"]), "");
    ui.finish(cx);
}
