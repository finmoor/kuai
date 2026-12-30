//! 过程里的图：摆在折起来的那一行下面，看大图时换上一张、下一张。

use gpui_kit::{App, SharedString, Window};
use serde_json::{Value, json};

use super::*;
use crate::testkit::until;

const CHAT: &str = "aaaaaaaa-0000-4000-8000-000000000002";
/// 1x1 的 PNG
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

/// 一个外部对话：问一句，读 `count` 张图，回答，做完了。
fn prepare(ui: &Ui, cwd: &Path, count: usize) {
    let (command, config) = fake_claude(ui);
    let home = config.to_string_lossy().into_owned();
    let args = ["preset", "add", "--name", "替身", "--program", "claude"];
    let more = ["--home", &*home, "--command", &*command];
    ui.kuai(&[&args[..], &more].concat());
    let cwd = cwd.to_string_lossy().into_owned();
    let (mut rows, mut parent) = (String::new(), Value::Null);
    let mut put = |id: String, kind: &str, more: Value| {
        let mut row = json!({"type": kind, "uuid": id, "parentUuid": parent, "cwd": cwd,
            "version": "2.1.353", "sessionId": CHAT});
        (row.as_object_mut().unwrap()).extend(more.as_object().unwrap().clone());
        rows += &format!("{row}\n");
        parent = id.into();
    };
    let message = |role: &str, part: Value| json!({"message": {"role": role, "content": [part]}});
    let text = |text: &str| json!({"type": "text", "text": text});
    put("q0".into(), "user", message("user", text("看看截图")));
    for at in 0..count {
        let tool = format!("tool{at}");
        let call = json!({"type": "tool_use", "id": tool, "name": "Read",
            "input": {"file_path": format!("/w/{at}.png")}});
        put(format!("c{at}"), "assistant", message("assistant", call));
        let image = json!({"type": "image",
            "source": {"type": "base64", "media_type": "image/png", "data": PNG}});
        let back = json!({"type": "tool_result", "tool_use_id": tool, "content": [image]});
        put(format!("t{at}"), "user", message("user", back));
    }
    put(
        "a0".into(),
        "assistant",
        message("assistant", text("看过了")),
    );
    let ended = json!({"subtype": "turn_duration", "durationMs": 1200});
    put("e0".into(), "system", ended);
    let name: String = (cwd.chars())
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let dir = config.join("projects").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{CHAT}.jsonl")), rows).unwrap();
}

#[gpui_kit::test]
async fn 过程里的图直接摆出来_大图能换上一张下一张(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    ui.own_home();
    let repo = changed_repo(&ui, "shots");
    prepare(&ui, &repo, 6);
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    until(cx, handle, "左栏的「搜索对话」", settled("overview-search")).await;
    in_window(cx, handle, |window, cx| window.click("overview-search", cx));
    until(cx, handle, "搜索页", |window, _| {
        shown(window, "search-cards")
    })
    .await;
    in_window(cx, handle, |window, cx| window.input("看看截图", cx));
    until(cx, handle, "搜到了", |window, _| {
        shown(window, ("search-hit", 0usize))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("search-hit", 0usize), cx)
    });

    // 六张都摆出来；过程还折着
    let key = "q0~fold~shots";
    let shot = |at: usize| SharedString::from(format!("chat-shown-{key}-{at}"));
    until(cx, handle, "图摆出来了", {
        let ids = [shot(0), shot(2), shot(5)];
        let mut last = Vec::new();
        move |window, _| {
            let now: Vec<_> = (ids.iter())
                .filter_map(|id| window.try_find(id.clone()))
                .filter(|one| one.visible())
                .map(|one| one.bounds())
                .collect();
            let still = now.len() == ids.len() && now == last;
            last = now;
            still
        }
    })
    .await;
    in_window(cx, handle, |window, _| {
        assert!(!shown(window, "zoom-next"));
    });

    // 点第二张；左右键换，到头了没有那边的箭头；Esc 关掉
    let arrows = |prev: bool, next: bool| {
        move |window: &mut Window, _: &mut App| {
            (shown(window, "zoom-prev"), shown(window, "zoom-next")) == (prev, next)
        }
    };
    in_window(cx, handle, |window, cx| window.click(shot(1), cx));
    until(cx, handle, "第二张", arrows(true, true)).await;
    // 加号放大，双击图回到适应窗口，换一张也是；看着大图按的键不进输入框
    let sized = |pick: fn(&str) -> bool| {
        move |window: &mut Window, _: &mut App| {
            let scale = window.try_find("zoom-scale");
            scale.is_some_and(|scale| scale.label().is_some_and(pick))
        }
    };
    until(cx, handle, "原来多大", sized(|now| now == "100%")).await;
    in_window(cx, handle, |window, cx| window.press("=", cx));
    until(cx, handle, "放大了", sized(|now| now == "125%")).await;
    in_window(cx, handle, |window, cx| window.click("zoom-in", cx));
    until(cx, handle, "又大一点", sized(|now| now == "156%")).await;
    in_window(cx, handle, |window, cx| {
        window.click("zoom-image", cx);
        window.click("zoom-image", cx);
    });
    until(cx, handle, "适应窗口", sized(|now| now == "100%")).await;
    in_window(cx, handle, |window, cx| window.press("=", cx));
    in_window(cx, handle, |window, cx| window.press("left", cx));
    until(cx, handle, "第一张", arrows(false, true)).await;
    until(cx, handle, "换了的从头来", sized(|now| now == "100%")).await;
    for _ in 0..5 {
        in_window(cx, handle, |window, cx| window.press("right", cx));
    }
    until(cx, handle, "最后一张", arrows(true, false)).await;
    in_window(cx, handle, |window, cx| window.click("zoom-prev", cx));
    until(cx, handle, "倒数第二张", arrows(true, true)).await;
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    until(cx, handle, "关了", arrows(false, false)).await;
    // 直接点一张
    in_window(cx, handle, |window, cx| window.click(shot(5), cx));
    until(cx, handle, "点的那张", arrows(true, false)).await;
    // 单击图也是关掉
    until(cx, handle, "画出来了", |window, _| {
        shown(window, "zoom-image")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("zoom-image", cx));
    until(cx, handle, "单击关了", arrows(false, false)).await;
}
