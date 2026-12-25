//! 开不成对话的 AI 程序（agy：没有插件做它的会话组），一直是终端。

use super::tasks::Work;
use super::*;

const CONVERSATION: &str = "f52a339d-3cb6-42ce-a2ba-2dff222bdbf8";

/// 假的 agy：照它的样子写启动日志（会话号从那里认）、往终端报状态，一起来就能收字。起来的时刻、带的参数，
/// 收到的话和时刻记在主目录的 `agy.log`。
const AGY: &str = r#"
const fs = require("node:fs"), path = require("node:path");
const home = path.join(__dirname, "..", "..", "..");
const say = (body) => process.stdout.write(`\x1b]7501;${body}\x1b\\`);
const note = (what) => fs.appendFileSync(path.join(home, "agy.log"), JSON.stringify([Date.now(), what]) + "\n");
const args = process.argv.slice(2);
note({ args });
const at = args.indexOf("--conversation");
const id = at < 0 ? "CONVERSATION" : args[at + 1];
const logs = path.join(home, ".gemini", "antigravity-cli", "log");
fs.mkdirSync(logs, { recursive: true });
fs.writeFileSync(
  path.join(logs, `cli-${Date.now()}.log`),
  `I1 a.go:1] Starting language server process with pid ${process.pid}\nI1 a.go:2] Created conversation ${id}\n`,
);
const answer = (text) => {
  note({ text });
  say("state=working");
  console.log(`收到：${text}\r`);
  setTimeout(() => say("state=done"), 200);
};
process.stdin.setRawMode(true);
process.stdin.setEncoding("utf8");
let draft = "";
process.stdin.on("data", (data) => {
  for (const key of data.replace(/\x1b\[20[01]~/g, "")) {
    if (key !== "\r") draft += key;
    else if (draft) answer(draft), (draft = "");
  }
});
console.log("假的 agy\r");
say("state=idle");
const first = args.indexOf("-i");
if (first >= 0) answer(args[first + 1]);
"#;

/// 做 agy 会话组的插件：每次 `locate` 记下 kuaid 给的会话号，有了就用它。
const LOCATE: (&str, &str) = (
    r#"
protocol = 4
name = "located"
version = "0.1.0"
run = ["node", "main.js"]

[agent]
for = "agy"

[[agent.group]]
id = "session"
features = [{ id = "locate" }]

[[agent.group]]
id = "screen"
features = [{ id = "view" }]
"#,
    r#"
const fs = require("node:fs");
const { serve } = require("./kuai.js");

serve({
  "session.open": () => ({}),
  locate({ conversation }) {
    fs.appendFileSync(process.env.LOCATE_LOG, JSON.stringify(conversation ?? null) + "\n");
    return conversation ? { state: "bound", conversation, sure: true } : { state: "pending" };
  },
  view: () => ({ screen: "input", busy: "no", can_send: true, draft: { state: "empty" }, ask: { state: "none" } }),
});
"#,
);

/// `agy.log` 里的各条：时刻（毫秒）、写的。
fn noted(home: &Home) -> Vec<(u64, Value)> {
    let log = std::fs::read_to_string(home.dir.join("agy.log")).unwrap_or_default();
    log.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn set_up() -> Option<(Work, String)> {
    let mut home = Home::new()?;
    home.env.push(("FR_KUAID_TASK_TICK".into(), "300".into()));
    let command = fake_program(&mut home, "agy", &AGY.replace("CONVERSATION", CONVERSATION));
    Some((Work::at(home), command))
}

#[test]
fn 照进程认出的会话号交给插件() {
    let Some((mut work, command)) = set_up() else {
        return;
    };
    let log = work.home.write("locate.log", "");
    work.home.env.push(("LOCATE_LOG".into(), log.clone()));
    let home = &work.home;
    home.write("located/plugin.toml", LOCATE.0);
    home.write("located/main.js", LOCATE.1);
    let sdk = repo("plugins/sdk").join("kuai.js");
    std::fs::copy(sdk, home.dir.join("located/kuai.js")).unwrap();
    let dir = home.dir.join("located").to_string_lossy().into_owned();
    home.kuai(&["plugin", "add", &dir, "-q"]);
    home.kuai(&["plugin", "enable", "located", "--yes"]);

    let term = home.kuai(&["session", "new", "-q", "--", &command]);
    home.talking(&term, "idle");
    let told = std::fs::read_to_string(&log).unwrap();
    assert_eq!(
        told.lines().last(),
        Some(json!(CONVERSATION).to_string()).as_deref()
    );
    let shown = home.json(&["session", "show", &term]);
    assert_eq!(shown["talk"]["session"], CONVERSATION, "{shown}");
}

#[test]
fn 自己报就绪的_恢复时马上交话() {
    let Some((work, command)) = set_up() else {
        return;
    };
    let home = &work.home;
    let term = home.kuai(&["session", "new", "-q", "--", &command]);
    home.wait_or(
        "认出会话号后休眠",
        || home.run(&["session", "sleep", &term]).0.then_some(()),
        || home.run(&["session", "sleep", &term]).2,
    );
    home.kuai(&["session", "send", &term, "接着说", "--enter"]);
    let (came, _) = home.wait("收到休眠时说的", || {
        (noted(home).into_iter()).find(|(_, what)| what["text"] == "接着说")
    });
    let all = noted(home);
    let (up, again) = &all[1];
    assert_eq!(again["args"], json!(["--conversation", CONVERSATION]));
    // 没报状态的要等它起来满 5 秒
    assert!(came - up < 4500, "{all:?}");
}

#[test]
fn 定时任务_继续对话开成终端_算这次运行的() {
    let Some((work, command)) = set_up() else {
        return;
    };
    let home = &work.home;
    let preset = [
        "preset",
        "add",
        "-q",
        "--name",
        "替身",
        "--command",
        &command,
    ];
    let preset = home.kuai(&preset);
    let more = [
        "--model",
        "small",
        "--confirm",
        "read-only",
        "--prompt",
        "你好",
    ];
    work.add("问", &[&["--preset", preset.as_str()], &more[..]].concat());
    let id = work.start("问");
    let run = home.wait("认出会话号", || {
        Some(work.run(&id)).filter(|run| run["resume"] == CONVERSATION)
    });
    home.kuai(&["session", "close", run["term"].as_str().unwrap(), "--yes"]);
    home.wait("记成结束", || {
        (!work.run(&id)["ended"].is_null()).then_some(())
    });

    let next = home.api("task.continue", json!({ "run": id }));
    let next = next["id"].as_str().unwrap();
    // 命令还没起来时打的字归 shell
    home.wait("接着的起来了", || {
        let shown = home.json(&["session", "show", next]);
        (shown["hook"] == "ready").then_some(())
    });
    home.kuai(&["session", "send", next, "还在吗", "--enter"]);
    home.wait("接着的收到了", || {
        (noted(home).iter())
            .any(|(_, what)| what["text"] == "还在吗")
            .then_some(())
    });
    let all = noted(home);
    let args = (all.iter()).filter_map(|(_, what)| what["args"].as_array());
    let args: Vec<_> = args.collect();
    // 第一句话写在命令里（前面空一格，免得当成选项）还是起来后粘贴，看 shell
    let own = ["--model", "small", "--mode", "plan"];
    assert_eq!(json!(args[0][..4]), json!(own), "{all:?}");
    assert!(
        (all.iter()).any(|(_, what)| what["text"]
            .as_str()
            .is_some_and(|text| text.trim() == "你好")),
        "{all:?}"
    );
    let again = [&own[..], &["--conversation", CONVERSATION]].concat();
    assert_eq!(json!(args[1..]), json!([again]), "{all:?}");
    // 是终端，叫任务的名字；再点一次还是它
    let shown = home.json(&["session", "show", next]);
    assert_eq!(
        (&shown["kind"], &shown["label"]),
        (&json!("terminal"), &json!("问")),
        "{shown}"
    );
    assert_eq!(work.run(&id)["chat"], next);
    assert_eq!(home.api("task.continue", json!({ "run": id }))["id"], next);
    home.kuai(&["session", "close", next, "--yes"]);
    home.wait("可以再继续", || {
        work.run(&id)["chat"].is_null().then_some(())
    });
}
