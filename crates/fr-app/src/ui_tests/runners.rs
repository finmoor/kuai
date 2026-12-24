//! 「运行环境」：新建会话、预设、定时任务里选和填，左栏、标题栏、详情、归档上标出来，插件停用以后写明、能启用。
//!
//! 替身的运行环境把命令原样交回去，名字写成填的镜像。

use fr_term::term_board::{BoardHandle, TermId};
use gpui_kit::{App, ElementId, TestAppContext, Window, px, size};
use serde_json::Value;

use super::*;
use crate::testkit::{click_top, until};

const BOX: (&str, &str) = (
    r#"
protocol = 4
name = "box"
version = "1.2.0"
about = "替身的运行环境"
run = ["node", "main.js"]

[[runner]]
id = "box"
name = "盒子"

[[runner.field]]
id = "image"
label = "镜像"
required = true

[[runner.field]]
id = "memory"
label = "内存上限"
advanced = true
"#,
    r#"
const { serve } = require("./kuai.js");
serve({
  "runner.wrap": (ask) => ({ argv: ask.argv, label: ask.values.image }),
  "runner.done": () => {},
});
"#,
);

fn install(ui: &Ui) {
    super::plugins::install(ui, "box", BOX);
}

fn label(window: &Window, id: impl Into<ElementId>) -> String {
    (window.try_find(id))
        .and_then(|one| one.label().map(|label| label.to_string()))
        .unwrap_or_default()
}

/// 用替身 Claude 的预设，返回编号。
fn preset(ui: &Ui, more: &[&str]) -> (String, PathBuf) {
    let (command, config) = fake_claude(ui);
    let home = config.to_string_lossy().into_owned();
    let own = [
        "preset",
        "add",
        "--name",
        "替身",
        "--program",
        "claude",
        "--home",
        &home,
        "--command",
        &command,
        "--json",
    ];
    let added: Value = serde_json::from_str(&ui.kuai(&[&own[..], more].concat())).unwrap();
    (added["id"].as_str().unwrap().to_string(), config)
}

fn settings(preset: &str) -> Settings {
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    settings.layout.details_shown = true;
    let mut view = HostView::default();
    view.form.preset = Some(preset.to_string());
    settings.host_views.insert(LOCAL.to_string(), view);
    settings
}

/// 停用、启用插件（`verb`）：改的不是这一端，界面跟着变。
fn switch(ui: &Ui, verb: &str) {
    ui.kuai(&["plugin", verb, "box", "-y"]);
}

/// 左栏里头一个会话是第几行。
fn first_row(window: &Window) -> Option<usize> {
    (0..20usize).find(|at| window.try_find(("hub-term", *at)).is_some())
}

/// 休眠着，还没在恢复。
fn asleep(id: &str, cx: &App) -> bool {
    let id = TermId {
        machine: LOCAL.to_string(),
        term: id.to_string(),
    };
    let row = cx.global::<BoardHandle>().0.read(cx).row(&id);
    (row.and_then(|row| row.slept)).is_some_and(|slept| !slept.waking)
}

#[gpui_kit::test]
async fn 新会话开在运行环境里_没填的先说_各处标出来_插件停用后休眠归档的能启用再继续(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    install(&ui);
    let repo = changed_repo(&ui, "boxed");
    let (own, config) = preset(&ui, &[]);
    let (handle, ws) = open_changes(&ui, settings(&own), &repo, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.terminal_in_active(window, cx))
    });
    until(cx, handle, "空页上的新建", |window, _| {
        shown(window, "overview-new-repo")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("overview-new-repo", cx)
    });

    // 选「盒子」：小块写着它；没填镜像就开始，弹开、写在那一格下面、光标在里面
    until(cx, handle, "选运行环境的小块", settled("new-runner-chip")).await;
    // 窗口不在前台时光标不会自己进输入框
    in_window(cx, handle, |window, cx| {
        let all = window.elements();
        let input =
            (all.iter()).find(|one| one.label().is_some_and(|own| own.starts_with("首条消息")));
        let at = input.expect("输入框").bounds().center();
        crate::testkit::press(window, at, gpui_kit::MouseButton::Left, cx);
        window.input("kuai-box-test", cx);
    });
    let said = ws.clone();
    wait(cx, "写上了第一句话", move |cx| {
        said.read(cx).typed(cx) == "kuai-box-test"
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("new-runner-chip", cx));
    let choice = ("new-runner-choice", 1usize);
    until(cx, handle, "列着盒子", move |window, _| {
        label(window, choice) == "盒子"
    })
    .await;
    in_window(cx, handle, |window, cx| window.click(choice, cx));
    until(cx, handle, "盒子要填的", |window, _| {
        shown(window, ("plugin-field", 0usize)) && !shown(window, ("plugin-field-error", 0usize))
    })
    .await;
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    until(cx, handle, "弹层收起了", |window, _| {
        !shown(window, ("plugin-field", 0usize)) && label(window, "new-runner-chip") == "盒子"
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("new-begin", cx));
    until(cx, handle, "写着没填镜像", |window, _| {
        shown(window, ("plugin-field-error", 0usize))
    })
    .await;
    assert!(ui.kuai(&["session", "list", "-q"]).trim().is_empty());
    in_window(cx, handle, |window, cx| window.input("one", cx));
    until(cx, handle, "填上以后不再写", |window, _| {
        !shown(window, ("plugin-field-error", 0usize))
            && label(window, "new-runner-chip") == "盒子 · one"
    })
    .await;
    in_window(cx, handle, |window, cx| window.press("enter", cx));

    let (id, item) = first_terminal(&ui, handle, cx).await;
    assert_eq!(item["start"]["runner"]["runner"], "box/box", "{item}");
    wait(cx, "假 Claude Code 收到第一句话", |_| {
        fake_recorded(&config, "收到：kuai-box-test")
    })
    .await;
    // 左栏、标题栏、详情（插件和版本在「提供方」里）
    until(cx, handle, "各处标着在盒子里", |window, _| {
        let row = first_row(window).map(|at| label(window, ("hub-term-in", at)));
        [
            row.unwrap_or_default(),
            label(window, "hub-in"),
            label(window, "details-runner"),
        ]
        .iter()
        .all(|said| said.contains("盒子") && said.contains("one"))
    })
    .await;
    // 左栏窄时那一行不画图标，让给名字
    cx.simulate_window_resize(handle, size(px(720.), px(700.)));
    until(cx, handle, "窄左栏里没有图标", |window, _| {
        first_row(window).is_some_and(|at| !shown(window, ("hub-term-in", at)))
    })
    .await;
    cx.simulate_window_resize(handle, size(px(1400.), px(900.)));

    // 休眠着、插件停用：横幅写明，不能继续，从这里启用以后接得回去
    wait(cx, "答完了", |_| {
        let seen = ui.kuai(&["session", "show", &id, "--json"]);
        let seen: Value = serde_json::from_str(&seen).unwrap();
        seen["talk"]["status"] == "idle"
    })
    .await;
    ui.kuai(&["session", "sleep", &id]);
    until(cx, handle, "能继续", |window, _| {
        ready(window, "asleep-continue")
    })
    .await;
    switch(&ui, "disable");
    let mend = "mend runner box/box";
    until(cx, handle, "写着插件停用了", |window, _| {
        shown(window, mend)
            && !ready(window, "asleep-continue")
            && label(window, "asleep-detail").contains("插件「box」已停用")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click(mend, cx));
    until(cx, handle, "问要不要启用", settled("ok")).await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    until(cx, handle, "又能继续了", |window, cx| {
        !shown(window, mend) && ready(window, "asleep-continue") && closed(window, cx)
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("asleep-continue", cx));
    wait(cx, "接回来了", |cx| !asleep(&id, cx)).await;
    until(cx, handle, "横幅收了", |window, _| {
        !shown(window, "asleep-detail")
    })
    .await;

    // 归档也一样
    ui.kuai(&["session", "archive", &id, "--yes"]);
    until(cx, handle, "归档了", |window, _| {
        shown(window, "overview-archives") && first_row(window).is_none()
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("overview-archives", cx)
    });
    let first = ("archive-row", 0usize);
    until(cx, handle, "列着归档", move |window, _| {
        shown(window, first)
    })
    .await;
    in_window(cx, handle, |window, cx| window.click(first, cx));
    until(cx, handle, "归档能继续", |window, _| {
        ready(window, "archive-continue") && label(window, "archive-in").contains("盒子")
    })
    .await;
    switch(&ui, "disable");
    until(cx, handle, "归档继续不了", |window, _| {
        shown(window, mend)
            && !ready(window, "archive-continue")
            && label(window, "archive-detail").contains("插件「box」已停用")
    })
    .await;
    switch(&ui, "enable");
    until(cx, handle, "归档又能继续", |window, _| {
        !shown(window, mend) && ready(window, "archive-continue")
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 预设里选运行环境_没填的写在那一格下面_存下以后列表上标着_命令放不进去的灰着(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    install(&ui);
    let (own, _) = preset(&ui, &[]);
    let (handle, ws, app) = ui.workspace(settings(&own), cx);
    ui.local_ready(&app, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_host_presets(window, cx))
    });
    // 自己加的那个排在内置的后面
    let mut at = None;
    until(cx, handle, "预设表里有它", |window, _| {
        at = (0..20usize).find(|at| ready(window, ("preset-edit", *at)));
        at.is_some()
    })
    .await;
    let edit = ("preset-edit", at.unwrap());
    in_window(cx, handle, |window, cx| window.click(edit, cx));
    until(cx, handle, "运行环境的下拉", settled("preset-runner")).await;
    in_window(cx, handle, |window, cx| window.click("preset-runner", cx));
    pick_box(handle, cx).await;
    until(cx, handle, "盒子要填的", |window, _| {
        shown(window, ("plugin-field", 0usize))
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    until(cx, handle, "写着没填镜像", |window, _| {
        shown(window, ("plugin-field-error", 0usize))
    })
    .await;
    in_window(cx, handle, |window, cx| window.input("two", cx));
    until(cx, handle, "填上以后不再写", |window, _| {
        !shown(window, ("plugin-field-error", 0usize))
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    until(cx, handle, "列表上标着", |window, _| {
        !shown(window, "preset-runner")
            && label(window, ("preset-in", at.unwrap())).contains("盒子")
    })
    .await;
    let saved: Value = serde_json::from_str(&ui.kuai(&["preset", "list", "--json"])).unwrap();
    let saved = saved.to_string();
    assert!(
        saved.contains(r#""image":"two""#) && saved.contains(r#""runner":"box/box""#),
        "{saved}"
    );

    // 换成带管道的命令：运行不了，写明为什么
    in_window(cx, handle, |window, cx| window.click(edit, cx));
    until(cx, handle, "又打开了", settled("preset-runner")).await;
    in_window(cx, handle, |window, cx| {
        click_label(window, "命令", cx);
        window.press("ctrl-a", cx);
        window.input("claude | more", cx);
    });
    until(cx, handle, "写着放不进去", |window, _| {
        label(window, "preset-runner-why").contains("命令含「|」") && !ready(window, "ok")
    })
    .await;

    // 改过的先问；接着填，填好了、它在别处删了：不关，写明
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    until(cx, handle, "问要不要放弃", |window, _| {
        window.find_all("ok").len() == 2
    })
    .await;
    in_window(cx, handle, |window, cx| click_top(window, "cancel", cx));
    until(cx, handle, "收起了问的那个", |window, _| {
        window.find_all("ok").len() == 1
    })
    .await;
    until(cx, handle, "接着填", settled("preset-runner")).await;
    in_window(cx, handle, |window, cx| {
        click_label(window, "命令", cx);
        window.press("ctrl-a", cx);
        window.input("claude", cx);
    });
    ui.kuai(&["preset", "delete", &own, "-y"]);
    until(cx, handle, "表里没有它了", |window, cx| {
        let gone = !(fr_ui::presets::all(LOCAL, cx).iter()).any(|one| one.id == own);
        gone && ready(window, "ok")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    until(cx, handle, "写着已在别处删除", |window, _| {
        label(window, "preset-problem").contains("已在别处删除")
    })
    .await;
    // 放弃了就关
    in_window(cx, handle, |window, cx| window.click("cancel", cx));
    until(cx, handle, "又问一次", |window, _| {
        window.find_all("ok").len() == 2
    })
    .await;
    in_window(cx, handle, |window, cx| click_top(window, "ok", cx));
    until(cx, handle, "关了", closed).await;
    ui.finish(cx);
}

/// 下拉菜单里选「盒子」。
async fn pick_box(handle: AnyWindowHandle, cx: &mut TestAppContext) {
    let item = "runner-choice box/box";
    until(cx, handle, "菜单里的盒子", settled(item)).await;
    in_window(cx, handle, |window, cx| window.click(item, cx));
    until(cx, handle, "菜单收起了", move |window, _| {
        !shown(window, item)
    })
    .await;
}

#[gpui_kit::test]
async fn 任务里选运行环境_没填的不让存_存下以后信息卡上标着(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    install(&ui);
    let (boxed, _) = preset(&ui, &["--runner", "box image=one"]);
    let follows = ui.kuai(&[
        "task", "add", "--name", "check", "-q", "--preset", &boxed, "--prompt", "check",
    ]);
    let follows = follows.trim().to_string();
    let id = ui.kuai(&[
        "task",
        "add",
        "--name",
        "build",
        "-q",
        "--job",
        "command echo built",
    ]);
    let id = id.trim().to_string();
    let (handle, ws, app) = ui.workspace(settings(""), cx);
    ui.local_ready(&app, cx).await;
    let own = id.clone();
    until(cx, handle, "任务读到了", |_, cx| {
        ws.read(cx).knows_task(&own, cx)
    })
    .await;
    // 自己没选的照预设
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.select_task(&follows, window, cx))
    });
    until(cx, handle, "照预设标着", |window, _| {
        label(window, "task-in").contains("盒子")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.select_task(&id, window, cx))
    });
    until(cx, handle, "换了任务", |window, _| {
        ready(window, "task-edit") && !shown(window, "task-in")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        assert!(!shown(window, "task-in"));
        window.click("task-edit", cx)
    });
    until(cx, handle, "运行环境的下拉", settled("task-runner")).await;
    in_window(cx, handle, |window, cx| window.click("task-runner", cx));
    pick_box(handle, cx).await;
    until(cx, handle, "盒子要填的", |window, _| {
        shown(window, ("plugin-field", 0usize))
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("task-save", cx));
    until(cx, handle, "写着没填镜像", |window, _| {
        label(window, "task-problem").contains("镜像")
    })
    .await;
    in_window(cx, handle, |window, cx| click_label(window, "镜像", cx));
    in_window(cx, handle, |window, cx| window.input("three", cx));
    until(cx, handle, "填上以后不再写", |window, _| {
        !shown(window, "task-problem")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("task-save", cx));
    until(cx, handle, "信息卡上标着", |window, _| {
        !shown(window, "task-save") && label(window, "task-in").contains("盒子")
    })
    .await;
    let saved: Value = serde_json::from_str(&ui.kuai(&["task", "show", &id, "--json"])).unwrap();
    assert_eq!(saved["runner"]["runner"], "box/box", "{saved}");
    assert_eq!(saved["runner"]["values"]["image"], "three", "{saved}");

    // 插件停用了：详情里写明、能启用；编辑框里也写，存着的原样留着
    ui.kuai(&["plugin", "disable", "box", "-y"]);
    until(cx, handle, "详情里写着插件停用了", |window, _| {
        ready(window, "task-mend box") && label(window, "task-lost box").contains("已停用")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("task-edit", cx));
    until(cx, handle, "写着插件停用了", |window, _| {
        shown(window, "task-runner-gone") && label(window, "lack runner box/box").contains("已停用")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        click_label(window, "名称", cx);
        window.press("ctrl-a", cx);
        window.input("renamed", cx);
        window.click("task-save", cx);
    });
    until(cx, handle, "存下了", |window, _| {
        !shown(window, "task-save")
    })
    .await;
    let saved: Value = serde_json::from_str(&ui.kuai(&["task", "show", &id, "--json"])).unwrap();
    assert_eq!(saved["name"], "renamed", "{saved}");
    assert_eq!(saved["runner"]["values"]["image"], "three", "{saved}");

    // 换成插件带来的种类：没有这一栏，存的时候不带
    super::tasks::install(&ui, "http-check");
    in_window(cx, handle, |window, cx| window.click("task-edit", cx));
    let http = ("task-job", 2usize);
    until(cx, handle, "有插件的种类", |window, _| {
        ready(window, http)
    })
    .await;
    in_window(cx, handle, |window, cx| window.click(http, cx));
    let url = ("plugin-field", 0usize);
    until(cx, handle, "要填的地址", |window, _| {
        ready(window, url)
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(url, cx);
        window.input("https://example.com", cx);
    });
    in_window(cx, handle, |window, cx| window.click("task-save", cx));
    until(cx, handle, "存下了", |window, _| {
        !shown(window, "task-save")
    })
    .await;
    let saved: Value = serde_json::from_str(&ui.kuai(&["task", "show", &id, "--json"])).unwrap();
    assert_eq!(saved["job"]["job"], "http-check/http", "{saved}");
    assert!(saved["runner"].is_null(), "{saved}");
    ui.finish(cx);
}
