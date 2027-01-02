//! 一次性问答（`kuai oneshot`）和写提交说明（`kuai repo message`）：Claude Code、Codex 是替身的程序，
//! OpenCode 是替身的后台服务，`pi` 是装上的插件。

use super::*;

/// 收到的参数、提示词、目录写进旁边的 `asked.json`；照 `mode` 文件答：`login`、`limit`、`hang`（不答），别的是
/// 要答的话。`name` 决定用哪家的写法。
const FAKE: &str = r#"
const fs = require("node:fs");
const path = require("node:path");
const file = (name) => path.join(__dirname, name);
const say = (value) => console.log(JSON.stringify(value));
const prompt = fs.readFileSync(0, "utf8");
fs.writeFileSync(file("asked.json"), JSON.stringify({ args: process.argv.slice(2), prompt, cwd: process.cwd(), dir: process.env.CLAUDE_CONFIG_DIR }));
const mode = fs.existsSync(file("mode")) ? fs.readFileSync(file("mode"), "utf8") : "OK";
const claude = __dirname.endsWith("claude");
const result = (text, wrong) => say({ type: "result", subtype: "success", is_error: Boolean(wrong), result: text });
const failed = (message) => say({ type: "turn.failed", error: { message } });
if (mode === "hang") {
  setInterval(() => fs.appendFileSync(file("beat"), "."), 50);
} else if (mode === "login") {
  if (claude) {
    say({ type: "assistant", error: "authentication_failed" });
    result("Not logged in · Please run /login", true);
  } else failed("unexpected status 401 Unauthorized: Missing bearer");
  process.exitCode = 1;
} else if (mode === "limit") {
  if (claude) result("You've hit your limit · resets 3pm", true);
  else failed("You've hit your usage limit.");
  process.exitCode = 1;
} else if (claude) {
  say({ type: "system", subtype: "init" });
  result(mode);
} else {
  say({ type: "item.completed", item: { type: "agent_message", text: mode } });
  say({ type: "turn.completed", usage: {} });
}
"#;

const PI: &str = r#"
const fs = require("node:fs");
const path = require("node:path");
const prompt = fs.readFileSync(0, "utf8");
fs.writeFileSync(path.join(__dirname, "asked.json"), JSON.stringify({ args: process.argv.slice(2), prompt }));
const say = (value) => console.log(JSON.stringify(value));
const words = { role: "assistant", content: [{ type: "text", text: "pi 写的" }], stopReason: "stop" };
say({ type: "message_update", message: words, assistantMessageEvent: { type: "text_delta", delta: "pi 写的" } });
say({ type: "message_end", message: words });
say({ type: "agent_settled" });
"#;

/// 装着三家替身的一台，和里面的一个仓库。
struct Desk {
    home: Home,
    root: PathBuf,
}

impl Desk {
    fn new() -> Option<Desk> {
        let mut home = Home::new()?;
        let mut commands = Vec::new();
        for name in ["claude", "codex"] {
            commands.push(fake_program(&mut home, name, FAKE));
        }
        // 只为看着像装了：真去起它就是没连上替身的服务
        for name in ["opencode", "pi"] {
            fake_program(&mut home, name, "process.exit(1)");
        }
        // 起替身要写完整的路径：Windows 上程序的 `PATH` 是照系统的重新拼的
        for (name, command) in ["claude", "codex"].into_iter().zip(&commands) {
            home.kuai(&["preset", "set", name, "--hosts", "none"]);
            home.kuai(&["preset", "add", "--name", name, "--command", command]);
        }
        for name in ["opencode", "pi"] {
            home.kuai(&["preset", "set", name, "--hosts", "none"]);
        }
        // 用户名长的、带括号的 Windows 电脑，临时目录是这样的；空的 MCP 配置写在里面，路径是参数
        let temp = home.dir.join("LONGNA~1 (x)");
        std::fs::create_dir_all(&temp).unwrap();
        for name in ["TEMP", "TMP"] {
            (home.env).push((name.into(), temp.to_string_lossy().into_owned()));
        }
        home.stop();
        let root = home.dir.join("app");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        Some(Desk { home, root })
    }

    /// 起替身 `name` 的预设的编号。
    fn preset(&self, name: &str) -> String {
        let list = self.home.json(&["preset", "list"]);
        let mut items = list["items"].as_array().unwrap().iter();
        let own = items.find(|one| one["name"] == name).unwrap();
        own["id"].as_str().unwrap().to_string()
    }

    /// 替身 `program` 照 `mode` 答。
    fn mode(&self, program: &str, mode: &str) {
        (self.home).write(&format!("bin/node_modules/fake-{program}/mode"), mode);
    }

    /// 替身 `program` 收到的。
    fn asked(&self, program: &str) -> Value {
        let file = format!("bin/node_modules/fake-{program}/asked.json");
        serde_json::from_slice(&std::fs::read(self.home.dir.join(file)).unwrap()).unwrap()
    }

    fn message(&self, more: &[&str]) -> String {
        let root = self.root.to_string_lossy();
        self.home
            .kuai(&[&["repo", "message", &root], more].concat())
    }

    /// 没写成：报的错，和是哪一种（`why`）。
    fn refused(&self, more: &[&str]) -> (String, Value) {
        let root = self.root.to_string_lossy();
        let args = [&["repo", "message", &root, "--json"], more].concat();
        let (ok, out, err) = self.home.run(&args);
        assert!(!ok, "{out}");
        let said: Value = serde_json::from_str(&out).unwrap_or_else(|_| panic!("{out}\n{err}"));
        let text = err.strip_prefix("kuai: ").unwrap_or(&err);
        (text.to_string(), said["why"].clone())
    }
}

fn has(asked: &Value, args: &[&str]) -> bool {
    let all: Vec<&str> = (asked["args"].as_array().unwrap().iter())
        .map(|arg| arg.as_str().unwrap())
        .collect();
    all.windows(args.len()).any(|some| some == args)
}

#[test]
fn 写提交说明() {
    let Some(desk) = Desk::new() else { return };
    let home = &desk.home;
    let (text, why) = desk.refused(&[]);
    assert_eq!((text.as_str(), why), ("没有已暂存的改动", json!("nothing")));

    // 还没有提交的仓库：照现在的语言写
    home.write("app/a.txt", "一\n");
    git(&desk.root, &["add", "."]);
    desk.mode("claude", "```\n加上 a.txt  \r\n\r\n- 只有一行\n```\n");
    assert_eq!(desk.message(&[]), "加上 a.txt\n\n- 只有一行");
    let asked = desk.asked("claude");
    for args in [
        &["-p"][..],
        &["--tools", ""],
        &["--safe-mode"],
        &["--no-session-persistence"],
        &["--strict-mcp-config", "--mcp-config"],
    ] {
        assert!(has(&asked, args), "{args:?}：{asked}");
    }
    assert!(!has(&asked, &["--model"]));
    // 在一个空目录里问，提示词不在命令行里
    let cwd = Path::new(asked["cwd"].as_str().unwrap());
    assert!(cwd.ends_with(".kuai/run/ask"), "{cwd:?}");
    assert_eq!(std::fs::read_dir(cwd).unwrap().count(), 0);
    let prompt = asked["prompt"].as_str().unwrap();
    assert!(prompt.contains("Write in Chinese"), "{prompt}");
    assert!(prompt.contains("A +1 -0 a.txt\n") && prompt.contains("\n+一\n"));

    // 有了提交：照最近几条的写法，签名不给它看
    let signed = "修复 登录：失败后重试\n\nCo-Authored-By: t <t@example.com>";
    git(&desk.root, &["commit", "-q", "-m", signed]);
    home.write("app/a.txt", "二\n");
    git(&desk.root, &["add", "."]);
    // 没暂存的不算
    home.write("app/b.txt", "没暂存\n");
    home.write("app/a.txt", "三\n");
    desk.message(&[]);
    let prompt = desk.asked("claude")["prompt"].as_str().unwrap().to_string();
    assert!(
        prompt.contains("<recent>\n修复 登录：失败后重试\n</recent>"),
        "{prompt}"
    );
    assert!(prompt.contains("-一\n+二\n"), "{prompt}");
    assert!(
        !prompt.contains('三')
            && !prompt.contains("b.txt")
            && !prompt.contains("Co-Authored-By: t")
    );
    // 修改上次提交：连它的改动一起，原来的说明也给
    desk.message(&["--amend"]);
    let prompt = desk.asked("claude")["prompt"].as_str().unwrap().to_string();
    assert!(
        prompt.contains("A +1 -0 a.txt\n") && prompt.contains("\n+二\n"),
        "{prompt}"
    );
    assert!(
        prompt.contains("<current>\n修复 登录：失败后重试\n</current>"),
        "{prompt}"
    );

    // 太大的截断：小文件给全，各个文件的行数都在
    let long = "一行挺长的内容，重复很多遍\n".repeat(20_000);
    home.write("app/大.txt", &long);
    home.write("app/小.txt", "小的\n");
    git(&desk.root, &["add", "."]);
    let root = desk.root.to_string_lossy();
    let made = home.json(&["repo", "message", &root]);
    assert_eq!(
        (&made["cut"], &made["using"]),
        (
            &json!(true),
            &json!({ "program": "claude", "preset": desk.preset("claude") })
        )
    );
    let prompt = desk.asked("claude")["prompt"].as_str().unwrap().to_string();
    assert!(prompt.len() < 80 << 10, "{}", prompt.len());
    for part in [
        "A +20000 -0 大.txt\n",
        "A +1 -0 小.txt\n",
        "\n+小的\n",
        "[truncated]\n",
    ] {
        assert!(prompt.contains(part), "{part}");
    }
    let (_, _, err) = home.run(&["repo", "message", &root]);
    assert_eq!(err, "改动较多，Claude Code 仅读取了其中一部分。");
}

#[test]
fn 一次性问答_各家() {
    let Some(mut desk) = Desk::new() else { return };
    // 替身的 OpenCode 后台服务
    let tried = AtomicU32::new(0);
    let server = Server::new(move |asked| match asked.line.as_str() {
        "GET /api/info" => (200, json!({ "version": "2.5.1" })),
        "POST /api/experimental/generate/text" if asked.body["model"].is_null() => {
            // 服务刚起来：先是模型没加载完，接着是登录没加载完
            match tried.fetch_add(1, Ordering::Relaxed) {
                0 => {
                    let text = "No model specified and no supported model is available";
                    (500, json!({ "message": text }))
                }
                1 => (400, json!({ "message": "Missing scopes" })),
                _ => (200, json!({ "data": { "text": " opencode 写的\n" } })),
            }
        }
        "POST /api/experimental/generate/text" => (429, json!({ "message": "Too many requests" })),
        _ => (404, json!({})),
    });
    let service = json!({ "url": server.url, "password": "pw" }).to_string();
    desk.home.write("state/opencode/service.json", &service);
    let state = desk.home.dir.join("state").to_string_lossy().into_owned();
    desk.home.env.push(("XDG_STATE_HOME".into(), state));
    // 用户配的 MCP 服务：起 Codex 时逐个关掉
    let codex = desk.home.write(
        "codex/config.toml",
        "[mcp_servers.docs]\ncommand = \"docs\"\n",
    );
    let codex = Path::new(&codex)
        .parent()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    desk.home.env.push(("CODEX_HOME".into(), codex));
    desk.home.stop();
    let home = &desk.home;
    home.write("app/a.txt", "一\n");
    git(&desk.root, &["add", "."]);

    // 没指定的：排在最前面的预设
    let setting = home.json(&["oneshot", "status"]);
    let claude = desk.preset("claude");
    let codex = desk.preset("codex");
    assert_eq!(
        setting["using"],
        json!({ "program": "claude", "preset": claude })
    );
    assert_eq!(setting["chosen"], Value::Null);
    // 起它的命令照各自的预设
    let presets = home.json(&["preset", "list"]);
    let command = |id: &str| {
        let own = |one: &&Value| one["id"] == id;
        let preset = presets["items"].as_array().unwrap().iter().find(own);
        preset.unwrap()["command"].clone()
    };
    let rows: Vec<Value> = (setting["programs"].as_array().unwrap().iter())
        .map(|one| {
            json!([
                one["program"],
                one["preset"],
                one["installed"],
                one["command"]
            ])
        })
        .collect();
    // 隐藏了的预设也用得上：这家没有别的
    assert_eq!(
        json!(rows),
        json!([
            ["claude", claude, true, command(&claude)],
            ["codex", codex, true, command(&codex)],
            ["opencode", "opencode", true, command("opencode")],
            ["pi", "pi", true, command("pi")],
        ])
    );
    // 能换速度的只有 Codex
    let tiers = |at: usize| setting["programs"][at]["tiers"].clone();
    assert_eq!((tiers(0), tiers(1)), (Value::Null, json!(true)));
    assert!(home.kuai(&["oneshot", "status"]).contains("使用中（自动）"));
    // 设了默认预设的先用它
    home.kuai(&["preset", "default", &desk.preset("codex")]);
    let using = &home.json(&["oneshot", "status"])["using"];
    assert_eq!(using, &json!({ "program": "codex", "preset": codex }));
    home.kuai(&["preset", "default", "--none"]);

    desk.mode("codex", "codex 写的");
    let more = ["--effort", "high", "--tier", "priority"];
    home.kuai(&[&["oneshot", "set", "codex", "--model", "gpt-5"][..], &more].concat());
    assert_eq!(desk.message(&[]), "codex 写的");
    let asked = desk.asked("codex");
    for args in [
        &["exec", "--json", "--ephemeral"][..],
        &["--model", "gpt-5"],
        &["-c", "model_reasoning_effort=high"],
        &["-c", "service_tier=priority"],
        &["-c", "mcp_servers.docs.enabled=false"],
        &["-c", "features.hooks=false"],
        &["-"],
    ] {
        assert!(has(&asked, args), "{args:?}：{asked}");
    }
    // 只这一次换一家、换个模型，设置不变
    assert_eq!(desk.message(&["--program", "opencode"]), "opencode 写的");
    desk.mode("claude", "claude 写的");
    assert_eq!(
        desk.message(&["--program", "claude", "--model", "haiku"]),
        "claude 写的"
    );
    assert!(has(&desk.asked("claude"), &["--model", "haiku"]));
    desk.message(&["--model", "gpt-6"]);
    assert!(has(&desk.asked("codex"), &["--model", "gpt-6"]));
    // 重起以后还在
    home.stop();
    let chosen = &home.json(&["oneshot", "status"])["chosen"];
    let kept = json!({ "program": "codex", "preset": codex, "model": "gpt-5", "effort": "high", "tier": "priority" });
    assert_eq!(chosen, &kept);
    // 同一个程序的另一个预设：用它的命令、它的账号；删了以后换回这家排在前面的
    let work = desk.home.dir.join("work").to_string_lossy().into_owned();
    let run = command(&claude).as_str().unwrap().to_string();
    let add = ["preset", "add", "--name", "claude 工作", "--command", &run];
    home.kuai(&[&add[..], &["--home", &work]].concat());
    home.kuai(&["oneshot", "set", "claude 工作"]);
    let second = desk.preset("claude 工作");
    let using = &home.json(&["oneshot", "status"])["using"];
    assert_eq!(using, &json!({ "program": "claude", "preset": second }));
    desk.mode("claude", "工作账号写的");
    assert_eq!(desk.message(&[]), "工作账号写的");
    assert_eq!(desk.asked("claude")["dir"], json!(work));
    home.kuai(&["preset", "delete", &second, "--yes"]);
    let using = &home.json(&["oneshot", "status"])["using"];
    assert_eq!(using, &json!({ "program": "claude", "preset": claude }));
    home.kuai(&["oneshot", "set", "codex"]);

    // 没登录、到了上限，各家说法不一样
    for (program, mode, text, why) in [
        ("claude", "login", "Claude Code 未登录", "login"),
        (
            "claude",
            "limit",
            "Claude Code 已达到用量上限：You've hit your limit · resets 3pm",
            "limit",
        ),
        ("codex", "login", "Codex 未登录", "login"),
        (
            "codex",
            "limit",
            "Codex 已达到用量上限：You've hit your usage limit.",
            "limit",
        ),
    ] {
        desk.mode(program, mode);
        let (said, kind) = desk.refused(&["--program", program]);
        assert_eq!((said.as_str(), kind), (text, json!(why)));
    }
    let (said, why) = desk.refused(&["--program", "opencode", "--model", "openai/gpt-6"]);
    assert!(said.starts_with("OpenCode 已达到用量上限"), "{said}");
    assert_eq!(why, "limit");

    // 没有这一样的不行
    assert!(
        home.fails(&["oneshot", "set", "agy"])
            .contains("不支持一次性问答")
    );
    home.kuai(&["oneshot", "clear"]);
    assert_eq!(home.json(&["oneshot", "status"])["chosen"], Value::Null);
}

#[test]
fn 一次性问答_pi() {
    let Some(mut home) = Home::new() else { return };
    let command = fake_program(&mut home, "pi", PI);
    home.kuai(&["preset", "add", "--name", "work", "--command", &command]);
    home.write("app/a.txt", "一\n");
    let root = home.dir.join("app");
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["add", "."]);
    home.kuai(&["oneshot", "set", "pi", "--model", "openai/m"]);
    assert_eq!(
        home.kuai(&["repo", "message", &root.to_string_lossy()]),
        "pi 写的"
    );
    let asked = std::fs::read(home.dir.join("bin/node_modules/fake-pi/asked.json")).unwrap();
    let asked: Value = serde_json::from_slice(&asked).unwrap();
    for args in [
        &["-p", "--mode", "json", "--no-session"][..],
        &["--no-tools", "--no-mcp"],
        &["--model", "openai/m"],
    ] {
        assert!(has(&asked, args), "{asked}");
    }
    assert!(asked["prompt"].as_str().unwrap().contains("a.txt"));
}

#[test]
fn 一次性问答_没装_取消() {
    let Some(mut desk) = Desk::new() else { return };
    desk.home.write("app/a.txt", "一\n");
    git(&desk.root, &["add", "."]);

    // 不等了：起的程序跟着结束
    desk.mode("claude", "hang");
    let root = desk.root.to_string_lossy().into_owned();
    let mut asking = (desk.home.command().args(["repo", "message", &root]))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // 活着时一直在写
    let file = desk.home.dir.join("bin/node_modules/fake-claude/beat");
    let beat = || std::fs::metadata(&file).map_or(0, |file| file.len());
    desk.home.wait("问到了", || (beat() > 5).then_some(()));
    asking.kill().unwrap();
    let _ = asking.wait();
    desk.home.wait("程序结束", || {
        let before = beat();
        std::thread::sleep(Duration::from_secs(1));
        (beat() == before).then_some(())
    });

    // 一家也没装
    let empty = desk.home.dir.join("empty").to_string_lossy().into_owned();
    desk.home.env.retain(|(name, _)| name != "FR_TEST_PATH");
    desk.home.env.push(("FR_TEST_PATH".into(), empty));
    desk.home.stop();
    for name in ["claude", "codex"] {
        (desk.home).kuai(&["preset", "delete", &desk.preset(name), "--yes"]);
    }
    let (said, why) = desk.refused(&[]);
    let text = "没有可用的程序。请安装以下任一程序：Claude Code、Codex、OpenCode、pi";
    assert_eq!((said.as_str(), why), (text, json!("program")));
    let (said, why) = desk.refused(&["--program", "codex"]);
    assert_eq!((said.as_str(), why), ("Codex 未安装", json!("program")));
}
