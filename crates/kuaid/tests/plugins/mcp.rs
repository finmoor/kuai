//! MCP 服务的清单：`kuai mcp` 添加、检查，会话真的带上，`kuai mcp run` 拿着凭条起得来。程序是假的 Claude Code。

use super::*;

const ASKS: &str = concat!(
    r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#,
    "\n",
    r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    "\n",
    r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"search_docs","arguments":{"query":"部署"}}}"#,
    "\n",
);

/// 叫 `claude` 的脚本，运行替身：命令写成真的那样，才当成开会话的。
pub(super) fn script(home: &Home, command: &str) -> String {
    let file = match cfg!(windows) {
        true => home.write("bin/claude.cmd", &format!("@{command} %*\r\n")),
        false => home.write("bin/claude", &format!("#!/bin/sh\nexec {command} \"$@\"\n")),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(&file, mode).unwrap();
    }
    file
}

/// 会话 `term` 这次启动的目录。
pub(super) fn launched(home: &Home, term: &str) -> PathBuf {
    let root = home.dir.join(".kuai/launch");
    let key = std::fs::read_to_string(root.join("at").join(term)).unwrap();
    root.join(key.trim())
}

/// 会话 `term` 这次启动写给 Claude Code 的配置。
pub(super) fn config(home: &Home, term: &str) -> Value {
    let text = std::fs::read_to_string(launched(home, term).join("mcp.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

#[test]
fn 插件带来的_会话里能用_关了停用了就没有() {
    let Some(mut home) = Home::new() else { return };
    // 装着 Claude Code：没装的不放技能
    script(&home, "node");
    bin_first(&mut home);
    let one = starts::Starts::at(home);
    let home = &one.home;
    home.write("docs/发布.md", "# 部署步骤\n先打标签\n");
    home.add("team-kit");
    let id = "team-kit/team-docs";
    let row = |id: &str| -> Option<Value> {
        let listed = home.json(&["mcp", "list"]);
        let mut rows = listed["servers"].as_array().unwrap().iter();
        rows.find(|row| row["server"]["id"] == id).cloned()
    };
    // 设置没填：说缺哪一样，会话照常开
    assert_eq!(row(id).unwrap()["plugin"], "team-kit");
    assert_eq!(row(id).unwrap()["missing"].as_array().unwrap().len(), 1);
    let docs = home.dir.join("docs").to_string_lossy().into_owned();
    home.kuai(&["plugin", "config", "team-kit", &format!("dir={docs}")]);
    let checked = home.kuai(&["mcp", "check", id]);
    assert!(checked.contains("search_docs"), "{checked}");

    let term = one.open(&script(home, &one.command), "开始");
    home.talking(&term, "idle");
    let made = config(home, &term);
    let server = &made["mcpServers"]["team-docs"];
    let args: Vec<&str> = (server["args"].as_array().unwrap().iter())
        .map(|arg| arg.as_str().unwrap())
        .collect();
    assert_eq!(args[..3], ["mcp", "run", id]);
    // 在哪个目录、什么设置都不在程序的配置里
    assert!(!made.to_string().contains("TEAM_DOCS"), "{made}");
    let (ok, out, err) = home.typed(&args, ASKS);
    assert!(ok && out.contains("发布.md"), "{out}\n{err}");
    // 凭条不对的：当一个没有工具的服务，不让程序报错
    let forged = home.write("forged", "{\"key\":\"x\"}");
    let (_, out, _) = home.typed(&["mcp", "run", id, "--ticket", &forged], ASKS);
    assert!(
        out.contains("Method not found") && !out.contains("发布.md"),
        "{out}"
    );

    // 会话结束，凭条作废
    home.kuai(&["session", "close", &term, "--yes"]);
    let ticket = std::path::Path::new(args[4]);
    home.wait("凭条收掉", || (!ticket.exists()).then_some(()));
    home.kuai(&["mcp", "off", id, "claude"]);
    assert_eq!(row(id).unwrap()["server"]["off"], json!(["claude"]));
    // 自带的技能放进了 Claude Code 的技能目录，停用了收回
    let skill = home.dir.join(".claude/skills/team-docs/SKILL.md");
    home.wait("技能放上", || skill.is_file().then_some(()));
    let listed = home.json(&["skill", "list"]);
    let mut rows = listed["skills"].as_array().unwrap().iter();
    let from = rows
        .find(|row| row["skill"]["name"] == "team-docs")
        .unwrap()["skill"]["from"]
        .clone();
    assert_eq!(from["plugin"]["plugin"], "team-kit");
    home.kuai(&["plugin", "disable", "team-kit"]);
    assert!(row(id).is_none());
    home.wait("技能收回", || (!skill.exists()).then_some(()));
}

#[test]
fn 自己加的_密钥另外存_只认自己配置文件的先问() {
    let Some(home) = Home::shipped() else { return };
    let server = extra("team-kit").join("docs-mcp.js");
    let server = server.to_string_lossy();
    home.write("docs/a.md", "x");
    let docs = format!("TEAM_DOCS={}", home.dir.join("docs").display());
    let add = [
        "mcp",
        "add",
        "--name",
        "Docs",
        "--env",
        &docs,
        "--env",
        "API_TOKEN=s3cret",
    ];
    home.kuai(&[&add[..], &["node", &server]].concat());
    let listed = home.json(&["mcp", "list"]);
    let vars = listed["servers"][0]["server"]["vars"]
        .as_array()
        .unwrap()
        .clone();
    let token = vars.iter().find(|var| var["name"] == "API_TOKEN").unwrap();
    assert_eq!(
        (&token["secret"], &token["value"]),
        (&json!(true), &Value::Null)
    );
    let kept = std::fs::read_to_string(home.dir.join(".kuai/mcp.json")).unwrap();
    assert!(!kept.contains("s3cret"));
    assert!(home.kuai(&["mcp", "check", "docs"]).contains("read_doc"));

    // Antigravity 只认它自己的配置文件：同意了才写，不要了去掉，用户自己的不动
    let own = r#"{"mcpServers":{"mine":{"command":"x"}}}"#;
    home.write(".gemini/config/mcp_config.json", own);
    let names = || -> Vec<String> {
        let file = home.dir.join(".gemini/config/mcp_config.json");
        let read: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        read["mcpServers"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect()
    };
    assert_eq!(names(), ["mine"]);
    home.api("mcp.agree", json!({ "program": "agy", "on": true }));
    assert_eq!(names(), ["mine", "docs"]);
    home.kuai(&["mcp", "remove", "docs", "--yes"]);
    assert_eq!(names(), ["mine"]);
}

/// 把环境里的代理写进文件就退出，不说 MCP。
const TELL: &str = r#"
const { HTTPS_PROXY, NO_PROXY, NODE_USE_ENV_PROXY } = process.env;
const said = [HTTPS_PROXY, NO_PROXY, NODE_USE_ENV_PROXY];
require("node:fs").writeFileSync(process.argv[2], JSON.stringify(said));
"#;

#[test]
fn 主机设了代理_会话里的服务也经它_程序传了代理的照它的() {
    let Some(mut home) = Home::new() else { return };
    script(&home, "node");
    bin_first(&mut home);
    let one = starts::Starts::at(home);
    let home = &one.home;
    let proxy = proxy::through(home);
    let file = home.dir.join("said.json");
    let tell = home.write("tell.js", TELL);
    let add = ["mcp", "add", "--name"];
    home.kuai(&[&add[..], &["Tell", "node", &tell, &file.to_string_lossy()]].concat());
    // 带密钥的由 Kuai 代发，别的程序自己连
    let far = ["Far", "--header", "Authorization=Bearer x"];
    home.kuai(&[&add[..], &far, &["http://mcp.invalid/mcp"]].concat());
    let said = || -> Value {
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        serde_json::from_str(&text).unwrap()
    };
    let ours = json!([proxy.url, "localhost,127.0.0.1,::1", "1"]);
    home.run(&["mcp", "check", "tell"]);
    assert_eq!(said(), ours);

    let term = one.open(&script(home, &one.command), "开始");
    home.talking(&term, "idle");
    let made = config(home, &term);
    let args = |name: &str| -> Vec<&str> {
        let args = made["mcpServers"][name]["args"].as_array().unwrap();
        args.iter().map(|arg| arg.as_str().unwrap()).collect()
    };
    // Codex 不把代理变量传给 MCP 服务：用主机设的
    home.run(&args("tell"));
    assert_eq!(said(), ours);
    // Claude Code 传，里面可能是预设另写的
    let mut passed = home.command();
    passed
        .args(args("tell"))
        .env("HTTPS_PROXY", "http://127.0.0.1:1");
    assert!(
        passed
            .stdin(Stdio::null())
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(said()[0], "http://127.0.0.1:1");
    // 网址型的由常驻进程代发
    home.typed(&args("far"), ASKS);
    proxy::until(&proxy, "POST http://mcp.invalid/mcp");
}
