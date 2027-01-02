//! 自动写提交说明：按钮、下面那一行（取消、撤销、没写成的原因）、选程序和模型的弹层。
//!
//! 程序是替身，命令写完整的路径：照名字找会起到这台机器上装着的。

use gpui_kit::Window;
use serde_json::{Value, json};

use super::picks::tap;
use super::*;
use crate::testkit::{find_label, ready, shown, until};

/// 照旁边 `mode.json` 答：`answer` 是要答的，`hang` 不答，`login` 说没登录；`models` 是有几个模型。有 `part` 的（只有
/// claude）先写出这一段就停住，等 `mode.json` 里有了 `answer` 再答。
const FAKE: &str = r#"
const fs = require("node:fs");
const path = require("node:path");
const claude = process.argv[2] === "claude";
const args = process.argv.slice(3);
const mode = JSON.parse(fs.readFileSync(path.join(__dirname, "mode.json"), "utf8"));
const say = (value) => console.log(JSON.stringify(value));
if (args.includes("--input-format") || args.includes("app-server")) {
  const models = claude
    ? [{ value: "default", displayName: "Default", description: "大的" }, { value: "small", displayName: "Small", description: "小的" }]
    : Array.from({ length: 15 }, (_, at) => ({ id: `m-${at}`, displayName: `M ${at}`, description: "", isDefault: at === 2 }));
  require("node:readline").createInterface({ input: process.stdin }).on("line", (line) => {
    const ask = JSON.parse(line);
    if (claude) say({ type: "control_response", response: { subtype: "success", request_id: ask.request_id, response: { models, commands: [], current_permission_mode: "default" } } });
    else if (ask.id !== undefined) say({ id: ask.id, result: ask.method === "model/list" ? { data: models } : {} });
  });
} else {
  const prompt = fs.readFileSync(0, "utf8");
  fs.writeFileSync(path.join(__dirname, "asked.json"), JSON.stringify({ args, prompt }));
  if (mode.hang) setInterval(() => {}, 1000);
  else if (mode.login) {
    say({ type: "assistant", error: "authentication_failed" });
    say({ type: "result", subtype: "success", is_error: true, result: "Not logged in" });
    process.exitCode = 1;
  } else if (claude && mode.part) {
    say({ type: "stream_event", event: { type: "content_block_delta", delta: { type: "text_delta", text: mode.part } } });
    const wait = setInterval(() => {
      let now = {};
      // 正写着的读不全：下次再读
      try { now = JSON.parse(fs.readFileSync(path.join(__dirname, "mode.json"), "utf8")); } catch {}
      if (now.answer === undefined) return;
      clearInterval(wait);
      say({ type: "result", subtype: "success", is_error: false, result: now.answer });
    }, 50);
  } else if (claude) say({ type: "result", subtype: "success", is_error: false, result: mode.answer });
  else {
    say({ type: "item.completed", item: { type: "agent_message", text: mode.answer } });
    say({ type: "turn.completed", usage: {} });
  }
}
"#;

/// 放好两家的替身，预设指到它们。
pub(super) struct Fakes(PathBuf);

impl Fakes {
    pub(super) fn new(ui: &Ui) -> Fakes {
        let dir = ui.dir.join("fake");
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("one.js");
        std::fs::write(&script, FAKE).unwrap();
        for name in ["claude", "codex"] {
            let command = match cfg!(windows) {
                true => dir.join(format!("{name}.cmd")),
                false => dir.join(name),
            };
            let line = match cfg!(windows) {
                true => format!("@node \"{}\" {name} %*\r\n", script.display()),
                false => format!(
                    "#!/bin/sh\nexec node '{}' {name} \"$@\"\n",
                    script.display()
                ),
            };
            std::fs::write(&command, line).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            ui.kuai(&["preset", "set", name, "--hosts", "none"]);
            let command = command.to_string_lossy().replace('\\', "/");
            ui.kuai(&["preset", "add", "--name", name, "--command", &command]);
        }
        ui.kuai(&["oneshot", "set", "claude"]);
        let fakes = Fakes(dir);
        fakes.mode(json!({ "answer": "写好的说明" }));
        fakes
    }

    pub(super) fn mode(&self, mode: Value) {
        std::fs::write(self.0.join("mode.json"), mode.to_string()).unwrap();
    }

    /// 替身收到的。
    fn asked(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.0.join("asked.json")).unwrap()).unwrap()
    }
}

/// 说明框里是 `text`。
fn message(window: &Window, text: &str) -> bool {
    (window.elements().iter())
        .any(|one| one.label() == Some("提交说明") && one.value() == Some(text))
}

/// 说明框下面那一行现在写着的字。
fn says(window: &Window, text: &str) -> bool {
    find_label(window, text).is_some()
}

fn ls(ui: &Ui) -> Value {
    serde_json::from_str(&ui.kuai(&["oneshot", "status", "--json"])).unwrap()
}

#[gpui_kit::test]
async fn 写好换进说明框_撤销换回_取消和没登录不动说明(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let fakes = Fakes::new(&ui);
    let repo = changed_repo(&ui, "writer");
    let (handle, _) = open_changes(&ui, Ui::settings(), &repo, cx).await;
    // 没有已暂存的改动：灰着
    until(cx, handle, "写说明的按钮", |window, _| {
        shown(window, "commit-write")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        assert!(!ready(window, "commit-write"));
        window.within("unstaged").double_click(FIRST_FILE, cx)
    });
    until(cx, handle, "暂存以后能点", |window, _| {
        ready(window, "commit-write")
    })
    .await;

    // 说明框空着的：写完不说话
    in_window(cx, handle, |window, cx| window.click("commit-write", cx));
    until(cx, handle, "写好了", |window, _| {
        message(window, "写好的说明")
    })
    .await;
    assert!(fakes.asked()["prompt"].as_str().unwrap().contains("two"));
    until(cx, handle, "能提交", |window, _| ready(window, "commit")).await;
    in_window(cx, handle, |window, _| {
        assert!(!shown(window, "commit-writing-act"));
    });

    // 又写一次：换掉了原来的，能撤销
    fakes.mode(json!({ "answer": "第二次写的" }));
    in_window(cx, handle, |window, cx| window.click("commit-write", cx));
    until(cx, handle, "说换掉了", |window, _| {
        says(window, "已替换原有说明")
    })
    .await;
    assert!(in_window(cx, handle, |window, _| message(
        window,
        "第二次写的"
    )));
    in_window(cx, handle, |window, cx| {
        window.click("commit-writing-act", cx)
    });
    until(cx, handle, "那一行没了", |window, _| {
        !shown(window, "commit-writing-act")
    })
    .await;
    assert!(in_window(cx, handle, |window, _| message(
        window,
        "写好的说明"
    )));

    // 写的时候不能提交；取消了，说明不动
    fakes.mode(json!({ "hang": true }));
    in_window(cx, handle, |window, cx| window.click("commit-write", cx));
    until(cx, handle, "正在写", |window, _| {
        says(window, "正在生成…")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        assert!(!ready(window, "commit") && !ready(window, "commit-write"));
        window.click("commit-writing-act", cx)
    });
    until(cx, handle, "取消以后能提交", |window, _| {
        ready(window, "commit") && !shown(window, "commit-writing-act")
    })
    .await;
    assert!(in_window(cx, handle, |window, _| message(
        window,
        "写好的说明"
    )));

    // 正在提交：不能写，写了也是已经提交的
    let hooks = repo.join(".git").join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::write(hooks.join("pre-commit"), "#!/bin/sh\nsleep 2\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(hooks.join("pre-commit"), mode).unwrap();
    }
    in_window(cx, handle, |window, cx| window.click("commit", cx));
    until(cx, handle, "提交着时不能写", |window, _| {
        !ready(window, "commit-write") && message(window, "写好的说明")
    })
    .await;
    until(cx, handle, "提交好了", |window, _| message(window, "")).await;
    std::fs::remove_file(hooks.join("pre-commit")).unwrap();
    std::fs::write(repo.join("a.txt"), "four\n").unwrap();
    until(cx, handle, "又有改动", |window, _| {
        find_in(window, "unstaged", FIRST_FILE).is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.within("unstaged").double_click(FIRST_FILE, cx)
    });
    until(cx, handle, "暂存以后又能点", |window, _| {
        ready(window, "commit-write")
    })
    .await;

    // 没登录：写着原因，点开「AI 程序」
    fakes.mode(json!({ "login": true }));
    in_window(cx, handle, |window, cx| window.click("commit-write", cx));
    until(cx, handle, "说没登录", |window, _| {
        says(window, "生成失败：Claude Code 未登录") && shown(window, "commit-writing-act")
    })
    .await;
    assert!(in_window(cx, handle, |window, _| message(window, "")));
    in_window(cx, handle, |window, cx| {
        window.click("commit-writing-act", cx)
    });
    until(cx, handle, "打开了「AI 程序」", |window, _| {
        shown(window, "programs-refresh")
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 选程序和模型_存在主机上_照它写(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let fakes = Fakes::new(&ui);
    let repo = changed_repo(&ui, "writer-pick");
    let (handle, _) = open_changes(&ui, Ui::settings(), &repo, cx).await;
    // 点开是现在用的那家的模型。设置还没读到时小箭头点不动
    until(cx, handle, "点开选程序的弹层", |window, cx| {
        let open = shown(window, "ai-pick");
        if !open && shown(window, "commit-writer") {
            window.click("commit-writer", cx);
        }
        open
    })
    .await;
    until(cx, handle, "Claude Code 的模型", |window, _| {
        says(window, "Small") && says(window, "默认")
    })
    .await;
    // 换一家：弹层不关，换成它的模型
    tap(cx, handle, "ai-seat", "codex").await;
    until(cx, handle, "Codex 的模型", |window, _| {
        says(window, "M 3") && !says(window, "Small")
    })
    .await;
    let using = |ui: &Ui| {
        let using = ls(ui)["using"].clone();
        (using["program"].clone(), using["model"].clone())
    };
    assert_eq!(using(&ui), (json!("codex"), Value::Null));
    // 多了有搜索框，直接打字，按 Enter 选头一个
    in_window(cx, handle, |window, cx| window.input("m-1", cx));
    until(cx, handle, "照字挑", |window, _| {
        says(window, "M 1") && !says(window, "M 2")
    })
    .await;
    in_window(cx, handle, |window, cx| window.press("enter", cx));
    until(cx, handle, "弹层关上了", |window, _| {
        !shown(window, "ai-pick")
    })
    .await;
    until(cx, handle, "存在主机上", |_, _| {
        using(&ui) == (json!("codex"), json!("m-1"))
    })
    .await;

    // 照选的写
    in_window(cx, handle, |window, cx| {
        window.within("unstaged").double_click(FIRST_FILE, cx)
    });
    until(cx, handle, "暂存以后能点", |window, _| {
        ready(window, "commit-write")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("commit-write", cx));
    until(cx, handle, "写好了", |window, _| {
        message(window, "写好的说明")
    })
    .await;
    let asked = fakes.asked()["args"].to_string();
    assert!(asked.contains("m-1"), "{asked}");
    ui.finish(cx);
}
