use super::*;

fn one(text: &str) -> Entry {
    match read(text) {
        Pasted::Servers(mut list) if list.len() == 1 => list.remove(0),
        other => panic!("{text} 认成了 {other:?}"),
    }
}

fn cmd(entry: &Entry) -> String {
    entry.server.at()
}

fn server(name: &str, kind: Kind) -> Server {
    Server {
        id: name.into(),
        name: name.into(),
        kind,
        ..Server::default()
    }
}

fn url(url: &str) -> Kind {
    Kind::Url {
        url: url.into(),
        sse: false,
    }
}

#[test]
fn 网址_命令_搜索词分得开() {
    let linear = one(" https://mcp.linear.app/mcp ");
    assert_eq!(linear.server.name, "linear");
    assert_eq!(linear.server.kind, url("https://mcp.linear.app/mcp"));
    let named = |text: &str| one(text).server.name;
    assert_eq!(named("https://mcp.deepwiki.com/mcp"), "deepwiki");
    assert_eq!(named("https://api.githubcopilot.com/mcp/"), "githubcopilot");
    assert_eq!(named("http://127.0.0.1:8080/mcp"), "local");
    assert!(matches!(
        one("https://x.test/sse").server.kind,
        Kind::Url { sse: true, .. }
    ));

    assert_eq!(named("npx -y @playwright/mcp@latest"), "playwright");
    assert_eq!(
        named("npx -y @modelcontextprotocol/server-filesystem ."),
        "filesystem"
    );
    assert_eq!(named("uvx mcp-server-fetch"), "fetch");
    assert_eq!(
        named("docker run -i --rm -e TOKEN mcp/github:1.2"),
        "github"
    );
    assert_eq!(named("/opt/tools/my-mcp --stdio"), "my");
    let set = one("API_KEY=abc DEBUG=1 npx -y some-tool");
    assert_eq!(cmd(&set), "npx -y some-tool");
    assert_eq!(set.secrets["API_KEY"], "abc");
    assert_eq!(
        set.server.vars[1],
        Var {
            name: "DEBUG".into(),
            value: "1".into(),
            ..Var::default()
        }
    );

    for text in [
        "",
        "linear",
        "browser tools",
        "node",
        "owner/repo",
        "npx \"没收尾",
    ] {
        assert_eq!(read(text), Pasted::Query(text.into()), "{text}");
    }
}

#[test]
fn 各家的添加命令() {
    // 只写了名称和网址
    let linear = one("linear https://mcp.linear.app/mcp");
    assert_eq!(linear.server.name, "linear");
    assert_eq!(linear.server.kind, url("https://mcp.linear.app/mcp"));
    assert_eq!(
        cmd(&one("npx https://x.test/a.tgz")),
        "npx https://x.test/a.tgz"
    );
    let sentry =
        one("claude mcp add --transport http sentry https://mcp.sentry.dev/mcp -H \"X-Team: a b\"");
    assert_eq!(sentry.server.name, "sentry");
    assert_eq!(sentry.server.vars[0].value, "a b");
    let db = one("claude mcp add -s user -e DB_PASSWORD=p@ss db -- npx -y db-mcp --dsn \"a b\"");
    assert_eq!(
        (db.server.name.as_str(), cmd(&db).as_str()),
        ("db", "npx -y db-mcp --dsn \"a b\"")
    );
    assert_eq!(db.secrets["DB_PASSWORD"], "p@ss");
    let docs = one("codex mcp add docs --url https://x.test/mcp --bearer-token-env-var DOCS_TOKEN");
    assert_eq!(docs.server.vars[0].value, "Bearer ${DOCS_TOKEN}");
    assert!(
        !docs.server.vars[0].secret && docs.server.guarded(),
        "写的是引用，不是密钥，要展开"
    );
    let plain = one("codex mcp add ctx -- npx -y @upstash/context7-mcp");
    assert_eq!(plain.server.name, "ctx");
    let json = one(r#"claude mcp add-json w '{"type":"http","url":"https://w.test/mcp"}'"#);
    assert_eq!(json.server.kind, url("https://w.test/mcp"));
    assert!(matches!(read("claude mcp add x"), Pasted::Bad(_)));
}

#[test]
fn 各家的_json_写法() {
    let many = r#"{"mcpServers": {
        "a": {"command": "npx", "args": ["-y", "a-mcp", 8080], "env": {"A_TOKEN": "t", "MODE": "x"}},
        "b": {"type": "http", "url": "https://b.test/mcp", "headers": {"Authorization": "Bearer z"}},
        "c": {"serverUrl": "https://c.test/mcp", "timeout": 5}
    }}"#;
    let Pasted::Servers(list) = read(many) else {
        panic!()
    };
    assert_eq!(list.len(), 3);
    assert_eq!(cmd(&list[0]), "npx -y a-mcp 8080");
    assert_eq!(list[0].secrets["A_TOKEN"], "t");
    assert_eq!(list[1].secrets["Authorization"], "z");
    assert_eq!(list[1].server.vars[0].prefix, "Bearer ");
    assert_eq!(list[2].ignored, ["timeout"]);

    let opencode = r#"{"mcp": {"d": {"type": "local", "command": ["bun", "x", "d"], "environment": {"K": "v"}, "enabled": true}}}"#;
    assert_eq!(cmd(&one(opencode)), "bun x d");
    let opencode2 = r#"{"mcp": {"servers": {"d": {"type": "remote", "url": "https://d.test"}}}}"#;
    assert_eq!(one(opencode2).server.name, "d");
    // 只复制了里面一段的、只有内容没有名字的
    assert_eq!(
        one(r#""e": {"command": "uvx", "args": ["e"]},"#)
            .server
            .name,
        "e"
    );
    assert_eq!(
        one(r#"{"url": "https://mcp.f.test/mcp", "type": "sse"}"#)
            .server
            .name,
        "f"
    );

    assert!(matches!(read("{ \"a\": "), Pasted::Bad(_)));
    assert!(matches!(read("{\"mcpServers\": {}}"), Pasted::Bad(_)));
    assert!(matches!(
        read(r#"{"mcpServers": {"x": {"foo": 1}}}"#),
        Pasted::Bad(_)
    ));
}

#[test]
fn 文档里让人换掉的算没填() {
    let entry = one(
        r#"{"g": {"command": "g", "env": {"API_KEY": "<your-key>", "B_TOKEN": "YOUR_TOKEN", "C_KEY": "${C}", "D": ""}}}"#,
    );
    assert!(entry.secrets.is_empty());
    assert_eq!(entry.blanks(), ["API_KEY", "B_TOKEN", "D"]);
    let c = &entry
        .server
        .vars
        .iter()
        .find(|var| var.name == "C_KEY")
        .unwrap();
    assert_eq!((c.value.as_str(), c.secret), ("${C}", false));
}

#[test]
fn 带给谁() {
    let mut one = server("a", url("https://a.test"));
    let project = ["new".to_string(), "old".to_string()];
    assert!(one.applies("codex", None) && one.applies("codex", Some(&project)));
    one.off.insert("codex".into());
    assert!(!one.applies("codex", None) && one.applies("claude", None));
    one.only = Some(vec!["old".into()]);
    assert!(one.applies("claude", Some(&project)), "共用着的也算");
    assert!(!one.applies("claude", None), "不在项目里的会话不算");
    assert!(!one.applies("claude", Some(&["x".to_string()])));
}

#[test]
fn 密钥认地方_改了参数_主机的不再用() {
    let a = server("a", url("https://A.test:443/mcp?x=1"));
    assert_eq!(
        a.target(),
        server("b", url("https://a.test/other")).target()
    );
    assert_ne!(a.target(), server("a", url("http://a.test/mcp")).target());
    assert_ne!(
        a.target(),
        server("a", url("https://a.test:8443/mcp")).target()
    );
    assert_eq!(
        origin("https://me:pw@a.test/x").as_deref(),
        Some("https://a.test")
    );
    for bad in ["", "ftp://a.test", "https://", "https:///x", "a.test/mcp"] {
        assert_eq!(origin(bad), None, "{bad}");
    }
    let run = |args: &[&str]| {
        server(
            "c",
            Kind::Cmd {
                command: "npx".into(),
                args: args.iter().map(|x| x.to_string()).collect(),
            },
        )
    };
    assert_ne!(run(&["a", "b"]).target(), run(&["a b"]).target());
}

#[test]
fn 内容变了摘要就变() {
    let old = server("a", url("https://a.test/mcp"));
    let same = old.clone();
    assert_eq!(old.digest(), same.digest());
    for change in [
        |one: &mut Server| one.kind = url("https://b.test/mcp"),
        |one: &mut Server| one.only = Some(vec!["x".into()]),
        |one: &mut Server| one.off = ["pi".into()].into(),
        |one: &mut Server| one.vars.push(Var::default()),
    ] {
        let mut new = old.clone();
        change(&mut new);
        assert_ne!(old.digest(), new.digest());
    }
}

#[test]
fn 存以前核对() {
    let _zh = crate::i18n::scoped(Some(crate::i18n::Lang::Zh));
    let good = server("a", url("https://a.test/mcp"));
    assert_eq!(good.wrong(), None);
    let var = |name: &str, value: &str| Var {
        name: name.into(),
        value: value.into(),
        ..Var::default()
    };
    let with = |vars: Vec<Var>| Server {
        vars,
        ..good.clone()
    };
    assert!(
        with(vec![var("X-A", "1"), var("x-a", "2")])
            .wrong()
            .unwrap()
            .contains("重复")
    );
    assert!(with(vec![var("X A", "1")]).wrong().is_some());
    assert!(with(vec![var("X-A", "1\r\nY: 2")]).wrong().is_some());
    assert!(
        Server {
            only: Some(Vec::new()),
            ..good.clone()
        }
        .wrong()
        .is_some()
    );
    assert!(server(" ", good.kind.clone()).wrong().is_some());
    assert!(server("a", url("a.test")).wrong().is_some());
    let shell = Kind::Cmd {
        command: "a\nb".into(),
        args: Vec::new(),
    };
    assert!(server("a", shell).wrong().is_some());
}

#[test]
fn 给程序看的名字() {
    assert_eq!(slug("Linear (Team)", "x"), "linear-team");
    assert_eq!(slug("内部文档", "m1"), "m1");
    let list = ["My Docs", "my_docs", "内部", "MY-DOCS"].map(|name| server(name, Kind::default()));
    let mut list = list.to_vec();
    list[2].id = "docs3".into();
    assert_eq!(
        wire_names(&list),
        ["my-docs", "my_docs-2", "docs3", "my-docs-3"]
    );
}

#[test]
fn 写出来的命令拆得回去() {
    for args in [
        &["-y", "a b", "it's", "\"q\"", ""][..],
        &["C:\\dir\\", "\\\\srv\\share\\x", "C:\\a\\b.exe", "\\"],
    ] {
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        let one = server(
            "a",
            Kind::Cmd {
                command: "run me".into(),
                args: args.clone(),
            },
        );
        let read = words(&one.at()).unwrap();
        assert_eq!((read[0].as_str(), &read[1..]), ("run me", &args[..]));
    }
}

#[test]
fn 展开引用() {
    let get = |name: &str| (name == "A").then(|| "1".to_string());
    assert_eq!(expand("x${A}y${B:-2}", get).unwrap(), "x1y2");
    assert_eq!(expand("${B}", get), Err("B".into()));
    assert_eq!(expand("$A ${} ${a b} ${", get).unwrap(), "$A ${} ${a b} ${");
    assert_eq!(refs("${A} ${B:-x} ${1}"), ["A", "B"]);
}

#[test]
fn 存的格式只加字段() {
    let text = r#"{"id":"a","name":"A","kind":{"cmd":{"command":"npx","args":["x"]}},"vars":[{"name":"K","secret":true}],"off":["agy"]}"#;
    let read: Server = serde_json::from_str(text).unwrap();
    assert_eq!(serde_json::to_string(&read).unwrap(), text);
    let min: Server =
        serde_json::from_str(r#"{"name":"A","kind":{"url":{"url":"https://a.test"}},"later":1}"#)
            .unwrap();
    assert_eq!(min.only, None);
}
