use fr_core::mcp::{Asked, Checked, Project, Seat, Took};

use super::*;

const HOUR: u64 = 3600;
/// 2026-12-17 10:00 UTC
const NOW: u64 = 1_797_501_600;

fn clock() -> Clock {
    Clock {
        now: NOW * 1000,
        offset: 0,
    }
}

fn cmd(command: &str, args: &[&str]) -> Kind {
    Kind::Cmd {
        command: command.into(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
    }
}

fn url(url: &str) -> Kind {
    Kind::Url {
        url: url.into(),
        sse: url.ends_with("/sse"),
    }
}

fn secret(name: &str) -> Var {
    Var {
        name: name.into(),
        secret: true,
        ..Var::default()
    }
}

fn server(id: &str, name: &str, kind: Kind) -> Row {
    Row {
        server: Server {
            id: id.into(),
            name: name.into(),
            kind,
            ..Server::default()
        },
        digest: format!("d-{id}"),
        ..Row::default()
    }
}

fn end(row: Row, end: End) -> Row {
    Row {
        checked: Some(Checked {
            at: NOW - 2 * HOUR,
            end,
        }),
        ..row
    }
}

fn own(program: &str, name: &str, path: &str, kind: Kind) -> Own {
    Own {
        program: program.into(),
        name: name.into(),
        path: path.into(),
        kind,
        digest: format!("{program}-{name}"),
        ..Own::default()
    }
}

fn seat(id: &str, name: &str) -> Seat {
    Seat {
        id: id.into(),
        name: name.into(),
        ..Seat::default()
    }
}

fn linear() -> Row {
    let tools = vec!["list_issues".into(), "get_issue".into()];
    end(
        server("linear", "Linear", url("https://mcp.linear.app/mcp")),
        End::Ok { tools },
    )
}

fn board(servers: Vec<Row>) -> Board {
    let agy = Seat {
        writes: "~/.gemini/config/mcp_config.json".into(),
        ..seat("agy", "Antigravity")
    };
    let pi = Seat {
        state: SeatState::Absent,
        ..seat("pi", "pi")
    };
    let qwen = Seat {
        state: SeatState::Unsupported,
        ..seat("qwen", "Qwen Code")
    };
    let project = |key: &str, name: &str, dir: &str| Project {
        key: key.into(),
        name: name.into(),
        dir: dir.into(),
        also: vec![format!("{key}-2")],
    };
    Board {
        servers,
        own: Vec::new(),
        programs: vec![
            seat("claude", "Claude Code"),
            seat("codex", "Codex"),
            agy,
            pi,
            qwen,
        ],
        projects: vec![
            project("p-web", "web", "/srv/web"),
            project("p-notes", "notes", "/srv/notes"),
            // 别的主机上的
            project("p-api", "api", ""),
        ],
    }
}

fn said(row: Row) -> (McpTone, String, String, McpAct) {
    let board = board(vec![row]);
    let state = page(&board, &[]).rows.remove(0).state;
    (state.tone, state.text, state.strip, state.act)
}

#[test]
fn 每种状态写什么_给什么按钮() {
    let base = || server("a", "A", cmd("uvx", &["db"]));
    let text = |row: Row| said(row).1;
    assert_eq!(text(base()), "未检查");
    assert_eq!(text(linear()), "2 个工具");
    assert_eq!(said(linear()).2, "", "平常的没有横幅");

    let login = said(end(base(), End::Login));
    assert_eq!(login.1, "需要登录");
    assert_eq!(login.2, "需要登录");
    assert_eq!((login.0, login.3), (McpTone::Warn, McpAct::Login));

    let none = |command: &str| {
        let command = command.to_string();
        said(end(base(), End::NoCommand { command }))
    };
    assert_eq!(none("uvx").2, "未找到命令 uvx。请在此主机上安装 uv。");
    assert_eq!(
        none("npx.cmd").2,
        "未找到命令 npx.cmd。请在此主机上安装 Node.js。"
    );
    assert_eq!(
        none("/opt/x").2,
        "未找到命令 /opt/x。请在此主机上安装，或填写完整路径。"
    );
    assert_eq!(
        (none("uvx").0, none("uvx").3),
        (McpTone::Bad, McpAct::Retry)
    );

    let failed = said(end(
        base(),
        End::Failed {
            why: "超时".into()
        },
    ));
    assert_eq!(failed.1, "无法连接：超时");
    assert_eq!(failed.2, failed.1);
    assert_eq!(text(end(base(), End::Sse)), "不支持 SSE");
}

#[test]
fn 缺密钥的先说缺哪个_不看以前的检查() {
    let mut row = linear();
    row.server.vars = vec![secret("API_KEY"), secret("TEAM_TOKEN")];
    row.missing = vec!["API_KEY".into(), "TEAM_TOKEN".into()];
    let state = said(row.clone());
    assert_eq!(state.1, "缺少密钥 API_KEY、TEAM_TOKEN");
    assert_eq!(state.3, McpAct::Fill);
    // 插件带来的在插件设置里填
    let from_plugin = Row {
        plugin: "team-kit".into(),
        ..row.clone()
    };
    let state = said(from_plugin);
    assert_eq!(state.3, McpAct::None);
    assert!(state.2.ends_with("请在插件设置中填写。"), "{}", state.2);
    // 带密钥的 SSE 填了也用不了，不叫人去填
    row.server.kind = url("https://a.test/sse");
    let state = said(row.clone());
    assert_eq!((state.1.as_str(), state.3), ("不支持 SSE", McpAct::None));
    assert_eq!(side(&board(vec![row])).need, "");
}

#[test]
fn 待确认的在前_不检查_不画程序() {
    let asked = Row {
        asked: Some(Asked {
            program: "codex".into(),
            session: "修复登录".into(),
        }),
        ..server("sentry", "Sentry", cmd("npx", &["-y", "sentry@1"]))
    };
    let board = board(vec![linear(), asked]);
    // 检查全部时也不带它
    let shown = page(&board, &["linear".into(), "sentry".into()]);
    let names: Vec<&str> = shown.rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, ["Sentry", "Linear"]);
    let first = &shown.rows[0];
    assert_eq!(first.state.text, "由 Codex 添加 · 待确认");
    assert_eq!(first.state.act, McpAct::Allow);
    assert!(first.asked && first.seats.is_empty());
    assert_eq!(shown.rows[1].state.tone, McpTone::Busy);
    assert_eq!(checkable(&board), ["linear"]);

    let ask = allow(&board, "sentry").unwrap();
    assert_eq!(ask.title, "允许 Sentry？");
    assert_eq!(ask.from, "由 Codex 添加 · 会话「修复登录」");
    assert_eq!(ask.lead, "将运行以下命令");
    assert_eq!(
        (ask.at.as_str(), ask.range.as_str()),
        ("npx -y sentry@1", "所有项目")
    );
    assert_eq!(
        allowed(&ask),
        (
            fr_core::mcp::method::ALLOW,
            serde_json::json!({ "id": "sentry", "digest": "d-sentry" })
        )
    );
    assert_eq!(allow(&board, "linear"), None);
}

#[test]
fn 确认框里变量逐个列名_密钥不显示() {
    let mut row = Row {
        asked: Some(Asked::default()),
        ..server("x", "X", url("https://x.test/mcp"))
    };
    let team = Var {
        name: "X-Team".into(),
        value: "web".into(),
        ..Var::default()
    };
    row.server.vars = vec![
        Var {
            prefix: "Bearer ".into(),
            ..secret("Authorization")
        },
        team,
        secret("X-Key"),
    ];
    row.missing = vec!["X-Key".into()];
    row.server.off = ["pi".to_string()].into();
    row.server.only = Some(vec!["p-web".into()]);
    let ask = allow(&board(vec![row]), "x").unwrap();
    assert_eq!(ask.from, "由会话添加");
    assert_eq!(ask.lead, "将连接以下网址");
    let shown: Vec<&str> = ask.vars.iter().map(|one| one.shown.as_str()).collect();
    assert_eq!(shown, ["Bearer ••••••••", "web", "未填写"]);
    assert_eq!((ask.range.as_str(), ask.off.as_str()), ("仅 web", "pi"));
}

#[test]
fn 程序图标的几种样子() {
    let mut row = linear();
    row.shadowed = vec!["codex".into()];
    row.server.off = ["claude", "pi"].map(String::from).into();
    let mut board = board(vec![row]);
    board.own = vec![own(
        "codex",
        "linear",
        "~/.codex/config.toml",
        url("https://x.test"),
    )];
    let looks = |board: &Board| -> Vec<McpLook> {
        let seats = page(board, &[]).rows.remove(0).seats;
        seats.iter().map(|seat| seat.look).collect()
    };
    use McpLook::*;
    assert_eq!(looks(&board), [Off, Own, Agree, Absent, Unsupported]);
    let on = |board: &Board| -> Vec<bool> {
        page(board, &[]).rows[0]
            .seats
            .iter()
            .map(|seat| seat.on)
            .collect()
    };
    assert_eq!(
        on(&board),
        [false, true, true, false, false],
        "用不了的不画成开着"
    );
    let seats = page(&board, &[]).rows.remove(0).seats;
    assert_eq!(seats[0].tip, "Claude Code：已停用");
    assert_eq!(seats[1].note, "使用自身配置中的同名服务");
    assert!(seats[1].movable);
    assert_eq!(seats[2].note, "写入 ~/.gemini/config/mcp_config.json");
    assert_eq!(seats[3].note, "未安装");
    assert!(!seats[3].on, "没装的，存着的开关照样看得到");

    // 同意了的照开关；在仓库里的移不走
    board.programs[2].agreed = true;
    board.own[0].shared = true;
    board.servers[0].server.off.clear();
    assert_eq!(looks(&board), [On, Own, On, Absent, Unsupported]);
    let shown = page(&board, &[]);
    assert!(!shown.rows[0].seats[1].movable);
    assert_eq!(takeover(&board, "linear", "codex"), None);
    assert_eq!(shown.writes[0].name, "Antigravity");
}

#[test]
fn 左栏的点只算要人处理的() {
    let failed = || End::Failed { why: "x".into() };
    let none = End::NoCommand {
        command: "uvx".into(),
    };
    let row = |id: &str| server(id, id, cmd("x", &["y"]));
    let quiet = board(vec![linear(), end(row("a"), failed()), row("b")]);
    let shown = side(&quiet);
    assert_eq!((shown.count, shown.need.as_str()), (3, ""));
    let board = board(vec![
        end(row("a"), End::Login),
        end(row("b"), none),
        linear(),
    ]);
    assert_eq!(side(&board).need, "2 个需要处理");
}

#[test]
fn 单个服务那一页() {
    let mut row = linear();
    row.server.vars = vec![secret("X-Key")];
    let shown = board(vec![row]);
    let one = one(&shown, "linear", &[], clock()).unwrap();
    assert_eq!(one.note, "正常 · 2 个工具 · 08:00 检查");
    assert_eq!((one.cmd, one.transport.as_str()), (false, "HTTP"));
    assert_eq!(one.tools, ["list_issues", "get_issue"]);
    assert_eq!(one.vars[0].shown, "••••••••");
    let busy = super::one(&shown, "linear", &["linear".into()], clock()).unwrap();
    assert_eq!((busy.note.as_str(), busy.tools.len()), ("正在检查…", 0));
    assert_eq!(super::one(&shown, "gone", &[], clock()), None);

    let plugin = Row {
        plugin: "team-kit".into(),
        ..server("team-kit/docs", "内部文档", cmd("node", &["x.js"]))
    };
    let shown = board(vec![plugin]);
    let one = super::one(&shown, "team-kit/docs", &[], clock()).unwrap();
    assert_eq!(one.row.at, "由插件「team-kit」提供");
    assert_eq!(draft_edit(&shown, "team-kit/docs"), None);
}

#[test]
fn 使用范围() {
    let mut row = linear();
    row.server.only = Some(vec!["p-web-2".into()]);
    let shown = board(vec![row]);
    assert_eq!(page(&shown, &[]).rows[0].range, "仅 web");
    let all = range(&shown, None);
    assert_eq!(
        (all.text.as_str(), all.some, all.empty),
        ("所有项目", false, false)
    );
    // 刚选了「仅所选项目」，一个也没勾
    let none = range(&shown, Some(&[]));
    assert!(none.some && none.empty);
    assert_eq!(none.text, "请至少选择一个项目");
    assert_eq!(none.tail, "工作树沿用主仓库的设置");
    // 只剩一个去不掉；别的主机上的项目也列出来
    let one = range(&shown, Some(&["p-api".into()]));
    let names: Vec<&str> = one.projects.iter().map(|one| one.name.as_str()).collect();
    assert_eq!(names, ["web", "notes", "api"]);
    assert!(one.projects[2].on && one.projects[2].last);
    assert_eq!(
        (&*one.projects[0].dir, &*one.projects[2].dir),
        ("/srv/web", "")
    );
    assert_eq!(none.projects.len(), 2, "没选过的，别处的不列");
    let two = range(&shown, Some(&["p-api".into(), "gone".into()]));
    assert_eq!(two.text, "仅 2 个项目");
    assert!(two.projects.iter().all(|one| !one.last) && !two.many);
}

#[test]
fn 添加页_搜常用的() {
    let shown = board(vec![linear()]);
    let all = add(&shown, "");
    assert_eq!(all.common.len(), mcp_common::LIST.len());
    let of = |name: &str| all.common.iter().find(|one| one.name == name).unwrap();
    assert!(of("Linear").has && !of("GitHub").has);
    assert_eq!(
        (of("GitHub").need.as_str(), of("GitHub").ask),
        ("需要密钥", true)
    );
    assert_eq!(
        (of("Notion").need.as_str(), of("Notion").ask),
        ("需要登录", false)
    );
    assert!(of("Playwright").ask, "要先看清运行什么");
    let none = add(&shown, "没有这个");
    assert_eq!(none.none, "未找到「没有这个」");
    assert!(none.common.is_empty() && none.entries.is_empty());
    // 官方目录里搜的词：太短的、粘贴的不搜
    assert_eq!(none.query, "没有这个");
    assert_eq!(add(&shown, " linear ").query, "linear");
    assert_eq!(add(&shown, "l").query, "");
    assert_eq!(add(&shown, "https://a.test/mcp").query, "");
}

#[test]
fn 添加页_粘贴的逐条列出来() {
    let shown = board(vec![linear()]);
    let text = r#"{"mcpServers": {
        "linear": {"url": "https://mcp.linear.app/mcp"},
        "Linear_": {"command": "npx", "args": ["-y", "l-mcp"]},
        "db": {"command": "uvx", "args": ["db"], "env": {"DB_TOKEN": "<token>", "MODE": "ro"}, "timeout": 5, "trust": true},
        "old": {"type": "sse", "url": "https://old.test/x", "headers": {"X-Key": "k"}}
    }}"#;
    let got = add(&shown, text);
    let by = |name: &str| got.entries.iter().find(|one| one.name == name).unwrap();
    assert!(by("linear").has);
    assert_eq!(by("linear").transport, "HTTP");
    let db = by("db");
    assert_eq!((db.transport.as_str(), db.at.as_str()), ("命令", "uvx db"));
    assert_eq!(db.ignored, "未使用的字段：timeout、trust");
    let vars: Vec<&str> = db.vars.iter().map(|one| one.shown.as_str()).collect();
    assert_eq!(vars, ["未填写", "ro"]);
    assert!(db.blank && !db.has);
    assert_eq!(by("old").warn, "SSE 服务不支持使用密钥");
    // 同名、内容不同：能加，提醒一句
    let named = add(&shown, r#"{"linear": {"command": "npx", "args": ["l"]}}"#);
    assert_eq!(
        (named.entries[0].warn.as_str(), named.entries[0].has),
        ("已有同名服务", false)
    );
    assert!(add(&shown, "{ \"a\": ").bad.starts_with("JSON 格式有误"));

    let at = got.entries.iter().position(|one| one.name == "db").unwrap();
    assert_eq!(pasted(text, at as u32).unwrap().server.name, "db");
    assert_eq!(pasted(text, 9), None);
    assert_eq!(pasted("linear", 0), None);
}

#[test]
fn 添加的对话框_要填的都要填() {
    let shown = board(Vec::new());
    let github = draft_new(&common("GitHub").unwrap());
    assert!(github.link.starts_with("https://github.com/settings/"));
    assert_eq!(github.vars[0].prefix, "Bearer ");
    assert_eq!(save(&shown, &github), Err("请填写 Authorization".into()));
    // 连着 `Bearer ` 一起贴的只留后面
    let mut filled = github.clone();
    filled.vars[0].value = " bearer abc ".into();
    let made = save(&shown, &filled).unwrap();
    assert_eq!(made.secrets["Authorization"], "abc");
    assert_eq!(made.server.vars[0].prefix, "Bearer ");
    assert!(made.server.vars[0].value.is_empty() && made.server.id.is_empty());
    // 自己加的一行：固定的一段照写的认
    let mut own = draft_new(&pasted("https://a.test/mcp", 0).unwrap());
    own.vars = vec![
        McpField {
            name: "Authorization".into(),
            value: "Basic eA==".into(),
            secret: true,
            ..McpField::default()
        },
        McpField::default(),
    ];
    let made = save(&shown, &own).unwrap();
    assert_eq!(made.server.vars.len(), 1, "空着的一行不算");
    assert_eq!(made.server.vars[0].prefix, "Basic ");
    assert_eq!(made.secrets["Authorization"], "eA==");
    assert_eq!(
        check(&shown, &own).notes[0].text,
        "密钥由 Kuai 保管，不写入各程序的配置"
    );
}

#[test]
fn 编辑_改了地址密钥要重填() {
    let mut row = server("db", "db", cmd("uvx", &["db", "--mode", "a b"]));
    row.server.vars = vec![secret("DB_TOKEN")];
    row.server.off = ["pi".to_string()].into();
    let shown = board(vec![row, linear()]);
    let draft = draft_edit(&shown, "db").unwrap();
    assert_eq!(draft.title, "编辑 db");
    assert_eq!(draft.at, "uvx db --mode \"a b\"");
    assert_eq!(check(&shown, &draft).kept, [true]);
    let same = save(&shown, &draft).unwrap();
    assert_eq!(
        same.server, shown.servers[0].server,
        "没动的存下去一样，开关、范围还在"
    );
    assert!(same.secrets.is_empty());

    let moved = McpDraft {
        at: "uvx db2".into(),
        ..draft.clone()
    };
    let said = check(&shown, &moved);
    assert_eq!(said.kept, [false]);
    assert_eq!(said.notes[0].text, "更改命令后需重新填写密钥");
    assert!(said.notes[0].warn);
    assert!(save(&shown, &moved).is_ok(), "先存着，写「缺少密钥」");
    // 填了就不提醒
    let mut typed = moved.clone();
    typed.vars[0].value = "t".into();
    assert!(check(&shown, &typed).notes.iter().all(|note| !note.warn));

    let wrong = |change: &dyn Fn(&mut McpDraft)| {
        let mut draft = draft.clone();
        change(&mut draft);
        save(&shown, &draft).unwrap_err()
    };
    assert_eq!(
        wrong(&|one| one.at = "uvx \"x".into()),
        "命令中的引号不完整"
    );
    assert_eq!(wrong(&|one| one.at = " ".into()), "请填写命令");
    assert_eq!(wrong(&|one| one.name.clear()), "请填写名称");
    let named = McpDraft {
        name: "linear".into(),
        ..draft.clone()
    };
    assert_eq!(check(&shown, &named).notes[0].text, "已有同名服务");
}

#[test]
fn 编辑网址_传输方式跟着地址() {
    let mut row = server("a", "a", url("https://a.test/x"));
    row.server.kind = Kind::Url {
        url: "https://a.test/x".into(),
        sse: true,
    };
    let shown = board(vec![row]);
    let draft = draft_edit(&shown, "a").unwrap();
    let kind = |at: &str| {
        let draft = McpDraft {
            at: at.into(),
            ..draft.clone()
        };
        save(&shown, &draft).unwrap().server.kind
    };
    let of = |url: &str, sse| Kind::Url {
        url: url.into(),
        sse,
    };
    assert_eq!(
        kind("https://a.test/x"),
        of("https://a.test/x", true),
        "没动过的照原来的"
    );
    assert_eq!(kind("https://a.test/mcp"), of("https://a.test/mcp", false));
    assert_eq!(
        kind("https://a.test/sse?a=1"),
        of("https://a.test/sse?a=1", true)
    );
}

fn found() -> Board {
    let mut shown = board(vec![linear()]);
    let context = || url("https://mcp.context7.com/mcp");
    shown.own = vec![
        own("claude", "context7", "~/.claude.json", context()),
        own("codex", "Context7", "~/.codex/config.toml", context()),
        own(
            "agy",
            "context7",
            "~/.gemini/c.json",
            cmd("npx", &["-y", "c7"]),
        ),
        own("claude", "linear", "~/.claude.json", url("https://x.test")),
        Own {
            off: true,
            ..own(
                "codex",
                "figma",
                "~/.codex/config.toml",
                url("https://f.test"),
            )
        },
        Own {
            shared: true,
            ..own("claude", "repo", ".mcp.json", url("https://r.test"))
        },
    ];
    shown
}

#[test]
fn 各程序自己配的合着列() {
    let shown = page(&found(), &[]);
    let by: Vec<&str> = shown.own.iter().map(|own| own.by.as_str()).collect();
    assert_eq!(
        by,
        [
            "由 Claude Code、Codex 配置",
            "由 Antigravity 配置",
            "由 Claude Code 配置",
            "由 Codex 配置",
            "由 Claude Code 配置",
        ]
    );
    assert_eq!(shown.own[0].paths, "~/.claude.json\n~/.codex/config.toml");
    assert_eq!(
        (shown.own[3].tag.as_str(), shown.own[4].tag.as_str()),
        ("已停用", "仓库配置")
    );
    // Kuai 里有同名的并过去，仓库里的不动
    assert_eq!(shown.adoptable, 2);
    assert_eq!(
        (shown.own[2].tag.as_str(), shown.own[2].twin.as_str()),
        ("与上方同名", "linear")
    );
    assert!(shown.own[4].adopt.is_empty() && shown.own[4].drop.is_empty());
}

#[test]
fn 接管按名称合并_内容不同的要选() {
    let shown = found();
    let first = adopting(&shown, "", &[]);
    assert_eq!(first.groups.len(), 2);
    let context = &first.groups[0];
    assert_eq!(context.note, "内容不同，请选择一项");
    let by: Vec<&str> = context.choices.iter().map(|one| one.by.as_str()).collect();
    assert_eq!(by, ["Claude Code、Codex", "Antigravity"]);
    assert_eq!(context.choices[1].transport, "命令");
    assert!(context.on && !first.groups[1].on, "停用着的默认不勾");
    assert!(
        !context.stay && !context.ways[0].stay,
        "远程的默认移到 Kuai"
    );
    let names =
        |ask: Adopt| -> Vec<String> { ask.items.into_iter().map(|one| one.program).collect() };

    // 移到 Kuai：内容一样的都移走，不同的写明保留
    assert_eq!(
        first.drops,
        [
            "从 ~/.claude.json 中移除 context7",
            "从 ~/.codex/config.toml 中移除 Context7"
        ]
    );
    assert_eq!(
        first.keeps,
        ["context7：Antigravity 中的同名服务内容不同，保留"]
    );
    assert_eq!(names(adopt_items(&shown, "", &[])), ["claude", "codex"]);
    let pick = |group: &McpGroup, pick: u32, stay: bool| McpChosen {
        key: group.key.clone(),
        on: true,
        pick,
        stay,
    };
    let chosen = [pick(context, 1, false), pick(&first.groups[1], 0, false)];
    let other = adopting(&shown, "", &chosen);
    assert_eq!(other.count, 2);
    assert_eq!(
        other.keeps,
        ["context7：Claude Code、Codex 中的同名服务内容不同，保留"]
    );
    assert_eq!(names(adopt_items(&shown, "", &chosen)), ["agy", "codex"]);
    // 留在原处：只记一处，不删
    let chosen = [pick(context, 0, true)];
    assert!(adopting(&shown, "", &chosen).drops.is_empty());
    let ask = adopt_items(&shown, "", &chosen);
    assert_eq!((ask.items.len(), ask.items[0].stay), (1, Some(true)));
    // 从一行进来的只有它，停用着的也勾上
    let row = &page(&shown, &[]).own[3];
    let one = adopting(&shown, &row.key, &[]);
    assert_eq!((one.groups.len(), one.count), (1, 1));
    assert_eq!(one.title, "由 Kuai 管理 figma？");
}

#[test]
fn 本机软件维护的建议留在原处_留着的写在哪() {
    let mut shown = board(vec![linear()]);
    let at = "http://127.0.0.1:5101/mcp";
    shown.own = vec![own("codex", "tool", "~/.codex/config.toml", url(at))];
    let one = adopting(&shown, "", &[]).groups.remove(0);
    assert!(one.stay && one.ways[0].stay && !one.why.is_empty());
    shown.servers[0].stay = Some(mcp::Stay {
        path: "~/.codex/config.toml".into(),
        ..mcp::Stay::default()
    });
    let row = page(&shown, &[]).rows.remove(0);
    assert_eq!(row.stay, "留在 ~/.codex/config.toml");
    assert!(!row.need);
    shown.servers[0].stay.as_mut().unwrap().gone = true;
    let row = page(&shown, &[]).rows.remove(0);
    assert!(row.need && row.state.text == "原配置中已没有此服务");
    shown.servers[0].stay = None;
    shown.servers[0].back = "~/.claude.json".into();
    let row = page(&shown, &[]).rows.remove(0);
    assert!(row.need && row.back.contains("~/.claude.json"));
}

#[test]
fn 接管的结果逐条写() {
    let took_one = |name: &str, why: &str, added: bool| Took {
        pick: Pick {
            program: "codex".into(),
            name: name.into(),
            stay: Some(false),
            ..Pick::default()
        },
        why: why.into(),
        added,
        backup: match why.is_empty() {
            true => String::new(),
            false => "~/.kuai/backups/1".into(),
        },
    };
    let done = Adopted {
        board: board(vec![linear()]),
        done: vec![
            took_one("a", "", true),
            took_one("linear", "文件被占用", false),
            took_one("b", "没有命令", false),
        ],
    };
    let shown = took(&done);
    let texts: Vec<&str> = shown.iter().map(|one| one.text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "已由 Kuai 管理",
            "已由 Kuai 管理，原配置移除失败：文件被占用",
            "未能接管：没有命令"
        ]
    );
    assert_eq!(shown[1].backup, "备份：~/.kuai/backups/1");
    assert!(shown[1].bad && !shown[0].bad);
    assert_eq!(retry(&shown[1].pick).items, [done.done[1].pick.clone()]);
    // 新来的接着检查
    assert_eq!(added(&board(Vec::new()), &done.board), ["linear"]);
    assert!(added(&done.board, &done.board).is_empty());
}

#[test]
fn 从配置中移除_内容一样的几家一起() {
    let shown = found();
    let key = page(&shown, &[]).own[0].key.clone();
    let ask = dropping(&shown, &key).unwrap();
    assert_eq!(ask.lines, ["~/.claude.json", "~/.codex/config.toml"]);
    assert_eq!(drop_items(&shown, &key).items.len(), 2);
    assert_eq!(dropping(&shown, "none"), None);
}

#[test]
fn 移到_kuai_的确认写出从哪移除() {
    let mut shown = found();
    shown.servers[0].shadowed = vec!["claude".into()];
    let ask = takeover(&shown, "linear", "claude").unwrap();
    assert_eq!(ask.title, "将 Linear 移到 Kuai？");
    assert!(ask.body.starts_with("两者内容不同，将使用 Kuai 中的。"));
    assert_eq!(ask.lines, ["从 ~/.claude.json 中移除 linear"]);
    let items = takeover_items(&shown, "linear", "claude");
    assert_eq!(items.items[0].digest, "claude-linear");
    // 内容一样的不提
    shown.own[3].kind = url("https://mcp.linear.app/mcp");
    let ask = takeover(&shown, "linear", "claude").unwrap();
    assert!(ask.body.starts_with("移动后由 Kuai 统一控制"));
}

#[test]
fn 写配置_删除的确认() {
    let shown = board(vec![linear()]);
    let on = agree(&shown, "agy", true).unwrap();
    assert_eq!(on.title, "写入 Antigravity 的配置？");
    assert!(on.body.contains("~/.gemini/config/mcp_config.json"));
    assert!(
        agree(&shown, "agy", false)
            .unwrap()
            .body
            .contains("无法使用")
    );
    assert_eq!(agree(&shown, "none", true), None);

    let plain = removal(&shown, "linear", "").unwrap();
    assert_eq!(plain.body, "将从此主机删除。此操作无法撤销。");
    let mut keyed = shown.clone();
    keyed.servers[0].server.vars = vec![secret("K")];
    let body = removal(&keyed, "linear", "dev 上的也将删除。")
        .unwrap()
        .body;
    assert_eq!(
        body,
        "将从此主机删除，包括保存的密钥。dev 上的也将删除。此操作无法撤销。"
    );
}

#[test]
fn 主机给的网址不正经的不打开() {
    let opens = |url: &str| {
        let started = mcp::Logging {
            url: url.into(),
            ..Default::default()
        };
        login("Notes", &started, true).url
    };
    for bad in [
        "javascript:alert(1)",
        "javascript://a.test/%0aalert(1)",
        "JavaScript:alert(1)",
        "data:text/html,x",
        "file:///etc/passwd",
        "http://a.test/authorize",
        "a.test",
        "",
    ] {
        assert_eq!(opens(bad), "", "{bad}");
    }
    for good in [
        "https://a.test/authorize?x=1",
        "http://127.0.0.1:9/authorize",
    ] {
        assert_eq!(opens(good), good);
    }
}

#[test]
fn 登录_要登录和过期了的给按钮_登记客户端() {
    let checked = |end| {
        Some(Checked {
            at: NOW - HOUR,
            end,
        })
    };
    let mut row = server("notes", "Notes", url("https://a.test/mcp"));
    row.checked = checked(End::Login);
    let shown = board(vec![row.clone()]);
    let state = page(&shown, &[]).rows[0].state.clone();
    assert_eq!((&*state.text, state.act), ("需要登录", McpAct::Login));
    assert_eq!(side(&shown).need, "1 个需要处理");

    // 过期了：上次检查还是通的也写过期
    row.checked = checked(End::Ok { tools: Vec::new() });
    row.signed = Some(Signed::Expired);
    let shown = board(vec![row.clone()]);
    let one_of = |shown: &Board| one(shown, "notes", &[], clock()).unwrap();
    assert_eq!(one_of(&shown).row.state.text, "登录已过期");
    assert!(one_of(&shown).expired);
    assert_eq!(one_of(&shown).row.state.act, McpAct::Login);
    assert!(page(&shown, &[]).rows[0].need);
    row.signed = Some(Signed::In);
    let shown = board(vec![row.clone()]);
    assert_eq!(one_of(&shown).signed, "已登录");
    assert!(!one_of(&shown).expired);
    assert_eq!(side(&shown).need, "");

    let mut started = mcp::Logging {
        host: "a.test".into(),
        ..Default::default()
    };
    let made = login("Notes", &started, true);
    assert_eq!(made.title, "登录 Notes");
    assert!(made.text.contains("a.test") && !made.only_paste && !made.client);
    // 这一端收不到：只能粘贴
    let deaf = login("Notes", &started, false);
    assert!(deaf.only_paste && deaf.paste != made.paste);
    started.paste = true;
    let taken = login("Notes", &started, true);
    assert!(taken.only_paste && taken.paste.contains("41873"));
    started.needs_client = true;
    let made = login("Notes", &started, true);
    assert!(made.client);
    assert_eq!(made.redirect, "http://127.0.0.1:41873/callback");

    let made = login_client(&shown, "notes", " c1 ", "s1").unwrap();
    let client = made.server.client.clone().unwrap();
    assert_eq!((&*client.id, client.secret), ("c1", true));
    assert_eq!(made.secrets[mcp::CLIENT_SECRET], "s1");
    // 编辑时：没动的照旧，密钥空着是照存着的；换了 ID 的要重填
    row.server.client = Some(client.clone());
    let shown = board(vec![row]);
    let mut draft = draft_edit(&shown, "notes").unwrap();
    assert_eq!(draft.client, "c1");
    assert!(check(&shown, &draft).client_kept);
    let same = save(&shown, &draft).unwrap();
    assert!(same.server.client == Some(client) && same.secrets.is_empty());
    draft.client = "c2".into();
    assert!(!check(&shown, &draft).client_kept);
    assert!(!save(&shown, &draft).unwrap().server.client.unwrap().secret);
    draft.client.clear();
    assert_eq!(save(&shown, &draft).unwrap().server.client, None);
}

#[test]
fn 目录里的_不能自动添加的_要填的带说明() {
    let found = |servers: serde_json::Value| {
        let page = serde_json::json!({ "servers": servers }).to_string();
        fr_core::mcp_market::read(page.as_bytes()).unwrap()
    };
    let found = found(serde_json::json!([
        { "server": { "name": "me/pg", "title": "PG", "packages": [{
            "registryType": "npm", "identifier": "pg", "version": "1.0", "transport": { "type": "stdio" },
            "environmentVariables": [{ "name": "PG_URL", "isRequired": true, "isSecret": true, "description": "Where" }],
        }] } },
        { "server": { "name": "me/net", "packages": [{ "registryType": "nuget", "transport": { "type": "stdio" } }] } },
        { "server": { "name": "me/web", "remotes": [{ "type": "streamable-http", "url": "https://a.test/mcp" }] } },
    ]));
    let shown = board(vec![server("web", "Web", url("https://a.test/mcp"))]);
    let draft = market_draft(&found[0]).unwrap();
    assert_eq!((&*draft.name, &*draft.vars[0].hint), ("PG", "Where"));
    assert_eq!(save(&shown, &draft), Err("请填写 PG_URL".into()));
    assert!(market_draft(&found[1]).is_none());
}

/// 几台主机各自的清单；没连着的给 None。
fn on<'a>(all: &'a [(&'a str, Option<Board>)]) -> Vec<McpPlace<'a>> {
    let place = |(name, board): &'a (&'a str, Option<Board>)| McpPlace {
        name,
        board: board.as_ref(),
        checking: &[],
        note: if board.is_some() { "" } else { "未连接" },
    };
    all.iter().map(place).collect()
}

#[test]
fn 一个服务在各台主机上_写几个工具或缺什么() {
    let pg = || server("a", "pg", cmd("uvx", &["db"]));
    let tools = |n: usize| End::Ok {
        tools: vec!["t".into(); n],
    };
    let lost = End::NoCommand {
        command: "uvx".into(),
    };
    let why = "connection refused".to_string();
    let all = [
        ("desk", Some(board(vec![end(pg(), tools(3))]))),
        ("dev", Some(board(vec![end(pg(), lost)]))),
        ("nas", Some(board(vec![end(pg(), End::Failed { why })]))),
        ("new", Some(board(Vec::new()))),
        ("off", None),
    ];
    let places = on(&all);
    let list = hosts("a", &places);
    let said: Vec<_> = (list.iter())
        .map(|host| (&*host.text, &*host.note, host.act, host.live))
        .collect();
    assert_eq!(
        said,
        [
            ("3 个工具", "", McpAct::None, true),
            ("未找到命令 uvx", "请在此主机上安装 uv", McpAct::Retry, true),
            ("无法连接", "connection refused", McpAct::Retry, true),
            ("尚未同步", "", McpAct::None, true),
            ("未连接", "", McpAct::None, false),
        ]
    );
    // 连不上可能只是一时的，不算用不了
    let pg_row = page(&all[0].1.clone().unwrap(), &[]).rows.remove(0);
    let usable = |places: &[McpPlace]| elsewhere(&pg_row, places).usable;
    assert_eq!(usable(&places), "仅 desk、nas 可用");
    assert_eq!(usable(&places[..1]), "");
    // 没检查过的不知道能不能用
    let fresh = Some(board(vec![pg()]));
    let unknown = McpPlace {
        board: fresh.as_ref(),
        ..places[0]
    };
    assert_eq!(usable(&[places[1], unknown]), "");
    let same = [places[1], places[1]];
    assert_eq!(usable(&same), "", "都用不了：状态里写着");
    // 刚加的，那台还没检查过
    let fresh = [("desk", Some(board(vec![pg()])))];
    assert!(unchecked("a", &on(&fresh)[0]) && !unchecked("a", &places[0]));
}

#[test]
fn 依次登录要登录的几台_没检查过的也算() {
    let linear = || server("l", "Linear", url("https://mcp.linear.app/mcp"));
    let signed = |signed: Signed| Row {
        signed: Some(signed),
        ..self::linear()
    };
    let mut signed_in = signed(Signed::In);
    signed_in.server.id = "l".into();
    let mut expired = signed(Signed::Expired);
    expired.server.id = "l".into();
    let all = [
        ("desk", Some(board(vec![signed_in]))),
        ("dev", Some(board(vec![end(linear(), End::Login)]))),
        ("nas", Some(board(vec![linear()]))),
        ("old", Some(board(vec![expired]))),
        ("off", None),
    ];
    let places = on(&all);
    assert_eq!(logins("l", &places), [1, 2, 3]);
    let list = hosts("l", &places);
    assert!(list[0].signed && !list[1].signed && !list[3].signed);
    assert_eq!((&*list[3].text, list[3].act), ("登录已过期", McpAct::Login));
    // 哪台都没说过要登录：没检查过的不算
    assert_eq!(logins("l", &places[2..3]), [0u32; 0]);

    let names = ["dev".to_string(), "nas".to_string()];
    let said = |at, opened| -> Vec<String> {
        let all = steps("", &names, at, opened).list.into_iter();
        all.map(|one| format!("{}{}", one.text, if one.now { "*" } else { "" }))
            .collect()
    };
    assert_eq!(said(0, false), ["未登录*", "未登录"]);
    assert_eq!(said(1, true), ["已登录", "等待登录…*"]);
    assert!(
        steps("", &names[..1], 0, true).list.is_empty(),
        "只有一台不列"
    );
}
