//! 团队的技能和 MCP 目录、会话开头的背景资料（清单 `[[catalog]]`、`[[context]]`），和告诉插件的几件事。

use super::*;

const ASKS: &str = concat!(
    r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#,
    "\n",
    r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"project_background","arguments":{}}}"#,
    "\n",
);

/// 会话 `term` 里的 Claude Code 运行钩子，回写到标准输出的。
fn hooked(home: &Home, term: &str, cwd: &str, source: &str) -> String {
    let payload = json!({ "hook_event_name": "SessionStart", "source": source, "cwd": cwd });
    let mut child = (home.command().args(["hook", "claude"]))
        .env("KUAI_TERM", term)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(payload.to_string().as_bytes()).unwrap();
    drop(stdin);
    String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
}

#[test]
fn 团队目录搜得到_背景资料各家拿得到_太长的不带() {
    let Some(mut home) = Home::shipped() else {
        return;
    };
    mcp::script(&home, "node");
    bin_first(&mut home);
    let desk = starts::Starts::at(home);
    let (home, code) = (&desk.home, &desk.code);
    git(Path::new(code), &["init", "-q"]);
    let rules = "提交说明用英文\n";
    home.write("docs/rules.md", rules);
    let server = json!({
        "name": "Team DB", "about": "查库", "version": "1.2.0",
        "server": {
            "command": "npx", "args": ["-y", "@team/db@1.2.0"], "env": { "DB_TOKEN": "${DB_TOKEN}" },
        },
        "vars": [{ "name": "DB_TOKEN", "about": "在内网申请", "secret": true }],
    });
    let skill = json!({
        "name": "release", "about": "发布新版本", "git": "https://git.example.com/team/skills",
    });
    let catalog = json!({ "servers": [server], "skills": [skill] });
    home.write("docs/catalog.json", &catalog.to_string());
    home.add("team-kit");
    let docs = home.dir.join("docs").to_string_lossy().into_owned();
    home.kuai(&["plugin", "config", "team-kit", &format!("dir={docs}")]);

    let listed = home.api("source.list", json!({}));
    let mut rows = listed.as_array().unwrap().iter();
    let row = rows.find(|row| row["url"] == "team-kit/team");
    let row = row.unwrap_or_else(|| panic!("{listed}"));
    assert_eq!(
        (&row["name"], &row["kind"]),
        (&json!("团队目录"), &json!("plugin"))
    );
    let items = |what: &str, query: &str| {
        let ask = json!({ "url": "team-kit/team", "what": what, "query": query });
        home.api("source.items", ask)
    };
    let found = items("mcp", "db");
    let one = &found["servers"][0];
    assert_eq!(
        (&one["name"], &one["version"]),
        (&json!("Team DB"), &json!("1.2.0"))
    );
    assert_eq!(one["hints"]["DB_TOKEN"], "在内网申请");
    assert_eq!(one["entry"]["server"]["vars"][0]["secret"], true, "{one}");
    assert!(items("mcp", "没有的")["servers"].is_null());
    assert_eq!(items("skill", "")["skills"][0]["name"], "release");

    let shown = home.kuai(&["plugin", "context", "--cwd", code]);
    assert!(
        shown.contains("(team-kit/rules)") && shown.contains(rules.trim()),
        "{shown}"
    );
    // 没有钩子的用工具
    home.write(".gemini/config/mcp_config.json", "{}");
    home.api("mcp.agree", json!({ "program": "agy", "on": true }));
    let file = home.dir.join(".gemini/config/mcp_config.json");
    let config = std::fs::read_to_string(&file).unwrap();
    assert!(config.contains("kuai_context"), "{config}");
    let claude = mcp::script(home, &desk.command);
    let term = desk.open(&claude, "开始");
    home.talking(&term, "idle");
    let servers = mcp::config(home, &term);
    assert!(!servers.to_string().contains("kuai_context"), "{servers}");
    let ticket = mcp::launched(home, &term).join("ticket");
    let run = [
        "mcp",
        "run",
        "kuai.context",
        "--ticket",
        &ticket.to_string_lossy(),
    ];
    let (_, out, err) = home.typed(&run, ASKS);
    assert!(out.contains(rules.trim()), "{out}\n{err}");
    // Claude Code 照钩子写到标准输出的；接着以前的对话里面已经有了
    assert!(hooked(home, &term, code, "startup").contains(rules.trim()));
    assert!(hooked(home, &term, code, "compact").contains(rules.trim()));
    assert_eq!(hooked(home, &term, code, "resume"), "");

    home.write("docs/rules.md", &"很长的团队规范。".repeat(1000));
    let (ok, _, err) = home.run(&["plugin", "context", "--cwd", code]);
    assert!(
        ok && err.contains("team-kit/rules") && err.contains("超过 1000 token"),
        "{err}"
    );
    assert!(hooked(home, &term, code, "startup").contains("Not included: team-kit/rules"));

    // 停用了：配置文件里的也去掉
    home.kuai(&["plugin", "disable", "team-kit"]);
    home.wait("去掉", || {
        let config = std::fs::read_to_string(&file).unwrap();
        (!config.contains("kuai_context")).then_some(())
    });
}

/// 收到什么记什么，一行一条；同时问一次清单里有哪些。
const WATCH: &str = r#"
const { ask, serve } = require("./kuai.js");
const fs = require("node:fs");
serve({
  async "events.push"({ events }) {
    const { servers } = await ask("host.mcp.list", {});
    const { skills } = await ask("host.skill.list", {});
    for (const one of events) fs.appendFileSync(HOME + "/events.log", JSON.stringify({ ...one, servers, skills }) + "\n");
  },
});
"#;

#[test]
fn 会话启动_记忆改动_服务要登录_告诉订阅的插件() {
    let Some(desk) = codex::Desk::new(false) else {
        return;
    };
    let (home, code) = (&desk.home, &desk.code);
    git(Path::new(code), &["init", "-q"]);
    let events = "[events]\nsubscribe = [\"session.start\", \"memory\", \"mcp_login\"]\n\
        [grant]\nmemory = \"read\"\n";
    let dir = serde_json::to_string(&home.dir.to_string_lossy()).unwrap();
    proxy::put(home, "watch", events, &WATCH.replace("HOME", &dir));
    let asked = home.fails(&["plugin", "enable", "watch"]);
    for part in ["AI 会话何时启动", "项目记忆有改动", "MCP 服务需要登录"] {
        assert!(asked.contains(part), "启用前写明会看到什么：{asked}");
    }
    home.kuai(&["plugin", "enable", "watch", "--yes"]);
    let heard = |kind: &str| {
        let read = || std::fs::read_to_string(home.dir.join("events.log")).unwrap_or_default();
        let look = || {
            let all = read();
            let mut all = all
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).unwrap());
            all.find(|one| one["kind"] == kind)
        };
        home.wait_or(kind, look, || format!("{}\n{}", read(), home.log()))
    };

    let locked = Server::new(|_| (401, Value::Null));
    home.kuai(&[
        "mcp",
        "add",
        "--name",
        "工单",
        &format!("{}/mcp", locked.url),
    ]);
    home.run(&["mcp", "check"]);
    let login = heard("mcp_login");
    assert_eq!(
        (&login["name"], &login["title"]),
        (&json!("工单"), &json!("工单 需要登录"))
    );
    let listed = login["servers"].as_array().unwrap();
    let mine = listed.iter().find(|one| one["id"] == login["mcp"]).unwrap();
    assert_eq!(mine["name"], "工单");
    assert!(
        !login.to_string().contains("127.0.0.1"),
        "地址不给：{login}"
    );

    let term = desk.open("一");
    let start = heard("session.start");
    assert_eq!(start["session"]["id"], term.as_str());
    assert_eq!(
        (&start["session"]["program"], &start["project"]),
        (&json!("codex"), &json!("code"))
    );
    assert!(start["mcp"].is_array(), "{start}");

    let at = ["--dir", code];
    home.kuai(&[&["memory", "on"][..], &at].concat());
    let save = [
        "memory",
        "save",
        "build",
        "--about",
        "用 make 编译",
        "--type",
        "project",
    ];
    let (ok, _, err) = home.typed(&[&save[..], &at].concat(), "运行 make。\n");
    assert!(ok, "{err}");
    let memory = heard("memory");
    assert_eq!(
        (&memory["note"], &memory["did"]),
        (&json!("build"), &json!("save"))
    );
    assert!(
        !memory.to_string().contains("运行 make"),
        "不带内容：{memory}"
    );
}
