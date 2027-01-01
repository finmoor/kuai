//! 程序问了、没停下来等的提问（替身 Codex 的 `/ask`）：卡片能只答几题、能先收起来，收着时输入框照常发消息。

use gpui_kit::SharedString;

use super::*;
use crate::testkit::until;

/// 替身 Codex 开的一个对话。
fn talk(ui: &Ui, repo: &Path) -> String {
    let dir = ui.dir.join("fake-codex");
    let config = dir.join("config");
    std::fs::create_dir_all(&config).unwrap();
    let exe = dir.join(format!("codex{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(own_kuaid(ui), &exe).unwrap();
    let command = format!("{} fake-threads", exe.display());
    let config = config.to_string_lossy();
    let add = ["preset", "add", "--name", "codex-later", "--program"];
    let how = ["codex", "--home", &config, "--command", &command];
    ui.kuai(&[&add[..], &how].concat());
    let cwd = repo.to_string_lossy();
    let new = ["session", "new", "-q", "--chat", "codex-later", "--cwd"];
    let term = ui.kuai(&[&new[..], &[&*cwd]].concat());
    term.trim().to_string()
}

#[gpui_kit::test]
async fn 问了不等的提问_只答一题_收起来照常发消息(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "later");
    let (handle, ws) = open_changes(&ui, Ui::settings(), &repo, cx).await;
    let term = talk(&ui, &repo);
    first_terminal(&ui, handle, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    until(cx, handle, "对话页", |_, cx| ws.read(cx).chat_shown(cx)).await;
    let screen = || ui.kuai(&["session", "capture", &term, "--area", "screen"]);
    let idle = || {
        let shown = ui.kuai(&["session", "show", &term, "--json"]);
        let shown: serde_json::Value = serde_json::from_str(&shown).unwrap_or_default();
        shown["talk"]["status"] == "idle"
    };
    wait(cx, "起来了", |_| idle()).await;

    ui.kuai(&["session", "send", &term, "/ask", "--enter"]);
    until(cx, handle, "提问的卡片", |window, _| {
        shown(window, "chat-q-later") && shown(window, SharedString::from("chat-q-0-1"))
    })
    .await;
    // 只答第一题：它从卡片里去掉，剩两题
    in_window(cx, handle, |window, cx| {
        window.click(SharedString::from("chat-q-0-1"), cx)
    });
    in_window(cx, handle, |window, cx| window.click("chat-q-submit", cx));
    wait(cx, "终端里剩两题", |_| {
        screen().contains("? 2 questions")
    })
    .await;
    until(cx, handle, "卡片剩两题", |window, _| {
        !shown(window, SharedString::from("chat-q-2-0"))
            && shown(window, SharedString::from("chat-q-0-0"))
            && !shown(window, "chat-tucked")
    })
    .await;

    // 收起来：剩一行，输入框写的是一句话
    in_window(cx, handle, |window, cx| window.click("chat-q-later", cx));
    until(cx, handle, "收起来", |window, _| {
        shown(window, "chat-tucked") && !shown(window, "chat-ask")
    })
    .await;
    super::drafts::write(handle, "输入消息", "先别删旧的", cx);
    in_window(cx, handle, |window, cx| window.click("chat-send", cx));
    wait(cx, "这句话发出去了", |_| {
        screen().contains("收到：先别删旧的")
    })
    .await;
    assert!(screen().contains("? 2 questions"), "{}", screen());

    // 点开，跳过
    in_window(cx, handle, |window, cx| window.click("chat-tucked", cx));
    until(cx, handle, "又打开", |window, _| {
        shown(window, "chat-q-skip")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("chat-q-skip", cx));
    until(cx, handle, "没有要答的了", |window, _| {
        !shown(window, "chat-ask") && !shown(window, "chat-tucked")
    })
    .await;
    wait(cx, "终端里也没了", |_| !screen().contains("question")).await;

    // 又问一遍：「其他」在它下面写，没有选项的那题本来就有一格
    ui.kuai(&["session", "send", &term, "/ask", "--enter"]);
    until(cx, handle, "又问了", |window, _| {
        shown(window, SharedString::from("chat-q-2-own"))
            && !shown(window, SharedString::from("chat-q-0-own"))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(SharedString::from("chat-q-0-other"), cx)
    });
    until(cx, handle, "「其他」下面的输入框", |window, _| {
        shown(window, SharedString::from("chat-q-0-own"))
    })
    .await;
    // 没写就交：说清楚
    in_window(cx, handle, |window, cx| window.click("chat-q-submit", cx));
    until(cx, handle, "差什么", |window, _| {
        let all = window.elements();
        let mut said = all.iter().filter_map(|one| one.label());
        said.any(|said| said.contains("请填写答案"))
    })
    .await;
    // 光标已经在里面：直接打字，回车交上去
    in_window(cx, handle, |window, cx| window.input("存到 NAS", cx));
    until(cx, handle, "打进去了", |window, _| {
        let all = window.elements();
        all.iter().any(|one| one.value() == Some("存到 NAS"))
    })
    .await;
    in_window(cx, handle, |window, cx| window.press("enter", cx));
    until(cx, handle, "终端里剩两题", |_, _| {
        screen().contains("? 2 questions")
    })
    .await;
    wait(cx, "写的答案交上去了", |_| {
        record(&ui).contains("存到 NAS")
    })
    .await;
    ui.kuai(&["session", "close", &term, "-y"]);
    ui.finish(cx);
}

/// 替身 Codex 的全部记录。
fn record(ui: &Ui) -> String {
    fn read(dir: &Path, into: &mut String) {
        for one in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            match one.path().is_dir() {
                true => read(&one.path(), into),
                false => into.push_str(&std::fs::read_to_string(one.path()).unwrap_or_default()),
            }
        }
    }
    let mut all = String::new();
    read(&ui.dir.join("fake-codex").join("config"), &mut all);
    all
}
