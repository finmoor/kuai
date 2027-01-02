//! 界面的自动化测试：照用户的做法点一遍，核对界面和结果。工具在 `testkit` 里，写法见
//! docs/界面测试.md「自动化测试」。修界面的问题先在这里写一个失败的测试复现。

use std::path::{Path, PathBuf};
use std::time::Duration;

use fr_ui::app_state::ConnStatus;
use fr_ui::machines::LOCAL;
use fr_ui::settings::{HostView, Settings};
use gpui_kit::test::{
    TestAppContextExt as _, TestEventExt as _, TestQueryExt as _, TestWindowExt as _,
};
use gpui_kit::{AnyWindowHandle, Entity, TestAppContext, px, size};

use crate::testkit::{
    Ui, WAIT, click_label, closed, cut, dump, find_in, git, in_window, plugin_on, plugin_switch,
    ready, settled, shown, wait,
};
use crate::workspace::Workspace;

mod aside;
mod branches;
mod by_host;
mod commit_panes;
mod drafts;
mod export;
mod file_plugins;
mod file_viewers;
mod find_setting;
mod go_on;
mod host_info;
mod host_links;
mod html;
mod later;
mod links;
mod mail;
mod mcp;
mod mcp_login;
mod memory;
mod new_spaces;
mod notify;
mod outside;
mod picks;
mod plugin_places;
mod plugins;
mod plugins_store;
mod preview;
mod preview_diff;
mod providers;
mod push;
mod reach;
mod recent;
mod remote;
mod requests;
mod roll;
mod row_menu;
mod row_times;
mod run_talk;
mod runners;
mod search;
mod secrets;
mod seen;
mod shots;
mod side;
mod skills;
mod starts;
mod steps;
mod subs;
mod sync;
mod tasks;
mod title_pill;
mod unwritable;
mod woken;
mod writer;
mod zone;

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

/// git 换文件是先删再写：正好那一下当成空的，等的地方接着等。
fn read(path: &Path) -> String {
    match std::fs::read_to_string(path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        text => text.unwrap(),
    }
}

/// 会话页左栏里第一个叫 `id` 的行的序号（序号按左栏的行数，仓库那一行、会话那一行都算）。
fn side_row(window: &gpui_kit::Window, id: &'static str) -> Option<usize> {
    (0..20usize).find(|at| window.try_find((id, *at)).is_some())
}

/// 会话页左栏里会话那些行的序号。
fn term_rows(window: &gpui_kit::Window) -> Vec<usize> {
    (0..20usize)
        .filter(|at| window.try_find(("hub-term", *at)).is_some())
        .collect()
}

/// 往测试的常驻进程的归档目录里放一条归档：盘上存的就是协议里的那一条，加一份画面。常驻进程启动时才
/// 读这个目录，要在开窗口之前放。`number` 是它在 `dir` 里是第几个会话，`ended` 是结束的时刻。
fn seed_archive(ui: &Ui, dir: &Path, number: u32, ended: u64) {
    let cwd = dir.to_string_lossy().into_owned();
    let key = match cfg!(windows) {
        true => fr_core::dir::windows_key(&cwd),
        false => cwd.clone(),
    };
    let folder = dir.file_name().unwrap_or_default().to_string_lossy();
    let info = fr_core::protocol::Archived {
        id: format!("{ended}-{folder}-{number}"),
        term: format!("{folder}-{number}"),
        key: fr_term::terminal::session_key(&key, number),
        cwd,
        name: format!("{folder} {number}"),
        created: ended.saturating_sub(60),
        ended,
        cols: 80,
        rows: 24,
        ..Default::default()
    };
    let root = ui.dir.join("kuaid-home/.kuai/archive");
    std::fs::create_dir_all(&root).unwrap();
    let text = serde_json::to_string(&info).unwrap();
    std::fs::write(root.join(format!("{}.json", info.id)), text).unwrap();
    std::fs::write(root.join(format!("{}.bin", info.id)), b"seed\r\n").unwrap();
}

/// 左栏第一个会话：右键「结束并删除」；问「还在运行」时确认。
async fn end_first_term(handle: AnyWindowHandle, cx: &mut TestAppContext) {
    let rows = in_window(cx, handle, |window, _| term_rows(window));
    let (index, before) = (*rows.first().expect("左栏里没有会话"), rows.len());
    end_from_menu(handle, index, cx).await;
    // shell 刚画完提示符时还算「运行中」，结束前先问一句
    cx.wait_for(handle, WAIT, move |window, _| {
        shown(window, "ok") || term_rows(window).len() < before
    })
    .await;
    if in_window(cx, handle, |window, _| shown(window, "ok")) {
        in_window(cx, handle, |window, cx| window.click("ok", cx));
    }
}

/// 左栏第 `row` 行的会话：右键菜单里点「结束并删除」。
async fn end_from_menu(handle: AnyWindowHandle, row: usize, cx: &mut TestAppContext) {
    in_window(cx, handle, |window, cx| {
        window.right_click(("hub-term", row), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "menu-rename"))
        .await;
    in_window(cx, handle, |window, cx| {
        click_label(window, "结束并删除", cx)
    });
}

/// 在显示着的仓库里新建一个终端会话（新建页上次选的是只开终端），等它出现在 kuaid 里、左栏里，返回
/// 它的编号。`button` 是右边空着时的那个「新建会话」。
async fn new_terminal(
    ui: &Ui,
    handle: AnyWindowHandle,
    button: &'static str,
    cx: &mut TestAppContext,
) -> String {
    cx.wait_for(handle, WAIT, move |window, _| shown(window, button))
        .await;
    in_window(cx, handle, |window, cx| window.click(button, cx));
    cx.wait_for(handle, WAIT, |window, _| shown(window, "new-begin"))
        .await;
    in_window(cx, handle, |window, cx| window.click("new-begin", cx));
    let (id, _) = first_terminal(ui, handle, cx).await;
    cx.wait_for(handle, WAIT, |window, _| {
        side_row(window, "hub-term").is_some()
    })
    .await;
    id
}

/// 主机菜单里叫 `name` 的在第几行（后面还写着系统、占用）。
fn host_row(window: &gpui_kit::Window, name: &str) -> Option<usize> {
    (0..20usize).find(|at| {
        let row = window.try_find(("host-row", *at));
        row.filter(|row| row.visible()).is_some_and(|row| {
            let label = row.label().unwrap_or_default();
            label.split('　').next() == Some(name)
        })
    })
}

/// 点主机菜单里叫 `name` 的。
fn click_host(window: &mut gpui_kit::Window, name: &str, cx: &mut gpui_kit::App) {
    let at = host_row(window, name).expect("菜单里没有这台主机");
    window.click(("host-row", at), cx);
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
async fn 断了重连_一写着连上就拿得到连接(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let (handle, _, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    in_window(cx, handle, |_, cx| cut(&app, cx));
    // 排着的事一件一件做，每做完一件看一眼：自己重连的那一头先知道连上了，登记这条连接排在后面
    let since = std::time::Instant::now();
    loop {
        let stepped = cx.executor().tick();
        let (status, live) = cx.update(|cx| {
            let app = app.read(cx);
            (app.status(LOCAL), app.live_conn(LOCAL).is_some())
        });
        let ready = matches!(status, ConnStatus::Ready(_));
        assert_eq!(ready, live, "写着连上了没有、拿不拿得到连接");
        if ready {
            break;
        }
        assert!(since.elapsed() < WAIT, "没有自己重连");
        if !stepped && !matches!(status, ConnStatus::Connecting) {
            // 等着重连的那几秒
            cx.executor().advance_clock(Duration::from_millis(100));
        }
        if !stepped {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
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

    // 通知是滑进来的：停稳了再点
    cx.wait_for(handle, WAIT, settled("undo-discard")).await;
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

    // 开在仓库里。界面接上这个终端、shell 起来了（画面上有了提示符）再打字：界面拿到编号之前打的
    // 字直接扔掉，kuaid 那边有了提示符不算数
    let (id, item) = first_terminal(&ui, handle, cx).await;
    let cwd = item["cwd"].as_str().unwrap_or_default().replace('\\', "/");
    let want = repo.to_string_lossy().replace('\\', "/");
    assert!(cwd.eq_ignore_ascii_case(&want), "{cwd} != {want}");
    cx.wait_for(handle, WAIT, |_, cx| {
        ws.read(cx).shown_term_id(cx).as_deref() == Some(id.as_str())
    })
    .await;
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

#[gpui_kit::test]
async fn 常驻进程里关掉_ai_工作时不睡眠_主机上跟着关(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| {
            ws.open_host_section(crate::manager::Section::Daemon, window, cx)
        })
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, "daemon-awake"))
        .await;
    let awake = |ui: &Ui| -> serde_json::Value {
        serde_json::from_str(&ui.kuai(&["awake", "status", "--json"])).unwrap()
    };
    assert_eq!(awake(&ui)["on"], true, "默认开");
    in_window(cx, handle, |window, cx| window.click("daemon-awake", cx));
    wait(cx, "主机上关了", |_| awake(&ui)["on"] == false).await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 常驻进程里关闭_一直关着_点启动才起来(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| {
            ws.open_host_section(crate::manager::Section::Daemon, window, cx)
        })
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, "daemon-close"))
        .await;
    // 重启：会话留着，断开一下自己接上
    in_window(cx, handle, |window, cx| window.click("daemon-restart", cx));
    let state = app.clone();
    wait(cx, "重启完", move |cx| {
        let app = state.read(cx);
        app.daemon_turn(LOCAL).is_none() && matches!(app.status(LOCAL), ConnStatus::Ready(_))
    })
    .await;
    cx.wait_for(handle, WAIT, |window, _| ready(window, "daemon-close"))
        .await;
    in_window(cx, handle, |window, cx| window.click("daemon-close", cx));
    cx.wait_for(handle, WAIT, |window, _| ready(window, "ok"))
        .await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    // 这一栏只剩「启动」；标题栏下面也有一条
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, "daemon-start") && ready(window, "conn-start")
    })
    .await;
    let state = app.clone();
    cx.read(|cx| assert!(state.read(cx).daemon_closed(LOCAL)));
    let off = ui.dir.join("kuaid-home/.kuai/run/closed");
    assert!(off.is_file());
    in_window(cx, handle, |window, cx| window.click("daemon-start", cx));
    cx.wait_for(handle, WAIT, |window, _| ready(window, "daemon-close"))
        .await;
    assert!(!off.exists());
    cx.read(|cx| assert!(!app.read(cx).daemon_closed(LOCAL)));
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 在别处关闭常驻进程_很快写明已关闭_在别处启动_跟着连上(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let (handle, _ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    let started = std::time::Instant::now();
    ui.kuai(&["daemon", "stop", "--yes"]);
    log::info!("Shutdown took {:?}", started.elapsed());
    cx.wait_for(handle, WAIT, |window, _| ready(window, "conn-start"))
        .await;
    log::info!("Marked as closed after {:?} total", started.elapsed());
    ui.kuai(&["daemon", "start"]);
    let state = app.clone();
    wait(cx, "连上", move |cx| {
        matches!(state.read(cx).status(LOCAL), ConnStatus::Ready(_))
    })
    .await;
    cx.wait_for(handle, WAIT, |window, _| !ready(window, "conn-start"))
        .await;
    cx.read(|cx| assert!(!app.read(cx).daemon_closed(LOCAL)));
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 设置里改休眠的闲置时长_关掉开关_主机上跟着改(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| {
            ws.open_settings_at(crate::settings_page::Page::Power, window, cx)
        })
    });
    let (switch, after) = ("setting-1-休眠闲置的 AI 会话", "setting-1-闲置时长");
    cx.wait_for(handle, WAIT, |window, _| ready(window, after))
        .await;
    let sleep = |ui: &Ui| -> serde_json::Value {
        serde_json::from_str(&ui.kuai(&["sleep", "status", "--json"])).unwrap()
    };
    let now = sleep(&ui);
    assert_eq!(
        (now["on"].as_bool(), now["after"].as_u64()),
        (Some(true), Some(360)),
        "默认开、6 小时"
    );
    in_window(cx, handle, |window, cx| window.click(after, cx));
    cx.wait_for(handle, WAIT, |window, _| {
        !window.find_all_by_label("1 小时").is_empty()
    })
    .await;
    in_window(cx, handle, |window, cx| click_label(window, "1 小时", cx));
    wait(cx, "主机上改成 1 小时", |_| {
        sleep(&ui)["after"] == 60
    })
    .await;
    in_window(cx, handle, |window, cx| window.click(switch, cx));
    wait(cx, "主机上关了", |_| sleep(&ui)["on"] == false).await;
    // 关着时不列时长
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, switch) && !shown(window, after)
    })
    .await;
    assert_eq!(sleep(&ui)["after"], 60, "关开关不改时长");
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 本地修改里写批注_改字_清单里复制出整理好的话_删掉(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let repo = changed_repo(&ui, "notes");
    let (handle, _) = open_changes(&ui, Ui::settings(), &repo, cx).await;
    in_window(cx, handle, |window, cx| {
        window.within("unstaged").click(FIRST_FILE, cx)
    });
    // 改动：块标题、删掉的 one（第 0、1 行）、加上的 two（第 2 行）
    let added = ("note-line", 2usize);
    cx.wait_for(handle, WAIT, |window, _| window.try_find(added).is_some())
        .await;
    // 悬停那一行才出按钮：先把鼠标移过去
    in_window(cx, handle, |window, cx| {
        let at = window.find(added).bounds().center();
        window.pointer_move(at, None, cx);
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, added))
        .await;
    in_window(cx, handle, |window, cx| {
        window.click(added, cx);
        window.input("改成", cx);
        // 在框里打空格是打字，不是暂存选中的行
        window.press("space", cx);
        window.input("从配置读", cx);
        window.click("note-save", cx);
    });
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("note-edit", 0usize)) && shown(window, "repo-notes-chip")
    })
    .await;
    let saved = ui.dir.join("settings.notes.json");
    assert!(read(&saved).contains("改成 从配置读"), "{}", read(&saved));

    // 改字：Ctrl+Enter 存
    in_window(cx, handle, |window, cx| {
        window.click(("note-edit", 0usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "note-save"))
        .await;
    in_window(cx, handle, |window, cx| {
        window.input("，默认 99", cx);
        window.press("ctrl-enter", cx);
    });
    cx.wait_for(handle, WAIT, |window, _| {
        !shown(window, "note-save") && shown(window, ("note-edit", 0usize))
    })
    .await;
    assert!(
        read(&saved).contains("改成 从配置读，默认 99\""),
        "{}",
        read(&saved)
    );

    // 清单里复制：整理好的一句话
    in_window(cx, handle, |window, cx| window.click("repo-notes-chip", cx));
    cx.wait_for(handle, WAIT, |window, _| shown(window, "notes-copy"))
        .await;
    in_window(cx, handle, |window, cx| window.click("notes-copy", cx));
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(
        copied.as_deref(),
        Some(
            "请按下面的批注修改（行号对应当前工作区）：\n\n1. a.txt:1\n   > two\n   改成 从配置读，默认 99"
        )
    );

    // 删掉：卡片和顶栏的「批注 1」都没了
    in_window(cx, handle, |window, cx| {
        window.click(("note-delete", 0usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        !shown(window, "repo-notes-chip") && window.try_find(("note-edit", 0usize)).is_none()
    })
    .await;
    assert!(!read(&saved).contains("从配置读"), "{}", read(&saved));
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 新建会话开在新工作树_结束时问删不删_删了分支还在(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "worktree");
    std::fs::write(repo.join(".gitignore"), ".env\n").unwrap();
    git(&repo, &["add", ".gitignore"]);
    git(&repo, &["commit", "-q", "-m", "ignore"]);
    std::fs::write(repo.join(".env"), "KEY=1").unwrap();
    let path = repo.to_string_lossy().into_owned();
    ui.kuai(&["worktree", "set", &path, "--copy", ".env"]);
    let mut settings = Ui::settings();
    // 命令提示符、sh 不把输入记进历史文件
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let mut view = HostView::default();
    view.form.preset = Some(String::new());
    settings.host_views.insert(LOCAL.to_string(), view);
    settings.layout.details_shown = true;
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;

    // 新建会话：在哪里工作选新工作树，填分支名
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.terminal_in_active(window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "overview-new-repo"))
        .await;
    in_window(cx, handle, |window, cx| {
        window.click("overview-new-repo", cx)
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "place-new"))
        .await;
    in_window(cx, handle, |window, cx| {
        window.click("place-new", cx);
        window.input("kuai/ui-test", cx);
    });
    in_window(cx, handle, |window, cx| window.click("new-begin", cx));

    // 开在新工作树里，被忽略的 .env 拷过去了
    let (_, item) = first_terminal(&ui, handle, cx).await;
    let tree = fr_core::worktree::default_path(&path, "kuai/ui-test");
    let cwd = item["cwd"].as_str().unwrap_or_default();
    assert!(fr_core::worktree::same_path(cwd, &tree), "{cwd} != {tree}");
    assert_eq!(read(&Path::new(&tree).join(".env")), "KEY=1");
    assert_eq!(item["made"]["branch"], "kuai/ui-test", "{item}");
    // 详情看的是这个工作树
    cx.wait_for(handle, WAIT, |window, _| {
        let branch = window.try_find("details-branch");
        branch.is_some_and(|row| row.label() == Some("kuai/ui-test"))
    })
    .await;

    // 结束：问删不删，删除。行的序号按左栏的行数（仓库那一行也算）
    let index = std::rc::Rc::new(std::cell::Cell::new(None));
    let found = index.clone();
    cx.wait_for(handle, WAIT, move |window, _| {
        found.set(term_rows(window).first().copied());
        found.get().is_some()
    })
    .await;
    end_from_menu(handle, index.get().unwrap_or_default(), cx).await;
    // shell 刚画完提示符时还算「运行中」，结束前先问一句
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "wt-remove") || shown(window, "ok")
    })
    .await;
    if in_window(cx, handle, |window, _| !shown(window, "wt-remove")) {
        in_window(cx, handle, |window, cx| window.click("ok", cx));
    }
    cx.wait_for(handle, WAIT, |window, _| shown(window, "wt-remove"))
        .await;
    in_window(cx, handle, |window, cx| window.click("wt-remove", cx));
    wait(cx, "工作树删了", |_| !Path::new(&tree).exists()).await;
    let branches = git(&repo, &["branch", "--list", "kuai/ui-test"]);
    assert!(branches.contains("kuai/ui-test"), "分支留着：{branches}");
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 右侧栏的改动_点标题折叠_记在设置里(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "fold");
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let mut view = HostView::default();
    view.form.preset = Some(String::new());
    settings.host_views.insert(LOCAL.to_string(), view);
    settings.layout.details_shown = true;
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.terminal_in_active(window, cx))
    });
    new_terminal(&ui, handle, "overview-new-repo", cx).await;
    let file = ("details-file", 0usize);
    let shut = |cx: &mut TestAppContext| {
        in_window(cx, handle, |_, cx| {
            let settings = &cx.global::<crate::windows::Shared>().app.read(cx).settings;
            settings.term_hub.shut_panels.clone()
        })
    };
    cx.wait_for(handle, WAIT, move |window, _| shown(window, file))
        .await;
    in_window(cx, handle, |window, cx| {
        window.click("details-fold-files", cx)
    });
    cx.wait_for(handle, WAIT, move |window, _| !shown(window, file))
        .await;
    assert_eq!(shut(cx), ["files"]);
    in_window(cx, handle, |window, cx| {
        window.click("details-fold-files", cx)
    });
    cx.wait_for(handle, WAIT, move |window, _| shown(window, file))
        .await;
    assert!(shut(cx).is_empty());
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 会话右键菜单_按组排_不列管仓库的项_普通终端没有休眠(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "menu");
    let mut settings = Ui::settings();
    // 命令提示符、sh 不把输入记进历史文件
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let mut view = HostView::default();
    view.form.preset = Some(String::new());
    settings.host_views.insert(LOCAL.to_string(), view);
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.terminal_in_active(window, cx))
    });
    new_terminal(&ui, handle, "overview-new-repo", cx).await;
    let row = in_window(cx, handle, |window, _| side_row(window, "hub-term"));
    let row = row.expect("左栏里没有会话");
    in_window(cx, handle, |window, cx| {
        window.right_click(("hub-term", row), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "menu-rename"))
        .await;
    // 菜单里的字，照画的先后
    let (labels, all) = in_window(cx, handle, |window, _| {
        let labels: Vec<String> = (window.elements().iter())
            .filter(|element| element.visible())
            .filter_map(|element| element.label().map(|label| label.to_string()))
            .collect();
        (labels, dump(window))
    });
    let at = |text: &str| labels.iter().position(|label| label == text);
    let order = [
        "打开仓库",
        "固定",
        "发送图片或文件…",
        "设为定时任务…",
        "重启",
        "归档",
        "结束并删除",
    ];
    let places: Vec<Option<usize>> = order.iter().map(|text| at(text)).collect();
    assert!(places.iter().all(Option::is_some), "{places:?}\n{all}");
    assert!(
        places.windows(2).all(|pair| pair[0] < pair[1]),
        "{places:?}"
    );
    // 管仓库的在仓库那一行；普通终端没有休眠这一组
    for gone in ["打开工作区", "添加到工作区", "休眠", "不自动休眠"] {
        assert!(at(gone).is_none(), "{gone}\n{all}");
    }
    assert!(
        !labels.iter().any(|label| label.contains("新建终端")),
        "{labels:?}"
    );
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 归档的会话不占左栏_在归档页里查看_后退_右键查看归档_删除(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "archive");
    let mut settings = Ui::settings();
    // 命令提示符、sh 不把输入记进历史文件
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let mut view = HostView::default();
    view.form.preset = Some(String::new());
    settings.host_views.insert(LOCAL.to_string(), view);
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;

    // 在这个仓库里开一个终端会话：左栏里有它的仓库，没有「已归档」
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.terminal_in_active(window, cx))
    });
    let id = new_terminal(&ui, handle, "overview-new-repo", cx).await;
    let (repo_row, archives) = in_window(cx, handle, |window, _| {
        let archives = window.try_find("overview-archives").is_some();
        (side_row(window, "hub-repo"), archives)
    });
    assert!(repo_row.is_some() && !archives, "{repo_row:?} {archives}");

    // 归档它（和右键「归档」是同一个请求）：会话和它的仓库都不在左栏了，顶上多了「已归档」
    ui.kuai(&["session", "archive", &id, "--yes"]);
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "overview-archives")
            && side_row(window, "hub-term").is_none()
            && side_row(window, "hub-repo").is_none()
    })
    .await;

    // 点「已归档」：右边是归档页，左边一组一条，旁边是那一条存下的画面
    in_window(cx, handle, |window, cx| {
        window.click("overview-archives", cx)
    });
    let first = ("archive-row", 0usize);
    cx.wait_for(handle, WAIT, move |window, _| {
        shown(window, ("archive-group", 0usize)) && shown(window, first)
    })
    .await;
    cx.wait_for(handle, WAIT, |window, _| shown(window, "archive-delete"))
        .await;
    assert!(!in_window(cx, handle, |window, _| shown(
        window,
        "archive-back"
    )));

    // 窗口窄了：整页看它；后退先回到列表，再回到会话
    cx.simulate_window_resize(handle, size(px(900.), px(700.)));
    cx.wait_for(handle, WAIT, |window, _| shown(window, "archive-back"))
        .await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.go_back(window, cx))
    });
    cx.wait_for(handle, WAIT, move |window, _| {
        shown(window, first) && window.try_find("archive-back").is_none()
    })
    .await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.go_back(window, cx))
    });
    cx.wait_for(handle, WAIT, move |window, _| {
        window.try_find(first).is_none() && shown(window, "overview-new-empty")
    })
    .await;

    // 再开一个会话：仓库回到左栏。右键它那一行「查看归档」，到归档页
    new_terminal(&ui, handle, "overview-new-empty", cx).await;
    let repo_row = in_window(cx, handle, |window, _| side_row(window, "hub-repo"));
    let repo_row = repo_row.expect("新开的会话的仓库不在左栏里");
    in_window(cx, handle, |window, cx| {
        window.right_click(("hub-repo", repo_row), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "menu-archives"))
        .await;
    in_window(cx, handle, |window, cx| window.click("menu-archives", cx));
    cx.wait_for(handle, WAIT, move |window, _| shown(window, first))
        .await;
    // 这一组的头露在滚动区里：页面是刚建的，滚到它时不能滚过头
    let (head, area) = in_window(cx, handle, |window, _| {
        let head = window.find(("archive-group", 0usize)).bounds();
        (head, window.find("archive-groups").bounds())
    });
    assert!(
        head.top() >= area.top() && head.bottom() <= area.bottom(),
        "组头 {head:?} 不在滚动区 {area:?} 里"
    );

    // 点开，「删除…」，确认后这一条没了，主机上也没了
    in_window(cx, handle, |window, cx| window.click(first, cx));
    cx.wait_for(handle, WAIT, |window, _| shown(window, "archive-delete"))
        .await;
    in_window(cx, handle, |window, cx| window.click("archive-delete", cx));
    cx.wait_for(handle, WAIT, |window, _| shown(window, "ok"))
        .await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    cx.wait_for(handle, WAIT, move |window, _| {
        window.try_find(first).is_none()
    })
    .await;
    let left: serde_json::Value =
        serde_json::from_str(&ui.kuai(&["archive", "list", "--json"])).unwrap();
    assert_eq!(left["items"].as_array().map(Vec::len), Some(0), "{left}");
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 归档多得要滚动_右键查看归档_那一组贴着滚动区的顶(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "reveal");
    // 三组归档：最近的一组是别的目录的（排最前），中间是这个仓库的，最后一组比滚动区还高
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let (newer, older) = (ui.dir.join("newer"), ui.dir.join("older"));
    for n in 0..12u32 {
        seed_archive(&ui, &newer, n + 1, now - 60 - u64::from(n));
    }
    for n in 0..3u32 {
        seed_archive(&ui, &repo, n + 2, now - 3600 - u64::from(n));
    }
    for n in 0..30u32 {
        seed_archive(&ui, &older, n + 1, now - 86400 - u64::from(n));
    }
    let mut settings = Ui::settings();
    // 命令提示符、sh 不把输入记进历史文件
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let mut view = HostView::default();
    view.form.preset = Some(String::new());
    settings.host_views.insert(LOCAL.to_string(), view);
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;

    // 仓库里开一个会话，它那一行才在左栏里。右键「查看归档」
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.terminal_in_active(window, cx))
    });
    new_terminal(&ui, handle, "overview-new-repo", cx).await;
    let repo_row = in_window(cx, handle, |window, _| side_row(window, "hub-repo"));
    let repo_row = repo_row.expect("仓库不在左栏里");
    in_window(cx, handle, |window, cx| {
        window.right_click(("hub-repo", repo_row), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "menu-archives"))
        .await;
    in_window(cx, handle, |window, cx| window.click("menu-archives", cx));

    // 归档页是刚建的。它那一组（第二组）的头贴着滚动区的顶：没滚过头，也没停在第一组上
    let group = ("archive-group", 1usize);
    cx.wait_for(handle, WAIT, move |window, _| shown(window, group))
        .await;
    let (head, area) = in_window(cx, handle, |window, _| {
        let head = window.find(group).bounds();
        (head, window.find("archive-groups").bounds())
    });
    let gap = f32::from(head.top() - area.top());
    assert!(
        (0. ..=2.).contains(&gap),
        "组头 {head:?} 没贴着滚动区 {area:?} 的顶"
    );
    ui.finish(cx);
}

/// 一条 Claude Code 终端的归档：存下的画面是 `dump`，从预设 `start` 开的，会话号 `session`。
fn seed_claude_archive(ui: &Ui, dir: &Path, number: u32, ended: u64, dump: &[u8], start: &str) {
    seed_archive(ui, dir, number, ended);
    let folder = dir.file_name().unwrap_or_default().to_string_lossy();
    let root = ui.dir.join("kuaid-home/.kuai/archive");
    let id = format!("{ended}-{folder}-{number}");
    let path = root.join(format!("{id}.json"));
    let mut info: fr_core::protocol::Archived =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    info.program = "claude".into();
    info.resume = Some(format!("49fe8e84-b38b-4794-9ba4-5e4da514d63{number}"));
    info.start = Some(fr_core::protocol::SessionStart {
        name: "Claude B".into(),
        command: start.into(),
        ..Default::default()
    });
    std::fs::write(&path, serde_json::to_string(&info).unwrap()).unwrap();
    std::fs::write(root.join(format!("{id}.bin")), dump).unwrap();
}

#[gpui_kit::test]
async fn 归档的全屏_claude_code_盖上它存的对话_主屏的照选的展示_能切换(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "cover");
    // 开它的预设换了配置目录（副号）：对话记录在那里
    let config = ui.dir.join("claude-b");
    let start = format!(
        "CLAUDE_CONFIG_DIR={} claude",
        config.to_string_lossy().replace('\\', "/")
    );
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    for number in [1u32, 2] {
        seed_claude_transcript(
            &config,
            &format!("49fe8e84-b38b-4794-9ba4-5e4da514d63{number}"),
        );
    }
    // 1 号全屏（备用屏上只剩最后一屏），2 号在主屏、往回翻的记录都在
    let full = b"history\r\n\x1b[?1049h\x1b[H\xe2\x9d\xaf last screen";
    seed_claude_archive(&ui, &repo, 1, now - 60, full, &start);
    seed_claude_archive(&ui, &repo, 2, now - 120, b"one\r\ntwo\r\n", &start);
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;

    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "overview-archives"))
        .await;
    in_window(cx, handle, |window, cx| {
        window.click("overview-archives", cx)
    });
    for row in 0..2usize {
        let item = ("archive-row", row);
        cx.wait_for(handle, WAIT, move |window, _| shown(window, item))
            .await;
        in_window(cx, handle, |window, cx| window.click(item, cx));
        let wanted = ws.clone();
        cx.wait_for(handle, WAIT, move |_, cx| {
            wanted.read(cx).shown_archive_cover(cx).is_some()
        })
        .await;
        let (id, _) = in_window(cx, handle, |_, cx| ws.read(cx).shown_archive_cover(cx)).unwrap();
        if id.ends_with("-1") {
            // 读到对话以后才盖上
            let wanted = ws.clone();
            cx.wait_for(handle, WAIT, move |_, cx| {
                wanted
                    .read(cx)
                    .shown_archive_cover(cx)
                    .is_some_and(|(_, covered)| covered)
            })
            .await;
            // 只剩最后一屏：没得切
            assert!(!in_window(cx, handle, |window, _| shown(
                window,
                "archive-talk"
            )));
        } else {
            cx.executor().timer(Duration::from_millis(500)).await;
            let shown = in_window(cx, handle, |_, cx| ws.read(cx).shown_archive_cover(cx));
            assert_eq!(shown, Some((id, false)), "设置是看终端：主屏的显示画面");
            // 顶栏切到对话：读到了盖上；再切回来揭掉
            for covered in [true, false] {
                in_window(cx, handle, |window, cx| window.click("archive-talk", cx));
                let wanted = ws.clone();
                cx.wait_for(handle, WAIT, move |_, cx| {
                    wanted
                        .read(cx)
                        .shown_archive_cover(cx)
                        .is_some_and(|(_, now)| now == covered)
                })
                .await;
            }
        }
    }
    ui.finish(cx);
}

/// 写一份 Claude Code 的对话记录（配置目录 `config` 里会话 `session` 的）。
fn seed_claude_transcript(config: &Path, session: &str) {
    let projects = config.join("projects/x");
    std::fs::create_dir_all(&projects).unwrap();
    let lines = [
        serde_json::json!({"type": "user", "uuid": "u1", "message": {"role": "user", "content": "看看测试"}, "timestamp": "2026-12-15T01:00:00Z"}),
        serde_json::json!({"type": "assistant", "uuid": "a1", "message": {"id": "m1", "content": [{"type": "text", "text": "全部通过"}]}, "timestamp": "2026-12-15T01:00:05Z"}),
    ];
    let text: Vec<String> = lines.iter().map(|line| line.to_string()).collect();
    std::fs::write(projects.join(format!("{session}.jsonl")), text.join("\n")).unwrap();
}

/// 主机上几个休眠的终端（编号 `t<序号>`），都是全屏的 Claude Code（备用屏上只剩最后一屏），对话在它的
/// 配置目录里。
fn seed_asleep(ui: &Ui, repo: &Path, numbers: &[u32]) {
    let config = ui.dir.join("claude-b");
    let cwd = repo.to_string_lossy().into_owned();
    let key = match cfg!(windows) {
        true => fr_core::dir::windows_key(&cwd),
        false => cwd.clone(),
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let dir = ui.dir.join("kuaid-home/.kuai/asleep");
    std::fs::create_dir_all(&dir).unwrap();
    for &number in numbers {
        let session = format!("49fe8e84-b38b-4794-9ba4-5e4da514d63{number}");
        seed_claude_transcript(&config, &session);
        let command = format!(
            "CLAUDE_CONFIG_DIR={} claude --resume {session}",
            config.to_string_lossy().replace('\\', "/")
        );
        let stored = serde_json::json!({
            "id": format!("t{number}"),
            "key": fr_term::terminal::session_key(&key, number),
            "cwd": cwd,
            "created": now - 600,
            "cols": 80,
            "rows": 24,
            "plan": {
                "program": "claude",
                "resume": session,
                "command": command,
                "reason": "idle",
                "at": now - 60,
            },
        });
        std::fs::write(dir.join(format!("t{number}.json")), stored.to_string()).unwrap();
        let dump = b"history\r\n\x1b[?1049h\x1b[H\xe2\x9d\xaf last screen";
        std::fs::write(dir.join(format!("t{number}.bin")), dump).unwrap();
    }
}

#[gpui_kit::test]
async fn 休眠的全屏_claude_code_会话页和并排的每一格都盖上它存的对话(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "slept");
    seed_asleep(&ui, &repo, &[1, 2]);
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;

    // 会话页选中第一个：读到对话就盖上
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    let wanted = ws.clone();
    cx.wait_for(handle, WAIT, move |_, cx| {
        wanted.read(cx).shown_covers(cx) == [true]
    })
    .await;

    // 两个并排：每一格都盖上
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.split_listed(window, cx))
    });
    let wanted = ws.clone();
    cx.wait_for(handle, WAIT, move |_, cx| {
        wanted.read(cx).shown_covers(cx) == [true, true]
    })
    .await;

    // 右键休眠的会话：休眠那一组是「继续」「不自动休眠」，没有「休眠」（不点「继续」：会起真的程序）
    let row = in_window(cx, handle, |window, _| side_row(window, "hub-term"));
    in_window(cx, handle, |window, cx| {
        window.right_click(("hub-term", row.expect("左栏里没有会话")), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "menu-rename"))
        .await;
    let labels: Vec<String> = in_window(cx, handle, |window, _| {
        (window.elements().iter())
            .filter(|element| element.visible())
            .filter_map(|element| element.label().map(|label| label.to_string()))
            .collect()
    });
    let has = |text: &str| labels.iter().any(|label| label == text);
    assert!(
        has("继续") && has("不自动休眠") && !has("休眠"),
        "{labels:?}"
    );
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 休眠的主屏_claude_code_照选的展示_顶栏能切换(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "slept-main");
    let config = ui.dir.join("claude-b");
    let cwd = repo.to_string_lossy().into_owned();
    let key = match cfg!(windows) {
        true => fr_core::dir::windows_key(&cwd),
        false => cwd.clone(),
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    // 主机上一个休眠的终端：主屏上的 Claude Code，往回翻的记录都在
    let dir = ui.dir.join("kuaid-home/.kuai/asleep");
    std::fs::create_dir_all(&dir).unwrap();
    let session = "49fe8e84-b38b-4794-9ba4-5e4da514d631";
    seed_claude_transcript(&config, session);
    let command = format!(
        "CLAUDE_CONFIG_DIR={} claude --resume {session}",
        config.to_string_lossy().replace('\\', "/")
    );
    let stored = serde_json::json!({
        "id": "t1",
        "key": fr_term::terminal::session_key(&key, 1),
        "cwd": cwd,
        "created": now - 600,
        "cols": 80,
        "rows": 24,
        "plan": {
            "program": "claude",
            "resume": session,
            "command": command,
            "reason": "idle",
            "at": now - 60,
        },
    });
    std::fs::write(dir.join("t1.json"), stored.to_string()).unwrap();
    std::fs::write(dir.join("t1.bin"), b"one\r\ntwo\r\n").unwrap();
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;

    // 设置是看终端：显示存下的画面，顶栏有切换
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "hub-talk"))
        .await;
    cx.executor().timer(Duration::from_millis(500)).await;
    let covers = in_window(cx, handle, |_, cx| ws.read(cx).shown_covers(cx));
    assert_eq!(covers, [false], "选的是看终端：不盖对话");
    // 切到对话：读到了盖上；再切回来揭掉
    for covered in [true, false] {
        in_window(cx, handle, |window, cx| window.click("hub-talk", cx));
        let wanted = ws.clone();
        cx.wait_for(handle, WAIT, move |_, cx| {
            wanted.read(cx).shown_covers(cx) == [covered]
        })
        .await;
    }
    ui.finish(cx);
}

/// 测试用的 kuaid：拷成别的名字当替身。
fn own_kuaid(ui: &Ui) -> PathBuf {
    (std::fs::read_dir(ui.dir.join("bin")).unwrap().flatten())
        .map(|triple| {
            triple
                .path()
                .join(if cfg!(windows) { "kuaid.exe" } else { "kuaid" })
        })
        .find(|path| path.is_file())
        .expect("测试的 kuaid")
}

/// 假的 Claude Code：kuaid 的调试版拷成 `claude`，运行 `claude fake-claude`（见 kuaid 的
/// `native::fake`）。配置目录指到测试目录里。返回启动它的命令行和它的配置目录。
fn fake_claude(ui: &Ui) -> (String, PathBuf) {
    let dir = ui.dir.join("fake-claude");
    let config = dir.join("config");
    std::fs::create_dir_all(&config).unwrap();
    let exe = dir.join(if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    });
    std::fs::copy(own_kuaid(ui), &exe).unwrap();
    let settings = dir.join("settings.json");
    let text = serde_json::json!({"env": {"CLAUDE_CONFIG_DIR": config}});
    std::fs::write(&settings, text.to_string()).unwrap();
    let command = format!(
        "{} fake-claude --settings {}",
        exe.display(),
        settings.display()
    );
    (command, config)
}

/// 假 Claude Code 存的记录里有没有这段字。
fn fake_recorded(config: &Path, text: &str) -> bool {
    let Ok(projects) = std::fs::read_dir(config.join("projects")) else {
        return false;
    };
    (projects.flatten())
        .filter_map(|project| std::fs::read_dir(project.path()).ok())
        .flat_map(|files| files.flatten())
        .filter(|file| file.path().is_file())
        .any(|file| read(&file.path()).contains(text))
}

#[gpui_kit::test]
async fn 终端里的_claude_code_切换成对话_在对话里发话_再切回终端(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "talk");
    let (command, config) = fake_claude(&ui);
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;

    // 主机上开一个终端，里面跑着（假的）Claude Code
    let cwd = repo.to_string_lossy().into_owned();
    let mut args = vec!["session", "new", "--cwd", &cwd, "-q", "--"];
    args.extend(command.split(' '));
    ui.kuai(&args);
    let (id, _) = first_terminal(&ui, handle, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    cx.wait_for(handle, WAIT, |_, cx| {
        ws.read(cx).shown_term_id(cx).as_deref() == Some(id.as_str())
    })
    .await;

    // kuaid 认出它连着对话（认不出时把它看到的打出来）
    let mut seen = String::new();
    for _ in 0..150 {
        seen = ui.kuai(&["api", "talk.inspect", "{}"]);
        if seen.contains("\"bound\": \"bound\"") {
            break;
        }
        cx.executor().timer(Duration::from_millis(100)).await;
    }
    assert!(
        seen.contains("\"bound\": \"bound\""),
        "kuaid 没认出终端里的程序：{seen}\n{}",
        ui.kuai(&["session", "capture", &id, "-n", "30"])
    );
    // 顶栏出现切换。默认显示终端
    cx.wait_for(handle, WAIT, |window, _| shown(window, "hub-talk"))
        .await;
    assert!(!in_window(cx, handle, |_, cx| ws.read(cx).chat_shown(cx)));

    // 切到对话，光标在输入框里：发一句，程序收到、回了
    in_window(cx, handle, |window, cx| window.click("hub-talk", cx));
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).chat_shown(cx))
        .await;
    in_window(cx, handle, |window, cx| {
        window.input("kuai-talk-test", cx);
        window.press("enter", cx);
    });
    wait(cx, "假 Claude Code 收到对话里发的话", |_| {
        fake_recorded(&config, "收到：kuai-talk-test")
    })
    .await;

    // 切回终端：同一个终端，画面上是程序自己的界面
    in_window(cx, handle, |window, cx| window.click("hub-talk", cx));
    cx.wait_for(handle, WAIT, |_, cx| !ws.read(cx).chat_shown(cx))
        .await;
    assert_eq!(
        in_window(cx, handle, |_, cx| ws.read(cx).shown_term_id(cx)).as_deref(),
        Some(id.as_str())
    );
    let screen = ui.kuai(&["session", "capture", &id, "-n", "50"]);
    assert!(screen.contains("kuai-talk-test"), "{screen}");
    ui.kuai(&["session", "close", &id, "-y"]);
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 新建对话开的是终端里的_claude_code_先显示对话_能切到终端(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "born");
    let (command, config) = fake_claude(&ui);
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    // 后面要看待查看的提醒（默认不开）
    settings.notify_terminal_stopped = true;
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;

    // 主机上新建对话（`chat.open`）：选了模型、模式，带着第一句话。回的是终端的编号
    let cwd = repo.to_string_lossy().into_owned();
    let open = serde_json::json!({
        "agent": "claude",
        "command": command,
        "key": fr_core::task::term_key(&cwd, 1),
        "cwd": cwd,
        "model": "sonnet",
        "mode": "plan",
        "text": "kuai-born-test",
    });
    let opened = ui.kuai(&["api", "chat.open", &open.to_string()]);
    let opened: serde_json::Value = serde_json::from_str(&opened).unwrap();
    let id = opened["id"].as_str().unwrap().to_string();
    assert!(id.starts_with('t'), "{opened}");
    let (listed, item) = first_terminal(&ui, handle, cx).await;
    assert_eq!(listed, id);
    assert_eq!(item["start"]["chat"], true, "{item}");
    let started = item["start"]["command"].as_str().unwrap_or_default();
    assert!(
        started.ends_with("--permission-mode plan --model sonnet"),
        "{started}"
    );

    // 会话页显示它：设置是先显示终端，这一个是「新建对话」开的，显示对话
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    cx.wait_for(handle, WAIT, |_, cx| {
        ws.read(cx).shown_term_id(cx).as_deref() == Some(id.as_str())
    })
    .await;
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).chat_shown(cx))
        .await;
    // 第一句话交给了程序，照选的模型答了
    wait(cx, "假 Claude Code 收到第一句话", |_| {
        fake_recorded(&config, "收到：kuai-born-test")
    })
    .await;
    assert!(fake_recorded(&config, "claude-fake-sonnet"));

    // 在对话里再发一句
    cx.wait_for(handle, WAIT, |window, _| shown(window, "hub-talk"))
        .await;
    in_window(cx, handle, |window, cx| {
        window.click("hub-talk", cx);
    });
    cx.wait_for(handle, WAIT, |_, cx| !ws.read(cx).chat_shown(cx))
        .await;
    in_window(cx, handle, |window, cx| window.click("hub-talk", cx));
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).chat_shown(cx))
        .await;
    in_window(cx, handle, |window, cx| {
        window.input("kuai-born-more", cx);
        window.press("enter", cx);
    });
    wait(cx, "假 Claude Code 收到对话里发的话", |_| {
        fake_recorded(&config, "收到：kuai-born-more")
    })
    .await;
    // 窗口不在前台：答完弹一条提醒，压着卡片右下角的按钮。回到前台就看着这个会话了，马上收起（不等它自己
    // 几秒后收）
    cx.wait_for(handle, WAIT, |window, _| shown(window, "terminal-go"))
        .await;
    in_window(cx, handle, |window, _| window.activate_window());
    cx.wait_for(handle, Duration::from_millis(500), |window, _| {
        !shown(window, "terminal-go")
    })
    .await;

    // 思考深度的面板：几档排成一行，点一档就换，只管这个会话
    let ask = serde_json::json!({"id": id, "text": "/effort", "images": []});
    for _ in 0..100 {
        let seen = ui.kuai(&["api", "talk.inspect", "{}"]);
        if seen.contains("\"status\": \"idle\"") {
            break;
        }
        cx.executor().timer(Duration::from_millis(100)).await;
    }
    ui.kuai(&["api", "chat.send", &ask.to_string()]);
    cx.wait_for(handle, WAIT, |window, _| {
        side_row(window, "chat-ask-level").is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("chat-ask-level", 0usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        side_row(window, "chat-ask-level").is_none()
    })
    .await;
    let screen = ui.kuai(&["session", "capture", &id, "--area", "screen"]);
    assert!(
        screen.contains("Set effort level to low (this session only)"),
        "{screen}"
    );
    // 模型带着说明：一行一项
    let ask = serde_json::json!({"id": id, "text": "/model", "images": []});
    ui.kuai(&["api", "chat.send", &ask.to_string()]);
    cx.wait_for(handle, WAIT, |window, _| {
        side_row(window, "chat-ask-option").is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("chat-ask-cancel", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        side_row(window, "chat-ask-option").is_none()
    })
    .await;

    // 对话里答不了的框：放终端里那块画面，照着按键
    let ask = serde_json::json!({"id": id, "text": "/mobile", "images": []});
    ui.kuai(&["api", "chat.send", &ask.to_string()]);
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "chat-pad") && shown(window, "chat-ask-terminal")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("chat-key-esc", cx));
    cx.wait_for(handle, WAIT, |window, _| !shown(window, "chat-pad"))
        .await;
    // 点画面，键盘归它；关了回到输入框
    ui.kuai(&["api", "chat.send", &ask.to_string()]);
    cx.wait_for(handle, WAIT, |window, _| shown(window, "chat-pad"))
        .await;
    in_window(cx, handle, |window, cx| {
        window.click("chat-pad", cx);
        window.press("escape", cx);
    });
    cx.wait_for(handle, WAIT, |window, _| !shown(window, "chat-pad"))
        .await;

    // 切到终端：同一个会话，画面上是程序自己的界面。两种显示都能转交
    cx.wait_for(handle, WAIT, |window, _| shown(window, "hub-handoff"))
        .await;
    in_window(cx, handle, |window, cx| window.click("hub-talk", cx));
    cx.wait_for(handle, WAIT, |_, cx| !ws.read(cx).chat_shown(cx))
        .await;
    cx.wait_for(handle, WAIT, |window, _| shown(window, "hub-handoff"))
        .await;
    // 连着对话的终端，命令行默认读对话；给了 --area 才读画面
    let screen = ui.kuai(&["session", "capture", &id, "--area", "screen"]);
    assert!(
        screen.contains("kuai-born-test") && screen.contains("plan mode on"),
        "{screen}"
    );
    ui.kuai(&["session", "close", &id, "-y"]);
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 结束仓库里最后一个会话_右边换到别处的会话_都结束了回到空页(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "last");
    let mut settings = Ui::settings();
    // 命令提示符、sh 不把输入记进历史文件
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let mut view = HostView::default();
    view.form.preset = Some(String::new());
    settings.host_views.insert(LOCAL.to_string(), view);
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;

    // 仓库里开一个会话；再开一个不绑仓库的（kuaid 挑的 shell，不往里打字），它排在左栏最下面
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.terminal_in_active(window, cx))
    });
    let mine = new_terminal(&ui, handle, "overview-new-repo", cx).await;
    let scratch = ui.dir.join("kuaid-home/.kuai/sessions/scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    ui.kuai(&["session", "new", "--cwd", &scratch.to_string_lossy()]);
    let listed: serde_json::Value =
        serde_json::from_str(&ui.kuai(&["session", "list", "--json"])).unwrap();
    let other = (listed["items"].as_array().into_iter().flatten())
        .filter_map(|item| item["term"].as_str())
        .find(|term| *term != mine)
        .unwrap_or_else(|| panic!("没有第二个会话：{listed}"))
        .to_string();
    cx.wait_for(handle, WAIT, |window, cx| {
        term_rows(window).len() == 2
            && ws.read(cx).shown_term_id(cx).as_deref() == Some(mine.as_str())
    })
    .await;

    // 结束仓库里那个会话：仓库里没有别的会话，右边换到不绑仓库的那个，仓库不在左栏了
    end_first_term(handle, cx).await;
    cx.wait_for(handle, WAIT, |window, cx| {
        ws.read(cx).shown_term_id(cx).as_deref() == Some(other.as_str())
            && side_row(window, "hub-repo").is_none()
            && term_rows(window).len() == 1
    })
    .await;

    // 再结束这一个：一个会话都没有了，右边是空着时的「新建会话」，不停在哪个仓库的空页上
    end_first_term(handle, cx).await;
    cx.wait_for(handle, WAIT, |window, _| {
        term_rows(window).is_empty()
            && shown(window, "overview-new-empty")
            && window.try_find("overview-new-repo").is_none()
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 换到别的主机再换回来_回到原来的会话和页面(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "place");
    let mut settings = Ui::settings();
    // 命令提示符、sh 不把输入记进历史文件
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let mut view = HostView::default();
    view.form.preset = Some(String::new());
    settings.host_views.insert(LOCAL.to_string(), view);
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;

    // 另一台主机：停用着，换过去不会去连
    let other_host = ui.idle_host();
    cx.wait_for(handle, WAIT, |_, cx| {
        ws.read(cx).knows_host(&other_host, cx)
    })
    .await;

    // 仓库里开一个会话；再开一个不绑仓库的，它排在左栏最下面。默认显示的是仓库里那个
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.terminal_in_active(window, cx))
    });
    let mine = new_terminal(&ui, handle, "overview-new-repo", cx).await;
    let scratch = ui.dir.join("kuaid-home/.kuai/sessions/scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    ui.kuai(&["session", "new", "--cwd", &scratch.to_string_lossy()]);
    let listed: serde_json::Value =
        serde_json::from_str(&ui.kuai(&["session", "list", "--json"])).unwrap();
    let last = (listed["items"].as_array().into_iter().flatten())
        .filter_map(|item| item["term"].as_str())
        .find(|term| *term != mine)
        .unwrap_or_else(|| panic!("没有第二个会话：{listed}"))
        .to_string();
    cx.wait_for(handle, WAIT, |window, cx| {
        term_rows(window).len() == 2
            && ws.read(cx).shown_term_id(cx).as_deref() == Some(mine.as_str())
    })
    .await;

    // 点左栏最下面那个会话：右边换成它
    let row = in_window(cx, handle, |window, _| term_rows(window));
    let row = *row.last().expect("左栏里没有会话");
    in_window(cx, handle, |window, cx| window.click(("hub-term", row), cx));
    cx.wait_for(handle, WAIT, |_, cx| {
        ws.read(cx).shown_term_id(cx).as_deref() == Some(last.as_str())
    })
    .await;

    // 换到另一台（上面没有会话），再换回来：还是刚才那个会话，不是第一个
    let hop = |cx: &mut TestAppContext, to: &str| {
        let to = to.to_string();
        in_window(cx, handle, |window, cx| {
            ws.update(cx, |ws, cx| ws.set_host(to, window, cx))
        });
    };
    hop(cx, &other_host);
    cx.wait_for(handle, WAIT, |window, cx| {
        let ws = ws.read(cx);
        ws.host_id() != LOCAL && ws.shown_term_id(cx).is_none() && term_rows(window).is_empty()
    })
    .await;
    assert_eq!(cx.read(|cx| ws.read(cx).front_page(cx)), "sessions");
    hop(cx, LOCAL);
    cx.wait_for(handle, WAIT, |window, cx| {
        term_rows(window).len() == 2
            && ws.read(cx).shown_term_id(cx).as_deref() == Some(last.as_str())
    })
    .await;

    // 在仓库的 Git 页上换走再换回来：回到 Git 页；文件页同样
    for (files, page) in [(false, "git"), (true, "files")] {
        in_window(cx, handle, |window, cx| {
            ws.update(cx, |ws, cx| ws.show_side(files, window, cx))
        });
        cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).front_page(cx) == page)
            .await;
        hop(cx, &other_host);
        // 没看过那台的仓库页：它上次在会话页
        cx.wait_for(handle, WAIT, |_, cx| {
            let ws = ws.read(cx);
            ws.host_id() != LOCAL && ws.front_page(cx) == "sessions"
        })
        .await;
        hop(cx, LOCAL);
        cx.wait_for(handle, WAIT, |_, cx| {
            let ws = ws.read(cx);
            ws.host_id() == LOCAL && ws.front_page(cx) == page
        })
        .await;
    }

    // 没登记的仓库（只开了标签页，像从会话的目录打开的）同样回得来
    let loose = ui.git_repo("loose", &[]);
    let loose = fr_ui::settings::RepoEntry {
        server: None,
        path: loose.to_string_lossy().replace('\\', "/"),
    };
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| {
            ws.show_side(false, window, cx);
            ws.open(loose.clone(), window, cx)
        })
    });
    let on_loose = |ws: &Workspace, cx: &gpui_kit::App| {
        ws.front_page(cx) == "git"
            && (ws.front_repo_path()).is_some_and(|path| path.ends_with("/loose"))
    };
    cx.wait_for(handle, WAIT, |_, cx| on_loose(ws.read(cx), cx))
        .await;
    hop(cx, &other_host);
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).host_id() != LOCAL)
        .await;
    hop(cx, LOCAL);
    cx.wait_for(handle, WAIT, |_, cx| {
        let ws = ws.read(cx);
        ws.host_id() == LOCAL && on_loose(ws, cx)
    })
    .await;

    // 定时任务页打开着一个任务的详情：回来还是它的详情，不是任务卡片。任务手动运行，不会自己跑
    let task = ui.kuai(&[
        "task", "add", "--name", "nightly", "--preset", "claude", "--prompt", "hi", "--repo", "-",
        "-q",
    ]);
    let task = task.trim().to_string();
    assert!(!task.is_empty(), "没建出任务");
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).knows_task(&task, cx))
        .await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.select_task(&task, window, cx))
    });
    let on_task = |ws: &Workspace, cx: &gpui_kit::App| {
        ws.front_page(cx) == "tasks" && ws.selected_task(cx).as_deref() == Some(task.as_str())
    };
    cx.wait_for(handle, WAIT, |_, cx| on_task(ws.read(cx), cx))
        .await;
    hop(cx, &other_host);
    cx.wait_for(handle, WAIT, |_, cx| {
        let ws = ws.read(cx);
        ws.host_id() != LOCAL && ws.selected_task(cx).is_none()
    })
    .await;
    hop(cx, LOCAL);
    cx.wait_for(handle, WAIT, |_, cx| {
        let ws = ws.read(cx);
        ws.host_id() == LOCAL && on_task(ws, cx)
    })
    .await;
    // 画过几帧还在：没被「任务不在了」那一处清掉
    for _ in 0..3 {
        cx.executor().timer(Duration::from_millis(100)).await;
        in_window(cx, handle, |window, cx| window.render_frame(cx));
    }
    assert!(cx.read(|cx| on_task(ws.read(cx), cx)), "任务详情没留住");

    // 回到会话页：显示的还是之前选的那个会话
    hop(cx, LOCAL);
    cx.wait_for(handle, WAIT, |_, cx| {
        let ws = ws.read(cx);
        ws.front_page(cx) == "sessions" && ws.shown_term_id(cx).as_deref() == Some(last.as_str())
    })
    .await;
    ui.finish(cx);
}

/// 主机上装着的、随 Kuai 提供的插件。
fn plugins(ui: &Ui) -> fr_core::plugins::Plugins {
    serde_json::from_str(&ui.kuai(&["plugin", "list", "--json"])).unwrap()
}

/// 主机上叫 `name` 的插件；没装是 None。
fn plugin_of(ui: &Ui, name: &str) -> Option<fr_core::plugins::Plugin> {
    let mut all = plugins(ui).plugins.into_iter();
    all.find(|plugin| plugin.name == name)
}

/// 「插件」页里 `name` 是第几行。
fn plugin_row(ui: &Ui, name: &str) -> usize {
    let rows = plugins(ui).view().rows;
    rows.iter().position(|row| row.name == name).unwrap()
}

/// 「插件」页第 `row` 行的名字；没有这一行是空的。
fn plugin_at(window: &gpui_kit::Window, row: usize) -> String {
    let name = window.try_find(("plugin-name", row));
    let name = name.and_then(|name| name.label().map(|label| label.to_string()));
    name.unwrap_or_default()
}

/// 另装的一份插件的来源目录：清单照抄 Claude Code 那一份，换个名字，运行的是测试的 kuaid 里那一份实现。
fn alt_plugin(ui: &Ui) -> PathBuf {
    let kuaid = (std::fs::read_dir(ui.dir.join("bin")).unwrap().flatten())
        .map(|triple| {
            triple
                .path()
                .join(if cfg!(windows) { "kuaid.exe" } else { "kuaid" })
        })
        .find(|path| path.is_file())
        .expect("测试的 kuaid");
    let dir = ui.dir.join("alt-src");
    std::fs::create_dir_all(&dir).unwrap();
    let head = format!(
        "name = \"claude-alt\"\nrun = ['{}', \"agent-impl\", \"claude-official\"]",
        kuaid.display()
    );
    let manifest = include_str!("../../../plugins/builtin/claude/plugin.toml")
        .replace("name = \"claude-official\"", &head);
    std::fs::write(dir.join("plugin.toml"), manifest).unwrap();
    dir
}

#[gpui_kit::test]
async fn 插件页安装一个插件_确认后启用_停用_卸载_主机上跟着变(
    cx: &mut TestAppContext,
) {
    use fr_core::plugins::State;
    let ui = Ui::new(cx);
    let source = alt_plugin(&ui);
    // 用到的命令这台上没有：照样能启用、停用
    let manifest = source.join("plugin.toml");
    let text = std::fs::read_to_string(&manifest)
        .unwrap()
        .replace("\r\n", "\n");
    let uses = "[uses]\nrun = [\"no-such-tool\", ";
    assert!(text.contains("[uses]\nrun = ["));
    std::fs::write(&manifest, text.replace("[uses]\nrun = [", uses)).unwrap();
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| {
            ws.open_host_section(crate::manager::Section::Plugins, window, cx)
        })
    });
    let state = |ui: &Ui| plugin_of(ui, "claude-alt").map(|plugin| plugin.state);
    // 另装的排在随 Kuai 提供的前面
    const ROW: usize = 0;

    // 安装：填来源目录。装上是未确认的，不运行
    cx.wait_for(handle, WAIT, |window, _| ready(window, "plugins-add"))
        .await;
    in_window(cx, handle, |window, cx| window.click("plugins-add", cx));
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, |window, cx| {
        window.input(&source.to_string_lossy(), cx);
        window.click("ok", cx);
    });
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, ("plugin-enable", ROW))
    })
    .await;
    assert_eq!(state(&ui), Some(State::Unconfirmed));
    cx.wait_for(handle, WAIT, closed).await;

    // 启用：先出确认框，点了「启用」才启用
    in_window(cx, handle, |window, cx| {
        window.click(("plugin-enable", ROW), cx)
    });
    cx.wait_for(handle, WAIT, settled("ok")).await;
    assert_eq!(state(&ui), Some(State::Unconfirmed), "还没确认");
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        plugin_on(window, ROW) == Some(true)
    })
    .await;
    assert_eq!(state(&ui), Some(State::Enabled));

    // 停用：不用确认
    in_window(cx, handle, |window, cx| {
        window.click(plugin_switch(ROW), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        plugin_on(window, ROW) == Some(false)
    })
    .await;
    assert_eq!(state(&ui), Some(State::Disabled));

    cx.wait_for(handle, WAIT, closed).await;
    // 卸载：确认后这一行没了
    in_window(cx, handle, move |window, cx| {
        window.click(("plugin-more", ROW), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "plugin-menu-remove")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("plugin-menu-remove", cx)
    });
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        plugin_at(window, ROW) != "claude-alt"
    })
    .await;
    assert_eq!(state(&ui), None);
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 随_kuai_提供的插件_停用以后再启用都不用确认_页面不在标题栏(
    cx: &mut TestAppContext,
) {
    use fr_core::plugins::State;
    let mut ui = Ui::new(cx);
    ui.shipped();
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| {
            ws.open_host_section(crate::manager::Section::Plugins, window, cx)
        })
    });
    let state = |ui: &Ui| plugin_of(ui, "prompts").map(|plugin| plugin.state);
    let row = plugin_row(&ui, "prompts");
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("plugin-name", 0usize))
    })
    .await;
    // 列表比窗口长：滚到底
    in_window(cx, handle, |window, cx| {
        use gpui_kit::{ScrollDelta, point, px};
        let down = ScrollDelta::Pixels(point(px(0.), px(-2000.)));
        window.scroll(("plugin-name", 0usize), down, cx);
    });
    cx.wait_for(handle, WAIT, |window, _| {
        plugin_on(window, row) == Some(true)
    })
    .await;
    assert!(!in_window(cx, handle, |window, _| shown(
        window,
        ("page-plugin", 0usize)
    )));
    in_window(cx, handle, |window, cx| {
        window.click(plugin_switch(row), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        plugin_on(window, row) == Some(false)
    })
    .await;
    assert_eq!(state(&ui), Some(State::Disabled));
    in_window(cx, handle, |window, cx| {
        window.click(plugin_switch(row), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        plugin_on(window, row) == Some(true)
    })
    .await;
    assert!(in_window(cx, handle, |window, cx| closed(window, cx)));
    assert_eq!(state(&ui), Some(State::Enabled));
    ui.finish(cx);
}
