//! 定时任务的一次运行里 AI 程序的对话：开着的从搜索结果显示成对话，结束了的换成对话、查找、导出，接着聊的。

use gpui_kit::{App, Window};
use serde_json::Value;

use fr_ui::settings::SessionShow;

use super::*;
use crate::testkit::{uncovered, until};

const WORD: &str = "kuai-run-talk";

/// 开一个窗口，一个任务已经用替身运行过一次、答完了。`full`：替身用全屏的画法；`show`：会话先看终端还是对话。
/// 返回任务、那次运行的终端。
async fn ran(
    ui: &mut Ui,
    full: bool,
    show: SessionShow,
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, Entity<Workspace>, String, String) {
    ui.isolate_shell();
    ui.own_home();
    let repo = changed_repo(ui, "runs");
    let (command, config) = fake_claude(ui);
    if full {
        std::fs::write(config.join("settings.json"), r#"{"tui": "fullscreen"}"#).unwrap();
    }
    let home = config.to_string_lossy().into_owned();
    let args = ["preset", "add", "--name", "替身", "--program", "claude"];
    let more = ["--home", &*home, "--command", &*command, "--json"];
    let added: Value = serde_json::from_str(&ui.kuai(&[&args[..], &more].concat())).unwrap();
    let preset = added["id"].as_str().unwrap().to_string();
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    settings.session_show = show;
    let (handle, ws) = open_changes(ui, settings, &repo, cx).await;
    let place = repo.to_string_lossy().into_owned();
    let args = ["task", "add", "--name", "每周检查", "-q", "--repo", &*place];
    let more = ["--preset", &*preset, "--prompt", WORD];
    let task = ui.kuai(&[&args[..], &more].concat()).trim().to_string();
    ui.kuai(&["task", "run", &task]);
    wait(cx, "假 Claude Code 回答", |_| {
        fake_recorded(&config, &format!("收到：{WORD}"))
    })
    .await;
    let mut term = String::new();
    until(cx, handle, "认出它连着对话", |_, _| {
        let seen = ui.kuai(&["api", "talk.inspect", "{}"]);
        let runs = ui.kuai(&["task", "runs", &task, "--json"]);
        let runs: Value = serde_json::from_str(&runs).unwrap_or_default();
        let run = runs.get(0).or(runs["items"].get(0)).or(runs["runs"].get(0));
        term = (run.and_then(|run| run["term"].as_str()))
            .unwrap_or_default()
            .to_string();
        seen.contains("\"bound\": \"bound\"") && !term.is_empty()
    })
    .await;
    (handle, ws, task, term)
}

/// 查找条里写的「第几处 / 共几处」。
async fn counted(cx: &mut TestAppContext, handle: AnyWindowHandle, want: &'static str) {
    until(cx, handle, "查找条里的数", move |window, _| {
        (window.try_find("chat-find-count"))
            .is_some_and(|one| one.label().is_some_and(|label| *label == *want))
    })
    .await;
}

/// 打开着的那次运行结束了：没有「结束」可点。
fn over(window: &mut Window, _: &mut App) -> bool {
    shown(window, "task-run-more") && !shown(window, "task-run-end")
}

#[gpui_kit::test]
async fn 运行开着时从搜索结果看它的对话_结束以后换成对话_查找_导出(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    let (handle, ws, _, term) = ran(&mut ui, false, SessionShow::Terminal, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });

    // 会话页不列任务的会话：搜到了到那次运行里看，显示成对话，停在那一处
    until(cx, handle, "左栏的「搜索对话」", settled("overview-search")).await;
    in_window(cx, handle, |window, cx| window.click("overview-search", cx));
    until(cx, handle, "搜索页", |window, _| {
        shown(window, "search-cards")
    })
    .await;
    in_window(cx, handle, |window, cx| window.input(WORD, cx));
    until(cx, handle, "搜到了", |window, _| {
        shown(window, ("search-hit", 1usize))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("search-hit", 1usize), cx)
    });
    until(cx, handle, "那次运行", |window, _| {
        shown(window, "task-run-back") && shown(window, "chat-find-count")
    })
    .await;
    counted(cx, handle, "2 / 2").await;
    // 光标在查找框里、字选着：接着打就换掉
    in_window(cx, handle, |window, cx| window.input("收到：kuai", cx));
    counted(cx, handle, "1 / 1").await;
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    until(cx, handle, "查找条收了", |window, _| {
        !shown(window, "chat-find-count")
    })
    .await;

    // 结束了：看着对话的还是对话，能换成存下的画面再换回来；Ctrl+F
    ui.kuai(&["session", "close", &term, "-y"]);
    until(cx, handle, "已结束", over).await;
    until(cx, handle, "切换到终端", settled("task-run-talk")).await;
    let said = "chat-said";
    let talks = move |window: &mut Window, _: &mut App| dump(window).contains(said);
    until(cx, handle, "还是对话", talks).await;
    in_window(cx, handle, |window, cx| window.click("task-run-talk", cx));
    until(cx, handle, "存下的画面", move |window, _| {
        !dump(window).contains(said)
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("task-run-talk", cx));
    until(cx, handle, "换成了对话", talks).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.find_commit(window, cx))
    });
    until(cx, handle, "查找条", |window, _| {
        shown(window, "chat-find-count")
    })
    .await;
    in_window(cx, handle, |window, cx| window.input(WORD, cx));
    counted(cx, handle, "1 / 2").await;
    in_window(cx, handle, |window, cx| window.press("enter", cx));
    counted(cx, handle, "2 / 2").await;

    // 导出：文件名默认是任务的名字
    in_window(cx, handle, |window, cx| window.click("task-run-more", cx));
    until(cx, handle, "导出…", |window, _| {
        dump(window).contains("导出…")
    })
    .await;
    in_window(cx, handle, |window, cx| click_label(window, "导出…", cx));
    until(cx, handle, "导出对话", |window, _| {
        ready(window, "export-chat-ok")
    })
    .await;
    let file = ui.dir.join("out.md");
    in_window(cx, handle, |window, cx| window.click("export-chat-ok", cx));
    let asked = cx.clone();
    wait(cx, "问存到哪", move |_| asked.did_prompt_for_new_path()).await;
    let picked = file.clone();
    cx.simulate_new_path_selection(move |_| Some(picked));
    until(cx, handle, "存好了", |window, _| {
        !shown(window, "export-chat-ok")
    })
    .await;
    let saved = read(&file);
    assert!(saved.contains(&format!("收到：{WORD}")), "{saved}");

    // 换回画面，查找条跟着收起
    in_window(cx, handle, |window, cx| window.click("task-run-talk", cx));
    until(cx, handle, "换回了画面", move |window, _| {
        !dump(window).contains(said) && !shown(window, "chat-find-count")
    })
    .await;

    // 结束了的也搜得到、标成定时任务的：点了回到这次运行，换成对话、停在那一处
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx));
    });
    until(cx, handle, "搜索结果", |window, _| {
        shown(window, ("search-hit", 1usize)) && dump(window).contains("每周检查")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("search-hit", 1usize), cx)
    });
    until(cx, handle, "那次运行的对话", move |window, _| {
        shown(window, "task-run-back") && dump(window).contains(said)
    })
    .await;
    counted(cx, handle, "2 / 2").await;
    ui.finish(cx);
}

/// 打开任务最近的一次运行：它的终端还开着。
async fn open_run(
    handle: AnyWindowHandle,
    ws: &Entity<Workspace>,
    task: &str,
    cx: &mut TestAppContext,
) {
    until(cx, handle, "任务读到了", |_, cx| {
        ws.read(cx).knows_task(task, cx)
    })
    .await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.select_task(task, window, cx))
    });
    until(cx, handle, "运行记录", |window, _| {
        ready(window, ("task-run", 0usize)) && shown(window, "task-edit")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("task-run", 0usize), cx)
    });
    until(cx, handle, "开着的终端", |window, _| {
        shown(window, "task-run-end")
    })
    .await;
}

/// 能说话的对话页：输入框那里能选模式。
fn talks(window: &mut Window, _: &mut App) -> bool {
    shown(window, "chat-mode") && dump(window).contains("chat-said")
}

#[gpui_kit::test]
async fn 开着的运行能在终端和对话之间切换_结束以后照旧(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    let (handle, ws, task, term) = ran(&mut ui, false, SessionShow::Terminal, cx).await;
    open_run(handle, &ws, &task, cx).await;
    let to = |want: &'static str| {
        move |window: &mut Window, _: &mut App| {
            (window.try_find("task-run-talk"))
                .is_some_and(|one| one.label().is_some_and(|label| *label == *want))
        }
    };
    let switch = |window: &mut Window, cx: &mut App| window.click("task-run-talk", cx);
    until(cx, handle, "先看终端", to("切换到对话")).await;
    assert!(!in_window(cx, handle, talks));
    in_window(cx, handle, switch);
    until(cx, handle, "换成对话", talks).await;
    until(cx, handle, "能换回去", to("切换到终端")).await;
    in_window(cx, handle, switch);
    until(cx, handle, "换回终端", |window, cx| {
        !talks(window, cx) && shown(window, "task-run-end")
    })
    .await;
    in_window(cx, handle, switch);
    until(cx, handle, "又是对话", talks).await;
    // 结束了：切过的照旧
    ui.kuai(&["session", "close", &term, "-y"]);
    until(cx, handle, "已结束", over).await;
    until(cx, handle, "存下的对话", |window, _| {
        dump(window).contains("chat-said") && !shown(window, "chat-mode")
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 设置成先看对话的_开着的运行直接是对话(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    let (handle, ws, task, _) = ran(&mut ui, false, SessionShow::Chat, cx).await;
    open_run(handle, &ws, &task, cx).await;
    until(cx, handle, "对话", talks).await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 接着聊的对话休眠了_运行页盖着它的对话_继续以后换回对话页(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    let (handle, ws, task, term) = ran(&mut ui, false, SessionShow::Terminal, cx).await;
    open_run(handle, &ws, &task, cx).await;
    ui.kuai(&["session", "close", &term, "-y"]);
    until(cx, handle, "已结束", over).await;
    until(cx, handle, "继续对话", settled("task-run-continue")).await;
    in_window(cx, handle, |window, cx| {
        window.click("task-run-continue", cx)
    });
    until(cx, handle, "对话页", talks).await;

    let runs: Value = serde_json::from_str(&ui.kuai(&["task", "runs", &task, "--json"])).unwrap();
    let run = runs.get(0).or(runs["items"].get(0)).or(runs["runs"].get(0));
    let chat = run.and_then(|run| run["chat"].as_str()).unwrap();
    ui.kuai(&["session", "sleep", chat]);
    until(
        cx,
        handle,
        "休眠的横幅，下面是它的对话",
        |window, _| {
            shown(window, "asleep-continue")
                && dump(window).contains("chat-said")
                && !shown(window, "chat-mode")
        },
    )
    .await;
    assert!(in_window(cx, handle, |window, _| shown(
        window,
        "task-run-end"
    )));
    until(cx, handle, "「继续」没被盖住", uncovered("asleep-continue")).await;
    in_window(cx, handle, |window, cx| window.click("asleep-continue", cx));
    until(
        cx,
        handle,
        "恢复了，换回对话页",
        move |window, cx| talks(window, cx) && !shown(window, "asleep-continue"),
    )
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 全屏的运行结束后直接显示对话_不能换成画面(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    let (handle, ws, task, term) = ran(&mut ui, true, SessionShow::Terminal, cx).await;
    open_run(handle, &ws, &task, cx).await;
    ui.kuai(&["session", "close", &term, "-y"]);
    until(cx, handle, "已结束、能导出", over).await;
    until(cx, handle, "对话", |window, _| {
        dump(window).contains("chat-said")
    })
    .await;
    assert!(!in_window(cx, handle, |window, _| shown(
        window,
        "task-run-talk"
    )));
    ui.finish(cx);
}
