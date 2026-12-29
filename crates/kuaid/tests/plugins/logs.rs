//! 插件的日志（`plugin.log`、`kuai plugin log`）：收发的、标准错误输出、起停，密码遮掉，能跟着看。

use super::*;

const TOOL: (&str, &str) = (
    r#"
protocol = 4
name = "tool"
version = "0.1.0"
run = ["node", "main.js"]

[[setting]]
id = "token"
label = "口令"
kind = "secret"

[[command]]
id = "say"
name = "说"
where = ["app"]

[[command]]
id = "long"
name = "说很长的"
where = ["app"]

[[command]]
id = "quit"
name = "退出"
where = ["app"]
"#,
    r#"
const { log, serve, settings } = require("./kuai.js");
serve({
  "command.run"({ command }) {
    log(`\x1b[31m收到 ${command}\x1b[0m，口令 ${settings.token}`);
    if (command === "quit") process.exit(3);
    return { message: command === "long" ? "长".repeat(100000) : "好" };
  },
});
"#,
);

#[test]
fn 日志_收发和标准错误输出_遮掉密码_截断_跟着看() {
    let Some(home) = Home::new() else { return };
    home.write("tool/plugin.toml", TOOL.0);
    home.write("tool/main.js", TOOL.1);
    std::fs::copy(repo("plugins/sdk/kuai.js"), home.dir.join("tool/kuai.js")).unwrap();
    let missing = home.fails(&["plugin", "log", "tool"]);
    assert!(missing.contains("插件「tool」未安装"), "{missing}");
    home.kuai(&["plugin", "add", &home.dir.join("tool").to_string_lossy()]);
    home.kuai(&["plugin", "enable", "tool", "--yes"]);
    let none = home.fails(&["plugin", "log", "tool"]);
    assert!(none.contains("暂无记录"), "{none}");
    let (ok, _, err) = home.typed(&["plugin", "config", "tool", "token"], "s3cret-token\n");
    assert!(ok, "{err}");

    // 正常装的也记，不用开发模式
    home.kuai(&["plugin", "run", "tool/say", "--app"]);
    let log = home.wait("它写的", || {
        let log = home.kuai(&["plugin", "log", "tool"]);
        log.contains("收到").then_some(log)
    });
    for part in [
        " · Started: tool@0.1.0",
        r#" → {"jsonrpc":"2.0""#,
        " ! 收到 say，口令 ***",
        r#""message":"好""#,
    ] {
        assert!(log.contains(part), "缺「{part}」：{log}");
    }
    assert!(log.contains(r#""token":"***""#), "{log}");
    assert!(!log.contains("s3cret") && !log.contains('\u{1b}'), "{log}");

    // 只要最近几条；各端拿到的
    assert_eq!(
        home.kuai(&["plugin", "log", "tool", "-n", "1"])
            .lines()
            .count(),
        1
    );
    home.kuai(&["plugin", "run", "tool/long", "--app"]);
    let read = |ask: Value| {
        home.api("plugin.log", ask)["lines"]
            .as_array()
            .unwrap()
            .clone()
    };
    let all = read(json!({ "name": "tool" }));
    let long = (all.iter())
        .find(|one| one["size"].as_u64().unwrap_or(0) > 300_000)
        .unwrap();
    assert_eq!(long["kind"], "received");
    assert!(long["at"].as_u64().unwrap() > 1_700_000_000_000);
    let shown = long["text"].as_str().unwrap();
    assert!(
        shown.len() <= 4096 && shown.ends_with('长'),
        "{}",
        shown.len()
    );
    let short = read(json!({ "name": "tool", "limit": 2, "cut": 5 }));
    assert_eq!(short.len(), 2);
    assert_eq!(short[1]["seq"], all.last().unwrap()["seq"]);
    assert!(short[1]["text"].as_str().unwrap().len() <= 5);

    // 跟着看：先给已有的，来了新的接着给；插件自己退了、重起了也在同一份里
    let mut child = (home
        .command()
        .args(["plugin", "log", "tool", "-f", "--json"]))
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .spawn()
    .unwrap();
    let (send, lines) = std::sync::mpsc::channel();
    let out = BufReader::new(child.stdout.take().unwrap());
    std::thread::spawn(move || {
        for line in out.lines().map_while(Result::ok) {
            let _ = send.send(serde_json::from_str::<Value>(&line).unwrap());
        }
    });
    let mut last = 0;
    let mut until = |what: &str| loop {
        let line = (lines.recv_timeout(TIMEOUT)).unwrap_or_else(|_| panic!("等不到：{what}"));
        let seq = line["seq"].as_u64().unwrap();
        assert!(seq > last, "{line}");
        last = seq;
        if line["text"].as_str().unwrap().contains(what) {
            break;
        }
    };
    until("收到 long");
    home.fails(&["plugin", "run", "tool/quit", "--app"]);
    until("收到 quit");
    home.kuai(&["plugin", "run", "tool/say", "--app"]);
    until("Exited");
    until("Started:");
    until("收到 say");
    child.kill().unwrap();
    child.wait().unwrap();

    // 停用了还看得到，卸了就没了
    home.kuai(&["plugin", "disable", "tool", "--yes"]);
    assert!(
        home.kuai(&["plugin", "log", "tool", "-n", "1"])
            .ends_with("· Stopped")
    );
    home.kuai(&["plugin", "remove", "tool", "--yes"]);
    let gone = home.fails(&["plugin", "log", "tool"]);
    assert!(gone.contains("未安装"), "{gone}");
}

#[test]
fn 日志_起不来的写着原因() {
    let Some(home) = Home::new() else { return };
    home.write("tool/plugin.toml", TOOL.0);
    home.write(
        "tool/main.js",
        "console.error('缺一个文件'); process.exit(1);\n",
    );
    home.kuai(&["plugin", "add", &home.dir.join("tool").to_string_lossy()]);
    home.kuai(&["plugin", "enable", "tool", "--yes"]);
    let err = home.fails(&["plugin", "run", "tool/say", "--app"]);
    assert!(err.contains("请查看插件日志"), "{err}");
    let daemon = home.log();
    assert!(
        daemon.contains("Cannot start plugin \"tool\": The plugin exited"),
        "{daemon}"
    );
    let log = home.wait("它写的", || {
        let log = home.kuai(&["plugin", "log", "tool"]);
        log.contains("! 缺一个文件").then_some(log)
    });
    assert!(
        log.contains("· Cannot start plugin \"tool\": The plugin exited. See the plugin's log"),
        "{log}"
    );
}
