//! 会话状态的订阅，和照它算工时的 `worklog`。

use super::*;

/// 收到的状态一行一条记下来：哪一次起的、第几件、会话、程序、状态、是不是补的。
const RECORD: (&str, &str) = (
    "resident = true\n[events]\nsubscribe = [\"session\"]\n",
    r#"
const fs = require("node:fs"), path = require("node:path");
const { dataDir, serve } = require("./kuai.js");
serve({
  "events.push"({ events }) {
    const lines = events.map((one) => JSON.stringify({ pid: process.pid, ...one }) + "\n");
    fs.appendFileSync(path.join(dataDir(), "events.jsonl"), lines.join(""));
  },
});
"#,
);

/// 记下来的各条。
fn heard(home: &Home) -> Vec<Value> {
    let file = home.dir.join(".kuai/plugin-data/record/events.jsonl");
    let text = std::fs::read_to_string(file).unwrap_or_default();
    (text.lines())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn 会话的状态_变了各来一条_起来先给一遍现有的() {
    let Some(pi) = Pi::new() else { return };
    let home = &pi.home;
    let shell = home.kuai(&["session", "new", "-q"]);
    commands::dev(home, "record", RECORD.0, RECORD.1);
    let show = home.kuai(&["plugin", "show", "record"]);
    assert!(show.contains("record"), "{show}");

    // 变成这样的最后一条
    let until = |term: &str, state: &str| {
        home.wait(state, || {
            let all = heard(home);
            let last = all.into_iter().rfind(|one| one["session"]["id"] == term)?;
            (last["state"] == state).then_some(last)
        })
    };
    let first = until(&shell, "idle");
    assert_eq!(first["first"], true, "{first}");
    assert_eq!(first["kind"], "session", "{first}");
    assert!(first["session"].get("program").is_none(), "{first}");

    let term = pi.open("states", json!({}));
    let idle = until(&term, "idle");
    assert!(idle.get("first").is_none(), "{idle}");
    pi.send(&term, "慢慢来");
    let running = until(&term, "running");
    assert_eq!(running["session"]["program"], "pi-agent/pi", "{running}");
    assert_eq!(running["session"]["cwd"], json!(pi.code), "{running}");
    home.api("chat.cancel", json!({ "id": term }));
    until(&term, "idle");
    pi.send(&term, "问我");
    until(&term, "waiting");

    // 编号往上走，一样的不重复报
    let all = heard(home);
    let seqs: Vec<u64> = all.iter().map(|one| one["seq"].as_u64().unwrap()).collect();
    assert!(seqs.is_sorted_by(|a, b| a < b), "{seqs:?}");
    let states: Vec<&str> = (all.iter())
        .filter(|one| one["session"]["id"] == term && one["session"]["program"] != Value::Null)
        .map(|one| one["state"].as_str().unwrap())
        .collect();
    assert!(states.windows(2).all(|two| two[0] != two[1]), "{states:?}");

    // 插件退出又起来：从头给开着的，普通终端结束的不在里面
    home.kuai(&["session", "close", &shell, "-y"]);
    until(&shell, "closed");
    let pid = all[0]["pid"].as_u64().unwrap();
    end(pid as u32);
    let again = home.wait("又起来了", || {
        let all: Vec<Value> = heard(home);
        let fresh: Vec<Value> = (all.into_iter()).filter(|one| one["pid"] != pid).collect();
        (!fresh.is_empty()).then_some(fresh)
    });
    assert_eq!(again.len(), 1, "{again:?}");
    assert_eq!(
        (
            &again[0]["session"]["id"],
            &again[0]["state"],
            &again[0]["first"]
        ),
        (&json!(term), &json!("waiting"), &json!(true)),
        "{again:?}"
    );
}

/// 结束插件的进程（测试自己起的那个 kuaid 起的）。
fn end(pid: u32) {
    let done = match cfg!(windows) {
        true => Command::new("taskkill")
            .args(["/f", "/pid", &pid.to_string()])
            .output(),
        false => Command::new("kill").arg(pid.to_string()).output(),
    };
    assert!(done.unwrap().status.success());
}

#[test]
fn 工时_worklog_工作和等待各算各的_导出() {
    let Some(mut pi) = Pi::new() else { return };
    // 导出到测试的主目录里：别的系统上 HOME 已经是它
    let own = pi.home.dir.join(if cfg!(windows) { "me" } else { "" });
    std::fs::create_dir_all(own.join("Downloads")).unwrap();
    let own_text = own.to_string_lossy().into_owned();
    pi.home.env.push(("USERPROFILE".into(), own_text));
    let home = &pi.home;
    // 装 pi 的插件时起的那个还是原来的环境变量
    home.stop();
    let code = PathBuf::from(&pi.code);
    git(&code, &["init", "-q", "-b", "main"]);

    home.add("worklog");
    let empty = home.kuai(&["plugin", "view", "worklog/worklog"]);
    assert!(empty.contains("暂无记录"), "{empty}");

    let term = pi.open("worklog", json!({}));
    pi.send(&term, "慢慢来");
    home.talking(&term, "running");
    std::thread::sleep(Duration::from_secs(3));
    home.api("chat.cancel", json!({ "id": term }));
    home.talking(&term, "idle");
    pi.send(&term, "问我");
    home.talking(&term, "waiting");
    std::thread::sleep(Duration::from_secs(3));
    home.kuai(&["session", "close", &term, "-y"]);
    let table = home.wait("两样都有", || {
        let page = home.json(&["plugin", "view", "worklog/worklog"]);
        let row = page["blocks"][0]["rows"][0]["cells"].clone();
        (row == json!(["code", "不到 1 分钟", "不到 1 分钟"])).then_some(page)
    });
    assert_eq!(table["title"], "今天", "{table}");

    let done = home.json(&[
        "plugin",
        "run",
        "worklog/export",
        "--app",
        "--answer",
        "range=all",
    ]);
    let file = done["open"]["file"]
        .as_str()
        .unwrap_or_else(|| panic!("{done}"));
    assert!(Path::new(file).starts_with(own.join("Downloads")), "{file}");
    let text = std::fs::read_to_string(file).unwrap();
    assert!(
        text.contains("日期,仓库,路径,工作（分钟）,等待（分钟）"),
        "{text}"
    );
    assert!(text.contains(",code,"), "{text}");
}

/// 照 OSC 7501 往终端报状态的：先问终端认不认，再照按的键报。
const TELLER: &str = r#"
const say = (body) => process.stdout.write(`\x1b]7501;${body}\x1b\\`);
const waits = `state=blocked:kind=permission:msg=${Buffer.from("运行 npm test").toString("base64")}`;
const keys = { w: "state=working", b: waits, d: "state=done" };
let got = "";
let ready = false;
const start = () => {
  if (ready) return;
  ready = true;
  // 应答要先于 `CSI c` 的那句到，晚到的不算
  const told = /^\x1b\]7501;\?:states=/.test(got);
  if (told || process.env.AGY_CLI_OSC7501 === "on") say("state=idle");
  console.log(told ? "终端答了\r" : "照变量报\r");
};
process.stdin.setRawMode(true);
process.stdin.setEncoding("utf8");
process.stdin.on("data", (data) => {
  got += data;
  if (!ready && /\x1b\[\?[\d;]*c/.test(got)) return start();
  if (data === "q") process.exit(0);
  if (keys[data]) say(keys[data]);
});
process.stdout.write("\x1b]7501;?\x1b\\\x1b[c");
"#;

#[test]
fn 自己往终端报状态的_照它_换新版不丢_退出了作废() {
    let Some(mut home) = Home::new() else { return };
    let command = fake_program(&mut home, "agy", TELLER);
    let term = home.kuai(&["session", "new", "-q", "--", &command]);
    let until = |state: &str, hook: Value| {
        home.wait_or(
            &format!("{state} {hook}"),
            || {
                let now = home.json(&["session", "show", &term]);
                (now["state"] == state && now["hook"] == hook).then_some(now)
            },
            || home.json(&["session", "show", &term]).to_string(),
        )
    };
    until("idle", json!("ready"));
    // Windows 的 ConPTY 抢先答了，靠环境变量
    let how = if cfg!(windows) {
        "照变量报"
    } else {
        "终端答了"
    };
    home.wait(how, || {
        let screen = home.kuai(&["session", "capture", &term]);
        screen.contains(how).then_some(())
    });
    let press = |key: &str| home.kuai(&["session", "keys", &term, key]);
    press("w");
    until("running", json!("working"));
    press("b");
    let waits = until("waiting", json!("asking"));
    assert_eq!(waits["program"], "agy", "{waits}");
    assert_eq!(waits["told"]["msg"], "运行 npm test", "{waits}");
    let listed = home.kuai(&["session", "list"]);
    assert!(listed.contains("等待确认"), "{listed}");
    // 换新程序：程序不会再报一遍
    home.kuai(&["daemon", "restart", "--yes"]);
    assert_eq!(until("waiting", json!("asking"))["told"], waits["told"]);
    press("d");
    until("idle", json!("done"));
    press("b");
    until("waiting", json!("asking"));
    press("q");
    assert!(until("idle", Value::Null).get("told").is_none());
}
