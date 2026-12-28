use std::collections::BTreeMap;

use super::*;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kuaid-about-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn put(dir: &Path, name: &str, text: &str) {
    let path = dir.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn seat(dir: &Path, program: &str, env: &[(&str, &Path)]) -> Seat {
    Seat::of(&Ctx {
        program: program.into(),
        home: dir.join("home").to_string_lossy().into(),
        cwd: dir.join("app/web").to_string_lossy().into(),
        env: env
            .iter()
            .map(|(name, dir)| (name.to_string(), dir.to_string_lossy().into()))
            .collect::<BTreeMap<String, String>>(),
        ..Ctx::default()
    })
}

fn rules(seat: &Seat) -> Vec<(String, String, bool)> {
    (seat.rules().into_iter())
        .map(|rule| {
            (
                rule.scope,
                seat.brief(&Path::new(&rule.dir).join(rule.name)),
                rule.exists,
            )
        })
        .collect()
}

fn servers(seat: &Seat, told: &Told) -> Vec<String> {
    (seat.servers(told).iter())
        .map(|one| {
            let tools = one.tools.map_or("?".to_string(), |tools| tools.to_string());
            let off = if one.off { " off" } else { "" };
            format!("{} {} {tools}{off}", one.name, one.from)
        })
        .collect()
}

#[test]
fn claude_的指令_mcp_和记忆() {
    let dir = scratch("claude");
    let app = dir.join("app");
    std::fs::create_dir_all(app.join(".git")).unwrap();
    std::fs::create_dir_all(app.join("web")).unwrap();
    put(&app, "CLAUDE.md", "x");
    let seat = |env: &[(&str, &Path)]| seat(&dir, "claude", env);
    let own = |scope: &str, name: &str, exists: bool| (scope.to_string(), name.to_string(), exists);
    assert_eq!(
        rules(&seat(&[])),
        [
            own("project", "CLAUDE.md", true),
            own("own", "CLAUDE.local.md", false),
            own("all", "~/.claude/CLAUDE.md", false),
        ]
    );
    // 会话目录里自己有的，用近的
    put(&app, "web/CLAUDE.md", "y");
    assert_eq!(rules(&seat(&[]))[0], own("project", "web/CLAUDE.md", true));

    let path = shown(&app.to_string_lossy());
    let config = serde_json::json!({
        "mcpServers": { "fetch": {}, "both": {} },
        "projects": { path: { "mcpServers": { "db": {}, "both": {} }, "disabledMcpServers": ["fetch"], "disabledMcpjsonServers": ["old"] } },
    });
    put(&dir, "home/.claude.json", &config.to_string());
    put(
        &app,
        ".mcp.json",
        r#"{ "mcpServers": { "github": {}, "old": {} } }"#,
    );
    assert_eq!(
        servers(&seat(&[]), &Told::default()),
        [
            "github .mcp.json ?",
            "old .mcp.json ? off",
            "db ~/.claude.json ?",
            "both ~/.claude.json ?",
            "fetch ~/.claude.json ? off",
        ]
    );
    // 小 mod 说了有哪些工具：没有工具的是没连上，配置里没有的（插件、账号带来的）排在后面
    let told = Told {
        tools: Some(vec![("github".into(), 26), ("claude.ai Docs".into(), 9)]),
        memory: None,
    };
    let shown = servers(&seat(&[]), &told);
    assert_eq!(shown[0], "github .mcp.json 26");
    assert_eq!(shown[1], "old .mcp.json ? off");
    assert_eq!(shown[2], "db ~/.claude.json 0");
    assert_eq!(shown[5], "claude.ai Docs  9");

    // 换了配置目录：都跟着换
    let moved = dir.join("work");
    put(
        &moved,
        ".claude.json",
        r#"{ "mcpServers": { "only": {} } }"#,
    );
    let other = seat(&[("CLAUDE_CONFIG_DIR", &moved)]);
    assert_eq!(
        servers(&other, &Told::default())[2..],
        [format!(
            "only {} ?",
            crate::dirs::shown(&moved.join(".claude.json").to_string_lossy())
        )]
    );

    // 记忆：照仓库的根起名；几个工作树是同一份
    let claude = seat(&[]);
    assert_eq!(claude.about(&Told::default()).memory, None);
    let name = fr_core::claude_code::project_dir(&app.to_string_lossy());
    let memory = dir.join("home/.claude/projects").join(name).join("memory");
    put(
        &memory,
        "MEMORY.md",
        "- [编译](build.md) — 慢\n- [测试](test.md) — 要跑\n",
    );
    put(
        &memory,
        "build.md",
        "---\nname: build\ndescription: 编译慢\nmetadata:\n  type: project\n---\n正文",
    );
    put(&memory, "test.md", "没有头");
    put(&memory, "notes.txt", "不算");
    assert_eq!(claude.about(&Told::default()).memory.unwrap().count, 2);
    let tree = dir.join("tree");
    let git = format!("gitdir: {}/.git/worktrees/tree\n", app.to_string_lossy());
    put(&tree, ".git", &git);
    let inside = Seat::of(&Ctx {
        program: "claude".into(),
        home: dir.join("home").to_string_lossy().into(),
        cwd: tree.to_string_lossy().into(),
        ..Ctx::default()
    });
    assert_eq!(inside.memories(&Told::default()).items.len(), 3);
    put(&app, ".git/HEAD", "ref: refs/heads/main\n");
    put(
        &app,
        ".git/worktrees/tree/HEAD",
        "ref: refs/heads/feature/x\n",
    );
    assert_eq!(
        (claude.branch(), inside.branch()),
        ("main".into(), "feature/x".into())
    );
    put(&app, ".git/HEAD", "0123456789abcdef\n");
    assert_eq!(claude.branch(), "");

    let items = claude.memories(&Told::default()).items;
    assert!(items[2].index && !items[0].index && !items[1].index);
    let build = items.iter().find(|one| one.file == "build.md").unwrap();
    assert_eq!(
        (&*build.name, &*build.about, &*build.kind),
        ("build", "编译慢", "project")
    );
    // 删一条，索引里的那一行跟着去掉；索引、别处的删不了
    for wrong in ["MEMORY.md", "../memory/build.md", "没有.md", "notes.txt"] {
        assert!(claude.forget(&Told::default(), wrong).is_err(), "{wrong}");
    }
    claude.forget(&Told::default(), "build.md").unwrap();
    assert!(!memory.join("build.md").exists());
    let index = std::fs::read_to_string(memory.join("MEMORY.md")).unwrap();
    assert_eq!(index, "- [测试](test.md) — 要跑\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn 另外几家的指令和_mcp() {
    let dir = scratch("others");
    let app = dir.join("app");
    std::fs::create_dir_all(app.join(".git")).unwrap();
    std::fs::create_dir_all(app.join("web")).unwrap();
    let nothing = Told::default();

    put(
        &dir,
        "home/.codex/config.toml",
        "model = \"x\"\n[mcp_servers.node]\ncommand = \"a\"\n[mcp_servers.node.env]\nA = \"1\"\n[mcp_servers.off]\nenabled = false\n",
    );
    put(
        &app,
        ".codex/config.toml",
        "[mcp_servers.here]\nurl = \"u\"\n",
    );
    let codex = seat(&dir, "codex", &[]);
    assert_eq!(
        servers(&codex, &nothing),
        [
            "here .codex/config.toml ?",
            "node ~/.codex/config.toml ?",
            "off ~/.codex/config.toml ? off"
        ]
    );
    let scopes: Vec<_> = rules(&codex)
        .into_iter()
        .map(|(scope, name, _)| (scope, name))
        .collect();
    assert_eq!(scopes[1], ("override".into(), "AGENTS.override.md".into()));
    assert_eq!(scopes[2], ("all".into(), "~/.codex/AGENTS.md".into()));

    // 两种写法都认，注释、多余的逗号不碍事
    put(
        &dir,
        "home/.config/opencode/opencode.jsonc",
        "{\n  // 说明 \"x\"\n  \"mcp\": { \"servers\": { \"a\": { \"url\": \"http://x//y\", }, }, /* 完 */ },\n}",
    );
    put(
        &app,
        "opencode.json",
        r#"{ "mcp": { "b": { "enabled": false } } }"#,
    );
    put(&app, "CLAUDE.md", "x");
    let opencode = seat(&dir, "opencode", &[]);
    assert_eq!(
        servers(&opencode, &nothing),
        [
            "b opencode.json ? off",
            "a ~/.config/opencode/opencode.jsonc ?"
        ]
    );
    assert_eq!(rules(&opencode)[0].1, "CLAUDE.md");

    put(
        &dir,
        "home/.gemini/config/mcp_config.json",
        r#"{ "mcpServers": { "a": {}, "b": { "disabled": true } } }"#,
    );
    let agy = seat(&dir, "agy", &[]);
    assert_eq!(servers(&agy, &nothing).len(), 2);
    assert_eq!(rules(&agy)[1].1, "~/.gemini/GEMINI.md");

    let pi = seat(&dir, "pi", &[]);
    assert_eq!(rules(&pi)[1].1, "~/.pi/agent/AGENTS.md");
    let about = pi.about(&nothing);
    assert!(about.servers.is_empty() && about.memory.is_none() && !about.reconnect);
    assert_eq!(seat(&dir, "别的", &[]).about(&nothing), About::default());
    let _ = std::fs::remove_dir_all(&dir);
}
