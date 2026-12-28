//! 插件的命令放在各处（提交、分支、文件、终端里的路径和网址、消息、`/`、快速打开），插件加的链接，`@` 候选。

use gpui_kit::{App, MouseButton, Pixels, point, px};

use super::plugins::install;
use super::*;
use crate::testkit::{click_label, find_label, press, until, wait_some};

/// 各处都有的一条命令，把收到的对象复制出来；工单号点了复制；`@` 照打的字给一条。
const ECHO: (&str, &str) = (
    r#"protocol = 4
name = "echo"
version = "1.0.0"
run = ["node", "main.js"]

[[command]]
id = "all"
name = "对着谁"
where = ["session", "file", "repo", "commit", "branch", "message", "link", "input", "app"]
slash = "who"

[[command]]
id = "bad"
name = "做不成"
where = ["input"]
slash = "fails"

[[link]]
id = "ticket"
name = "工单"
pattern = '\bKUI-\d+\b'

[[mention]]
id = "mate"
name = "同事"
"#,
    r#"
const { fail, serve } = require("./kuai.js");
serve({
  "command.run": ({ command, target }) => {
    if (command === "bad") throw fail("服务没开");
    return { copy: JSON.stringify(target) };
  },
  "link.open": ({ link, text, session, cwd }) => ({ copy: `${link} ${text} ${session ? "会话" : cwd ? "目录" : ""}` }),
  "mention.list": ({ query }) => ({ items: [{ text: `同事 ${query}`, label: `叫 ${query} 的`, detail: "研发" }] }),
});
"#,
);

const COMMAND: &str = "plugin-command-echo-all";

fn copied(cx: &App) -> String {
    (cx.read_from_clipboard())
        .and_then(|item| item.text())
        .unwrap_or_default()
}

/// 点菜单里那条命令，等它复制出收到的对象。
async fn run_command(cx: &mut TestAppContext, handle: AnyWindowHandle) -> serde_json::Value {
    cx.update(|cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(String::new())));
    until(cx, handle, "菜单里插件的命令", |window, _| {
        shown(window, COMMAND)
    })
    .await;
    in_window(cx, handle, |window, cx| window.click(COMMAND, cx));
    // 菜单收完了才弹得出下一个
    until(cx, handle, "菜单收了", |window, _| {
        !shown(window, COMMAND)
    })
    .await;
    let text = wait_some(cx, "命令复制出收到的对象", |cx| {
        Some(copied(cx)).filter(|text| !text.is_empty())
    })
    .await;
    serde_json::from_str(&text).unwrap()
}

/// 编号以 `start` 开头的元素，最后一个。
fn last_of(window: &gpui_kit::Window, start: &str) -> Option<gpui_kit::Bounds<Pixels>> {
    let wanted = |id: &gpui_kit::ElementId| id.to_string().starts_with(start);
    (window.elements().iter().rev())
        .find(|one| one.visible() && one.path().last().is_some_and(wanted))
        .map(|one| one.bounds())
}

#[gpui_kit::test]
async fn 提交和分支的菜单里有插件的命令_提交说明里的工单号点了交给插件(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let repo = changed_repo(&ui, "places");
    git(&repo, &["commit", "-q", "-am", "KUI-12 改了两行"]);
    git(&repo, &["branch", "topic"]);
    let head = git(&repo, &["rev-parse", "HEAD"]).trim().to_string();
    std::fs::write(repo.join("a.txt"), "three\n").unwrap();
    install(&ui, "echo", ECHO);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    let dir = repo.to_string_lossy().into_owned();
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_local_dir(dir, window, cx))
    });
    // 有改动的仓库读完状态先显示本地修改
    until(cx, handle, "本地修改", |window, _| {
        find_in(window, "unstaged", FIRST_FILE).is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| click_label(window, "所有提交", cx));
    until(cx, handle, "提交列表", |window, _| {
        find_label(window, "KUI-12 改了两行").is_some()
    })
    .await;

    // 提交：带着仓库的目录、提交号
    in_window(cx, handle, |window, cx| {
        let at = find_label(window, "KUI-12 改了两行").unwrap();
        press(window, at, MouseButton::Right, cx);
    });
    let target = run_command(cx, handle).await;
    assert_eq!(target["kind"], "commit", "{target}");
    assert_eq!(target["commit"], head.as_str(), "{target}");
    assert!(!target["path"].as_str().unwrap().is_empty(), "{target}");

    // 分支
    until(cx, handle, "左栏里的分支", |window, _| {
        find_label(window, "topic").is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| {
        let at = find_label(window, "topic").unwrap();
        press(window, at, MouseButton::Right, cx);
    });
    let target = run_command(cx, handle).await;
    assert_eq!(
        (&target["kind"], &target["branch"]),
        (&"branch".into(), &"topic".into())
    );

    // 选中提交：说明里的工单号点了交给插件，不在会话里的给目录；右键菜单里写是哪个插件的
    in_window(cx, handle, |window, cx| {
        let at = find_label(window, "KUI-12 改了两行").unwrap();
        press(window, at, MouseButton::Left, cx);
    });
    in_window(cx, handle, |window, cx| window.click("details-said", cx));
    until(cx, handle, "提交说明", |window, _| {
        shown(window, "linked-text")
    })
    .await;
    let ticket = |window: &gpui_kit::Window| {
        window.find("linked-text").bounds().origin + point(px(12.), px(9.))
    };
    // 装着的插件这台主机报过来以后才认
    in_window(cx, handle, |window, cx| {
        let at = ticket(window);
        press(window, at, MouseButton::Left, cx);
    });
    wait(cx, "插件打开工单号", |cx| {
        copied(cx) == "ticket KUI-12 目录"
    })
    .await;
    in_window(cx, handle, |window, cx| {
        let at = ticket(window);
        press(window, at, MouseButton::Right, cx);
    });
    until(cx, handle, "提交说明里链接的菜单", |window, _| {
        dump(window).contains("popup-menu")
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 终端里的工单号_路径右键有插件的命令(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "termlinks");
    install(&ui, "echo", ECHO);
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;
    let cwd = repo.to_string_lossy().into_owned();
    let said = ["echo", "KUI-7", "a.txt:1", "https://example.com/a"];
    let mut args = vec!["session", "new", "--cwd", &cwd, "-q", "--"];
    args.extend(said);
    ui.kuai(&args);
    let (id, _) = first_terminal(&ui, handle, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    until(cx, handle, "会话页显示这个终端", |_, cx| {
        ws.read(cx).shown_term_id(cx).as_deref() == Some(id.as_str())
    })
    .await;
    let term = in_window(cx, handle, |_, cx| ws.read(cx).shown_term(cx)).expect("没有终端");
    let place = async |cx: &mut TestAppContext, text: &'static str| {
        wait_some(cx, "终端里印出来", |cx| term.read(cx).place_of(text)).await
    };

    // 停在工单号上：画虚线，提示写是哪个插件；按着 Ctrl 单击交给插件
    let at = place(cx, "KUI-7 a.txt").await;
    in_window(cx, handle, |window, cx| window.pointer_move(at, None, cx));
    wait(cx, "停着的虚线", |cx| {
        term.read(cx).link_solid() == Some(false)
    })
    .await;
    let tip = wait_some(cx, "链接的提示", |cx| term.read(cx).link_said()).await;
    assert!(tip.starts_with("echo · Ctrl+单击打开"), "{tip}");
    in_window(cx, handle, |window, cx| {
        let modifiers = gpui_kit::Modifiers {
            control: true,
            ..Default::default()
        };
        window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: MouseButton::Left,
                position: at,
                modifiers,
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
    });
    wait(cx, "插件打开工单号", |cx| {
        copied(cx) == "ticket KUI-7 会话"
    })
    .await;

    // 路径：带着行号、会话；网址
    let at = place(cx, "a.txt:1 https").await;
    in_window(cx, handle, |window, cx| {
        press(window, at, MouseButton::Right, cx)
    });
    let target = run_command(cx, handle).await;
    assert_eq!(target["kind"], "file", "{target}");
    assert_eq!(target["line"], 1, "{target}");
    assert_eq!(target["session"], id.as_str(), "{target}");
    assert!(
        target["path"].as_str().unwrap().ends_with("a.txt"),
        "{target}"
    );
    let at = place(cx, "https://example.com/a").await;
    in_window(cx, handle, |window, cx| {
        press(window, at, MouseButton::Right, cx)
    });
    let target = run_command(cx, handle).await;
    assert_eq!(target["kind"], "link", "{target}");
    assert_eq!(target["url"], "https://example.com/a", "{target}");
    ui.kuai(&["session", "close", &id, "-y"]);
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 对话里打插件的命令_消息菜单_候选_快速打开(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "saying");
    install(&ui, "echo", ECHO);
    let (command, config) = fake_claude(&ui);
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;
    let cwd = repo.to_string_lossy().into_owned();
    let open = serde_json::json!({
        "agent": "claude",
        "command": command,
        "key": fr_core::task::term_key(&cwd, 1),
        "cwd": cwd,
        "text": "KUI-3",
    });
    ui.kuai(&["api", "chat.open", &open.to_string()]);
    let (id, _) = first_terminal(&ui, handle, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    until(cx, handle, "会话页显示对话", |_, cx| {
        ws.read(cx).chat_shown(cx)
    })
    .await;
    wait(cx, "假 Claude Code 答了", |_| {
        fake_recorded(&config, "收到：KUI-3")
    })
    .await;
    // 回答下面的「⋯」：有对着消息的命令才有
    until(cx, handle, "回答下面的「⋯」", |window, _| {
        last_of(window, "chat-more-").is_some()
    })
    .await;

    // 回答里的工单号（「收到：」三个字后面）
    in_window(cx, handle, |window, cx| {
        let said = last_of(window, "chat-said-").unwrap();
        press(
            window,
            said.origin + point(px(56.), px(12.)),
            MouseButton::Left,
            cx,
        );
    });
    wait(cx, "插件打开工单号", |cx| {
        copied(cx) == "ticket KUI-3 会话"
    })
    .await;
    // 回答上右键
    in_window(cx, handle, |window, cx| {
        let said = last_of(window, "chat-said-").unwrap();
        press(
            window,
            said.origin + point(px(12.), px(12.)),
            MouseButton::Right,
            cx,
        );
    });
    let target = run_command(cx, handle).await;
    assert_eq!(target["kind"], "message", "{target}");
    assert_eq!(target["role"], "assistant", "{target}");
    assert_eq!(target["text"], "收到：KUI-3", "{target}");
    assert_eq!(target["session"], id.as_str(), "{target}");

    // `/`：菜单里有；打全了回车就做，不发给程序，做成了清掉
    let typed = |cx: &mut TestAppContext| in_window(cx, handle, |_, cx| ws.read(cx).typed(cx));
    in_window(cx, handle, |window, cx| {
        window.input("/wh", cx);
    });
    until(cx, handle, "打 / 的菜单", |window, _| {
        shown(window, ("chat-menu", 0usize))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.press("enter", cx);
        window.input("看这里", cx);
    });
    assert_eq!(typed(cx), "/who 看这里");
    in_window(cx, handle, |window, cx| window.press("enter", cx));
    let text = wait_some(cx, "命令收到后面的字", |cx| {
        Some(copied(cx)).filter(|text| text.contains("看这里"))
    })
    .await;
    let target: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(target["kind"], "input", "{target}");
    assert_eq!(target["text"], "看这里", "{target}");
    wait(cx, "做成了清掉", |cx| ws.read(cx).typed(cx).is_empty()).await;
    // 没做成的留着
    in_window(cx, handle, |window, cx| {
        window.input("/fails 一", cx);
        window.press("enter", cx);
    });
    until(cx, handle, "没做成的提示", |window, _| {
        shown(window, "copy-error")
    })
    .await;
    assert_eq!(typed(cx), "/fails 一");
    assert!(!fake_recorded(&config, "fails"));

    // `@`：文件一段，插件的一段；选插件那条换成它给的字
    in_window(cx, handle, |window, cx| {
        window.press("ctrl-a", cx);
        window.input("@a.t", cx);
    });
    assert_eq!(typed(cx), "@a.t");
    until(cx, handle, "打 @ 的候选", |window, _| {
        shown(window, ("chat-menu", 1usize))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.press("down", cx);
        window.press("enter", cx);
    });
    assert_eq!(typed(cx), "同事 a.t ");
    // 列着的是上一个词的：回车不选它
    in_window(cx, handle, |window, cx| {
        window.press("ctrl-a", cx);
        window.input("@a.t", cx);
    });
    until(cx, handle, "打 @ 的候选", |window, _| {
        shown(window, ("chat-menu", 1usize))
    })
    .await;
    in_window(cx, handle, |window, cx| window.input("z", cx));
    in_window(cx, handle, |window, cx| window.press("enter", cx));
    let now = typed(cx);
    assert!(!now.contains("a.txt"), "{now}");

    // 快速打开
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.quick_open(window, cx))
    });
    until(cx, handle, "快速打开", |window, _| {
        shown(window, ("palette-item", 0usize))
    })
    .await;
    cx.update(|cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(String::new())));
    in_window(cx, handle, |window, cx| window.input(">对着谁", cx));
    in_window(cx, handle, |window, cx| window.press("enter", cx));
    let text = wait_some(cx, "快速打开里的命令", |cx| {
        Some(copied(cx)).filter(|text| !text.is_empty())
    })
    .await;
    assert!(text.contains(r#""kind":"app""#), "{text}");
    ui.kuai(&["session", "close", &id, "-y"]);
    ui.finish(cx);
}
