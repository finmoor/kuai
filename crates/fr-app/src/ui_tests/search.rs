//! 搜索对话：搜索页、外部对话、停在搜到的那一处、在对话里接着找。

use gpui_kit::{App, ElementId, SharedString, Window};
use serde_json::{Value, json};

use super::*;
use crate::testkit::until;

/// 要找的字
const WORD: &str = "限流";
const OUTSIDE: &str = "aaaaaaaa-0000-4000-8000-000000000001";
/// 外部对话一共几轮，哪几轮问的话里有要找的字：头一处在打开时没读来的那几条里
const ROUNDS: usize = 160;
const MARKS: [usize; 5] = [3, 11, 20, 28, 39];

fn label(window: &Window, id: impl Into<ElementId>) -> String {
    (window.try_find(id))
        .and_then(|one| one.label().map(|label| label.to_string()))
        .unwrap_or_default()
}

/// 选着的是第几处。
fn picked(window: &Window) -> Option<usize> {
    (0..20usize).find(|at| {
        let hit = window.try_find(("search-hit", *at));
        hit.is_some_and(|one| one.selected() == Some(true))
    })
}

/// 假 Claude Code 的预设，配置目录是测试里的；里面有一个不是在 Kuai 里开的对话，目录是 `cwd`。
fn prepare(ui: &Ui, cwd: &Path) -> PathBuf {
    let (command, config) = fake_claude(ui);
    let home = config.to_string_lossy().into_owned();
    let args = ["preset", "add", "--name", "替身", "--program", "claude"];
    let more = ["--home", &*home, "--command", &*command];
    ui.kuai(&[&args[..], &more].concat());
    let cwd = cwd.to_string_lossy().into_owned();
    let (mut rows, mut parent) = (String::new(), Value::Null);
    for round in 0..ROUNDS {
        let asked = match MARKS.contains(&round) {
            true => format!("第 {round} 轮，{WORD}怎么做"),
            false => format!("第 {round} 轮"),
        };
        // 每轮都长，停的那一处要滚动才看得到
        let answer = "一段回答。\n\n".repeat(8);
        for (id, kind, text) in [("q", "user", asked), ("r", "assistant", answer)] {
            let id = format!("{id}{round}");
            let message = json!({"role": kind, "content": [{"type": "text", "text": text}]});
            let row = json!({"type": kind, "uuid": id, "parentUuid": parent, "cwd": cwd,
                "version": "2.1.353", "sessionId": OUTSIDE, "message": message});
            rows += &format!("{row}\n");
            parent = id.into();
        }
    }
    let name: String = (cwd.chars())
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let dir = config.join("projects").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{OUTSIDE}.jsonl")), rows).unwrap();
    config
}

fn settings() -> Settings {
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    settings
}

fn press_key(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) {
    in_window(cx, handle, |window, cx| window.press(key, cx));
}

/// 打开搜索页，搜 [`WORD`]，等头一张卡片标着 `tag`。
async fn search(cx: &mut TestAppContext, handle: AnyWindowHandle, tag: &'static str) {
    until(cx, handle, "左栏的「搜索对话」", settled("overview-search")).await;
    in_window(cx, handle, |window, cx| window.click("overview-search", cx));
    until(cx, handle, "搜索页", |window, _| {
        shown(window, "search-cards")
    })
    .await;
    // 上次的字选着：接着打就换掉
    in_window(cx, handle, |window, cx| window.input(WORD, cx));
    until(cx, handle, "搜到了", move |window, _| {
        shown(window, ("search-hit", 0usize)) && label(window, ("search-tag", 0usize)) == tag
    })
    .await;
}

/// 等查找条停在「第几处 / 共几处」，那一条在画面中间。
async fn stopped(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    ws: &Entity<Workspace>,
    count: &'static str,
    item: String,
) {
    let (page, last) = (
        ws.clone(),
        std::rc::Rc::new(std::cell::RefCell::new(String::new())),
    );
    let seen = last.clone();
    let id = SharedString::from(format!("chat-said-{item}"));
    until(cx, handle, "停在搜到的那一处", move |window, cx| {
        let found = page.read(cx).found(cx).unwrap_or_default();
        *seen.borrow_mut() = format!("{found:?}");
        let at = window.try_find(id.clone()).map(|one| one.bounds());
        let high = window.viewport_size().height;
        found.0 == count && at.is_some_and(|at| at.top() > high * 0.15 && at.bottom() < high * 0.95)
    })
    .await;
    println!("{}", last.borrow());
}

#[gpui_kit::test]
async fn 搜索对话_停在搜到的那一处_后退还在原处_继续外部对话_归档了也找得到(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    ui.own_home();
    let repo = changed_repo(&ui, "talks");
    prepare(&ui, &repo);
    let (handle, ws) = open_changes(&ui, settings(), &repo, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    let uuid = |at: usize| format!("q{at}");

    // 头三处，别的点开再列
    search(cx, handle, "外部对话").await;
    in_window(cx, handle, |window, _| {
        assert_eq!(label(window, ("search-title", 0usize)), "第 0 轮");
        assert!(!shown(window, ("search-hit", 3usize)));
        assert!(!shown(window, ("search-card", 1usize)));
        assert_eq!(picked(window), Some(0));
    });
    in_window(cx, handle, |window, cx| {
        window.click(("search-more", 0usize), cx)
    });
    until(cx, handle, "都列出来了", |window, _| {
        shown(window, ("search-hit", MARKS.len() - 1)) && !shown(window, ("search-more", 0usize))
    })
    .await;
    for _ in 0..3 {
        press_key(cx, handle, "down");
    }
    assert_eq!(in_window(cx, handle, |window, _| picked(window)), Some(3));

    // 打开它：停在第四处；换一处；先收查找条，再回搜索页，还是原样
    press_key(cx, handle, "enter");
    until(cx, handle, "外部对话", |window, _| {
        label(window, "outside-title") == "第 0 轮"
    })
    .await;
    stopped(cx, handle, &ws, "4 / 5", uuid(MARKS[3])).await;
    press_key(cx, handle, "shift-enter");
    stopped(cx, handle, &ws, "3 / 5", uuid(MARKS[2])).await;
    press_key(cx, handle, "escape");
    until(cx, handle, "查找条收了", |window, _| {
        shown(window, "outside-title") && !shown(window, "chat-find-count")
    })
    .await;
    press_key(cx, handle, "escape");
    until(cx, handle, "回到搜索页", |window, _| {
        picked(window) == Some(3) && !shown(window, "outside-title")
    })
    .await;

    // 继续：在原来的目录开一个会话，接着那个对话
    press_key(cx, handle, "enter");
    until(cx, handle, "能继续", |window, _| {
        ready(window, "outside-continue")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("outside-continue", cx)
    });
    let (id, item) = first_terminal(&ui, handle, cx).await;
    let command = item["start"]["command"].as_str().unwrap_or_default();
    assert!(command.contains(&format!("--resume {OUTSIDE}")), "{item}");
    assert!(fr_core::worktree::same_path(
        item["cwd"].as_str().unwrap_or_default(),
        &repo.to_string_lossy()
    ));
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).chat_shown(cx))
        .await;

    // 现在是开着的那个：没有「外部对话」，看着终端时打开也是对话
    until(cx, handle, "切换到终端的按钮", settled("hub-talk")).await;
    in_window(cx, handle, |window, cx| window.click("hub-talk", cx));
    cx.wait_for(handle, WAIT, |_, cx| !ws.read(cx).chat_shown(cx))
        .await;
    search(cx, handle, "").await;
    in_window(cx, handle, |window, cx| {
        window.click(("search-hit", 1usize), cx)
    });
    cx.wait_for(handle, WAIT, |_, cx| {
        ws.read(cx).chat_shown(cx) && ws.read(cx).shown_term_id(cx).as_deref() == Some(id.as_str())
    })
    .await;
    stopped(cx, handle, &ws, "2 / 5", uuid(MARKS[1])).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.go_back(window, cx))
    });
    until(cx, handle, "后退回到搜索页", |window, _| {
        picked(window) == Some(1)
    })
    .await;

    // 归档了：卡片跟着变，打开的是归档，Esc 回来
    ui.kuai(&["session", "archive", &id, "--yes"]);
    until(cx, handle, "标着已归档", |window, _| {
        label(window, ("search-tag", 0usize)) == "已归档"
    })
    .await;
    press_key(cx, handle, "enter");
    until(cx, handle, "归档的对话", |window, _| {
        ready(window, "archive-continue")
    })
    .await;
    stopped(cx, handle, &ws, "2 / 5", uuid(MARKS[1])).await;
    press_key(cx, handle, "escape");
    press_key(cx, handle, "escape");
    until(cx, handle, "又回到搜索页", |window, _| {
        picked(window) == Some(1)
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 在对话里查找_从快速打开去搜索对话(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    ui.own_home();
    let repo = changed_repo(&ui, "finds");
    prepare(&ui, &repo);
    let (handle, ws) = open_changes(&ui, settings(), &repo, cx).await;

    // 快速打开：没找到别的时也列着，回车就去搜
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.quick_open(window, cx))
    });
    until(cx, handle, "快速打开", |window, _| {
        shown(window, ("palette-item", 0usize))
    })
    .await;
    in_window(cx, handle, |window, cx| window.input(WORD, cx));
    until(cx, handle, "在对话中搜索", |window, _| {
        shown(window, "palette-talks") && !shown(window, ("palette-item", 1usize))
    })
    .await;
    press_key(cx, handle, "enter");
    until(cx, handle, "带着字搜到了", |window, cx| {
        shown(window, ("search-hit", 0usize)) && closed(window, cx)
    })
    .await;

    // 点「另有」以外的头一处进去，Ctrl+F 换别的字
    press_key(cx, handle, "enter");
    stopped(cx, handle, &ws, "1 / 5", format!("q{}", MARKS[0])).await;
    // 字选着
    in_window(cx, handle, |window, cx| window.input("第 39 轮", cx));
    stopped(cx, handle, &ws, "1 / 1", "q39".to_string()).await;
    press_key(cx, handle, "escape");
    until(cx, handle, "收了", |window, _| {
        !shown(window, "chat-find-count")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.find_commit(window, cx))
    });
    until(cx, handle, "又打开了", |window, _| {
        shown(window, "chat-find-count")
    })
    .await;

    // 看着末尾那一段时常驻进程重启了：重新连上以后，更早的经新的连接读
    press_key(cx, handle, "escape");
    press_key(cx, handle, "escape");
    until(cx, handle, "回到搜索页", settled("search-cards")).await;
    in_window(cx, handle, |window, cx| {
        window.press("ctrl-a", cx);
        window.input("第 150 轮", cx)
    });
    until(cx, handle, "只搜到一处", |window, _| {
        ready(window, ("search-hit", 0usize)) && !shown(window, ("search-hit", 1usize))
    })
    .await;
    press_key(cx, handle, "enter");
    stopped(cx, handle, &ws, "1 / 1", "q150".to_string()).await;
    let app = cx.update(|cx| fr_ui::presets::app(cx).unwrap());
    let conn = move |cx: &App| app.read(cx).live_conn(LOCAL);
    let old = cx.update(|cx| conn(cx).unwrap());
    ui.kuai(&["--stop"]);
    wait(cx, "重新连上", move |cx| {
        conn(cx).is_some_and(|new| !std::sync::Arc::ptr_eq(&new, &old))
    })
    .await;
    // 后面没有了：停在最近的前一处；再往后绕到头一处，它在没读来的里面
    in_window(cx, handle, |window, cx| window.input(WORD, cx));
    stopped(cx, handle, &ws, "5 / 5", format!("q{}", MARKS[4])).await;
    press_key(cx, handle, "enter");
    stopped(cx, handle, &ws, "1 / 5", format!("q{}", MARKS[0])).await;
    ui.finish(cx);
}
