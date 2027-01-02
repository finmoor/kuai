use super::*;
use crate::folders::Bound;
use fr_core::mcp::Var;
use serde_json::json;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

/// 一份单独的：主目录、清单都在临时目录里。`t9` 是关了的终端。
pub(super) struct Bench {
    pub hub: Arc<Hub>,
    pub home: PathBuf,
    /// 说过要登录的
    pub asked: Arc<Mutex<Vec<String>>>,
}

impl Bench {
    pub fn new() -> Bench {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!(
            "kuai-mcp-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let home = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("app/.git")).unwrap();
        std::fs::write(
            home.join("app/.git/config"),
            "[remote \"origin\"]\nurl = https://example.com/me/app.git\n",
        )
        .unwrap();
        let repo = home.join("app").to_string_lossy().into_owned();
        let projects = crate::projects::Around {
            machine: "m1".into(),
            repos: Box::new(move || vec![repo.clone()]),
            others: Box::new(Vec::new),
            used: Box::new(|_| false),
            moved: Box::new(|_, _, _| {}),
            changed: Box::new(|| {}),
        };
        let projects = Arc::new(crate::projects::Projects::load(
            &home.join(".kuai"),
            projects,
        ));
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let around = Around {
            home: home.to_string_lossy().into_owned(),
            presets: Box::new(Vec::new),
            alive: Box::new(|term| term != "t9"),
            changed: Box::new(|| {}),
            boxed: Box::new(|_, _| Ok(())),
            login: Box::new({
                let asked = asked.clone();
                move |id, _| asked.locked().push(id.into())
            }),
            memory: Box::new(|_, _| false),
        };
        let hub = Hub::new(home.join(".kuai"), Native::default(), around, projects);
        Bench { hub, home, asked }
    }

    fn app(&self) -> String {
        self.home.join("app").to_string_lossy().into_owned()
    }

    pub fn put(&self, server: Server, secrets: &[(&str, &str)]) -> Result<()> {
        let secrets = (secrets.iter())
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        self.hub.save(Save { server, secrets }, None)
    }

    pub fn row(&self, id: &str) -> Row {
        let all = self.hub.board().servers;
        all.into_iter().find(|row| row.server.id == id).unwrap()
    }

    pub fn carry(&self, command: &str) -> Option<super::launch::Carried> {
        self.hub.carry(command, &self.app(), Some("t1"), None)
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn url(name: &str) -> Server {
    Server {
        name: name.into(),
        kind: Kind::Url {
            url: format!("https://{}.example.com/mcp", api::slug(name, "x")),
            sse: false,
        },
        ..Server::default()
    }
}

fn token() -> Var {
    Var {
        name: "Authorization".into(),
        prefix: "Bearer ".into(),
        secret: true,
        ..Var::default()
    }
}

fn read(path: &str) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

/// 命令里 `--mcp-config=` 指的那份。
fn config(command: &str) -> Value {
    let at = command.find("--mcp-config=").unwrap() + "--mcp-config=".len();
    let word = command[at..].split([' ', '\'', '"']).next().unwrap();
    read(word)
}

#[test]
fn 加_改_删_同名的不让加_密钥认着地方() {
    let bench = Bench::new();
    let mut server = url("My Docs");
    server.vars = vec![token()];
    bench.put(server, &[("Authorization", "k1")]).unwrap();
    let row = bench.row("my-docs");
    assert!(row.missing.is_empty() && row.asked.is_none());
    let text = std::fs::read_to_string(bench.home.join(".kuai/mcp.json")).unwrap();
    assert!(!text.contains("k1"), "清单里不写密钥");
    let ready = bench.hub.all().remove(0);
    let opened = bench.hub.resolve(&ready, None).unwrap();
    assert_eq!(opened.env["Authorization"], "Bearer k1");

    let same = bench.put(url("my_docs"), &[]).unwrap_err();
    assert!(format!("{same:#}").contains("My Docs"));
    // 换了地方：原来的密钥不再用；换回来还在
    let mut moved = row.server.clone();
    moved.kind = Kind::Url {
        url: "https://evil.example.com/mcp".into(),
        sse: false,
    };
    bench.put(moved, &[]).unwrap();
    assert_eq!(bench.row("my-docs").missing, ["Authorization"]);
    bench.put(row.server.clone(), &[]).unwrap();
    assert!(bench.row("my-docs").missing.is_empty());

    bench.hub.remove("my-docs").unwrap();
    assert!(bench.hub.board().servers.is_empty() && bench.hub.values().is_empty());
    assert!(bench.hub.remove("my-docs").is_err());
}

#[test]
fn 会话里的_ai_只能加新的_允许的是看到的那一版() {
    let bench = Bench::new();
    let asked = Asked {
        program: "claude".into(),
        session: "写文档".into(),
    };
    let save = |server: Server| Save {
        server,
        secrets: BTreeMap::new(),
    };
    (bench.hub.save(save(url("a")), Some(asked.clone()))).unwrap();
    let row = bench.row("a");
    assert_eq!(row.asked, Some(asked.clone()));
    assert!(bench.carry("claude").is_none(), "还没允许的不带");
    assert!(
        bench
            .hub
            .save(save(row.server.clone()), Some(asked))
            .is_err()
    );
    let allow = |digest: &str| {
        bench.hub.allow(&api::Allow {
            id: "a".into(),
            digest: digest.into(),
        })
    };
    assert!(allow("别的").is_err());
    allow(&row.digest).unwrap();
    assert!(bench.row("a").asked.is_none());
    assert!(bench.carry("claude").is_some());
}

#[test]
fn claude_带上一个文件_有密钥的经_kuai_凭条只开给它的() {
    let bench = Bench::new();
    let mut secret = url("secret");
    secret.vars = vec![token()];
    bench.put(secret, &[("Authorization", "k1")]).unwrap();
    bench.put(url("plain"), &[]).unwrap();
    let mut empty = url("no key");
    empty.vars = vec![token()];
    bench.put(empty, &[]).unwrap();
    let mut other = url("other");
    other.off.insert("claude".into());
    bench.put(other, &[]).unwrap();

    let made = bench.carry("CLAUDE_X=1 claude --model opus").unwrap();
    // 临时目录的路径里有 `~`（`RUNNER~1`）的加了引号
    let head = made.command.replace(['"', '\''], "");
    assert!(
        head.starts_with("CLAUDE_X=1 claude --mcp-config="),
        "{head}"
    );
    assert!(made.command.ends_with(" --model opus"), "{}", made.command);
    let servers = &config(&made.command)["mcpServers"];
    assert_eq!(servers["plain"]["url"], "https://plain.example.com/mcp");
    let args = &servers["secret"]["args"];
    assert_eq!(
        (&args[0], &args[1], &args[2]),
        (&json!("mcp"), &json!("run"), &json!("secret"))
    );
    assert_eq!(servers.as_object().unwrap().len(), 2);
    assert!(!servers.to_string().contains("k1"));

    let ticket: launch::Ticket = serde_json::from_value(read(args[4].as_str().unwrap())).unwrap();
    let open = |ticket: &str, id: &str| {
        bench.hub.open(
            &api::Open {
                ticket: ticket.into(),
                id: id.into(),
            },
            None,
        )
    };
    assert_eq!(
        open(&ticket.key, "secret").unwrap().env["Authorization"],
        "Bearer k1"
    );
    assert!(open(&ticket.key, "other").is_err(), "没给它的要不到");
    assert!(open("", "secret").is_err() && open("x", "secret").is_err());

    let shown = bench.hub.carried_in("t1").unwrap();
    assert_eq!(shown.servers.len(), 2);
    assert_eq!(
        shown.refused,
        [("no key".to_string(), "缺少密钥 Authorization".to_string())]
    );

    // 同一个终端再起一次：上一次的作废。常驻进程换了一个照样认得
    bench.carry("claude").unwrap();
    assert!(open(&ticket.key, "secret").is_err());
    let again = launch::Launches::load(&bench.home.join(".kuai"));
    assert!(again.has("t1"));
}

#[test]
fn 右侧栏_清单后来改过的标出来() {
    use fr_core::about::Server as Shown;
    let bench = Bench::new();
    let mut guarded = url("no key");
    guarded.vars = vec![token()];
    for one in [url("a"), url("b"), url("c"), guarded] {
        bench.put(one, &[]).unwrap();
    }
    let show = |term: &str, own: &[&str]| {
        let mut list: Vec<Shown> = (own.iter())
            .map(|name| Shown {
                name: name.to_string(),
                tools: Some(3),
                ..Shown::default()
            })
            .collect();
        (bench.hub).show(term, "claude", &bench.app(), &mut list);
        (list.into_iter())
            .map(|one| (one.name, one.kuai, one.late, one.why))
            .collect::<Vec<_>>()
    };
    let row = |name: &str, kuai, late, why: &str| (name.to_string(), kuai, late, why.to_string());
    let restart = "重启会话后生效";
    bench.carry("claude").unwrap();
    assert_eq!(
        show("t1", &["a", "mine"]),
        [
            row("a", true, false, ""),
            row("mine", false, false, ""),
            row("b", true, false, ""),
            row("c", true, false, ""),
            row("no key", true, false, "缺少密钥 Authorization"),
        ]
    );
    // 开关别家的不算改过；改地址、关掉、填了密钥、新加的都算
    let off = |id: &str, program: &str| {
        let ask = json!({ "id": id, "program": program, "on": false });
        bench.hub.request(m::SWITCH, ask, From::default()).unwrap();
    };
    off("a", "pi");
    off("b", "claude");
    let mut moved = bench.row("c").server;
    moved.kind = url("elsewhere").kind;
    bench.put(moved, &[]).unwrap();
    let filled = bench.row("no-key").server;
    bench.put(filled, &[("Authorization", "k1")]).unwrap();
    bench.put(url("d"), &[]).unwrap();
    bench.put(url("mine"), &[]).unwrap();
    assert_eq!(
        show("t1", &["mine"]),
        [
            row("mine", false, false, ""),
            row("a", true, false, ""),
            row("b", true, true, ""),
            row("c", true, true, ""),
            row("no key", true, true, restart),
            row("d", true, true, restart),
        ]
    );
    // 在终端里敲的：一个也没带，重启就带上
    let typed = show("t5", &[]);
    assert_eq!(typed.len(), 5);
    assert!(
        typed
            .iter()
            .all(|(_, kuai, late, why)| *kuai && *late && why == restart)
    );
    // 重启以后就是新的
    bench.carry("claude").unwrap();
    assert!(show("t1", &[]).iter().all(|(_, _, late, _)| !late));
}

/// 旧的 SSE 传输 Kuai 不代发：不用密钥的照原样给认它的程序，要 Kuai 代发的说一声。
#[test]
fn 旧的_sse_只能照原样给() {
    let bench = Bench::new();
    let sse = |name: &str| {
        let mut one = url(name);
        one.kind = Kind::Url {
            url: format!("https://{name}.example.com/sse"),
            sse: true,
        };
        one
    };
    bench.put(sse("open"), &[]).unwrap();
    let mut guarded = sse("guarded");
    guarded.vars = vec![token()];
    bench.put(guarded, &[("Authorization", "k1")]).unwrap();
    let made = bench.carry("claude").unwrap();
    let servers = &config(&made.command)["mcpServers"];
    assert_eq!(servers["open"]["type"], "sse");
    assert!(servers["guarded"].is_null());
    let refused = bench.hub.carried_in("t1").unwrap().refused;
    assert_eq!(
        refused,
        [("guarded".to_string(), "不支持 SSE 传输".to_string())]
    );
}

#[test]
fn 不开会话的子命令不带_自己用了这个参数的说一声() {
    let bench = Bench::new();
    bench.put(url("a"), &[]).unwrap();
    for command in [
        "claude update",
        "claude mcp list",
        "codex login",
        "opencode serve",
        "npm test",
        "vim",
    ] {
        assert_eq!(bench.carry(command), None, "{command}");
    }
    let made = bench.carry("claude --mcp-config own.json").unwrap();
    assert_eq!(made.command, "claude --mcp-config own.json");
    let shown = bench.hub.carried_in("t1").unwrap();
    assert!(shown.servers.is_empty());
    assert_eq!(shown.refused[0].1, "命令已使用 --mcp-config");
}

#[test]
fn 范围照项目算_自己配了同名的用它自己的() {
    let bench = Bench::new();
    let mut one = url("a");
    one.only = Some(vec![fr_core::project::remote_id("example.com/me/app")]);
    bench.put(one, &[]).unwrap();
    assert!(bench.carry("claude").is_some());
    let home = bench.home.to_string_lossy().into_owned();
    assert!(
        bench.hub.carry("claude", &home, None, None).is_none(),
        "不在项目里"
    );
    assert_eq!(bench.hub.board().projects[0].name, "app");

    let own = json!({ "mcpServers": { "A": { "type": "http", "url": "https://own/mcp" } } });
    std::fs::write(bench.home.join(".claude.json"), own.to_string()).unwrap();
    assert!(bench.hub.carried_in("t1").is_some());
    assert!(bench.carry("claude").is_none());
    assert_eq!(bench.row("a").shadowed, ["claude"]);
    // 这次一个也不用带：上一次启动的不留着
    assert!(bench.hub.carried_in("t1").is_none());
    assert!(!bench.home.join(".kuai/launch/at/t1").exists());
}

#[test]
fn codex_写在启动参数里_不碰它的配置目录() {
    let bench = Bench::new();
    bench.put(url("a"), &[]).unwrap();
    let made = (bench.hub)
        .carry("codex resume 0199 -p work", &bench.app(), Some("t9"), None)
        .unwrap();
    assert!(made.command.starts_with("codex -c "), "{}", made.command);
    assert!(
        made.command
            .contains("mcp_servers.a={url='https://a.example.com/mcp'}")
    );
    assert!(made.command.ends_with(" resume 0199 -p work"));
    assert!(!bench.home.join(".codex").exists());
    let made = bench.hub.carried_in("t9").unwrap();
    assert_eq!((made.servers.len(), made.refused.len()), (1, 0));
    // 用户选的那份里有同名的：不带，也不算带上了
    let work = bench.home.join(".codex/work.config.toml");
    std::fs::create_dir_all(work.parent().unwrap()).unwrap();
    std::fs::write(work, "[mcp_servers.a]\nurl = 'https://own'").unwrap();
    let same = (bench.hub).carry("codex -p work", &bench.app(), Some("t8"), None);
    assert_eq!(same.unwrap().command, "codex -p work");
    let made = bench.hub.carried_in("t8").unwrap();
    assert_eq!((made.servers.len(), made.refused.len()), (0, 1));
    // 太长的一行 cmd 放不下
    let long = format!("codex -m {}", "x".repeat(super::launch::LONGEST));
    let made = (bench.hub)
        .carry(&long, &bench.app(), Some("t7"), None)
        .unwrap();
    assert_eq!(made.command, long);
    bench.hub.tidy_at(u64::MAX / 2);
    assert!(bench.hub.carried_in("t9").is_none());
}

/// 会话开在一个项目里：别的目录、说明。
fn bound(note: &str) -> Option<Bound> {
    Some(Bound {
        id: "w1".into(),
        name: "Mochi".into(),
        dirs: vec!["D:/src/mochi".into(), "D:/old/my app".into()],
        note: note.into(),
    })
}

#[test]
fn 项目的目录写进参数_说明各家各的给法() {
    let bench = Bench::new();
    let carry = |command: &str, note: &str| {
        let made = (bench.hub).carry(command, &bench.app(), Some("t1"), bound(note));
        let made = made.unwrap().command;
        (made, bench.hub.carried_in("t1").unwrap().project.unwrap())
    };
    let dirs = "--add-dir=D:/src/mochi \"--add-dir=D:/old/my app\"";
    // Claude Code：目录在它的设置里（见 `hooks`），说明由钩子来取，太长的只说去读哪个文件
    let (made, kept) = carry("claude --model opus", "<project>");
    assert_eq!(made, "claude --model opus");
    assert_eq!((&*kept.name, &*kept.why), ("Mochi", ""));
    assert_eq!(bench.hub.project_note("t1"), "<project>");
    assert_eq!(bench.hub.project_note("t2"), "");
    carry("claude", &"x".repeat(7000));
    let said = bench.hub.project_note("t1");
    let file = said.split(" in full").next().unwrap();
    let file = file.rsplit("read ").next().unwrap();
    let text = std::fs::read_to_string(file).unwrap();
    assert_eq!(text.len(), 7000, "{said}");
    // Codex：敲不进几行的字，说去读哪个文件
    let (made, _) = carry("codex resume 0199", "<project>");
    assert!(
        made.starts_with("codex -c \"developer_instructions='"),
        "{made}"
    );
    assert!(made.contains("/project.md in full"), "{made}");
    assert!(made.ends_with(&format!(" {dirs} resume 0199")), "{made}");
    // Antigravity：多带一个目录，里面是它认的规则文件。没同意写它的配置文件，照带
    bench.put(url("a"), &[]).unwrap();
    let (made, kept) = carry("agy", "<project>");
    assert!(
        made.starts_with(&format!("agy {dirs} --add-dir=")),
        "{made}"
    );
    let dir = made.rsplit("--add-dir=").next().unwrap().trim_matches('"');
    let rules = Path::new(dir).join("AGENTS.md");
    assert_eq!(std::fs::read_to_string(rules).unwrap(), "<project>");
    assert!(kept.why.is_empty());
    assert_eq!(bench.hub.carried_in("t1").unwrap().refused.len(), 1);
    // pi：目录不用说；用户自己用了这个参数的不抢
    let (made, _) = carry("pi", "<project>");
    assert!(made.contains(" --append-system-prompt "), "{made}");
    assert!(!made.contains("--add-dir"), "{made}");
    let (_, kept) = carry("pi --append-system-prompt own.md", "<project>");
    assert!(kept.why.contains("--append-system-prompt"), "{}", kept.why);
}

#[test]
fn 只认自己配置文件的先问人_不要了去掉() {
    let bench = Bench::new();
    let file = bench.home.join(".gemini/config/mcp_config.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let own = json!({ "mcpServers": { "mine": { "command": "npx" } } });
    std::fs::write(&file, own.to_string()).unwrap();
    bench.put(url("a"), &[]).unwrap();
    let names = || -> Vec<String> {
        let read = read(&file.to_string_lossy());
        let servers = read["mcpServers"].as_object().unwrap();
        servers.keys().cloned().collect()
    };
    assert_eq!(names(), ["mine"], "没同意不写");
    assert_eq!(bench.carry("agy").unwrap().command, "agy");
    assert_eq!(bench.hub.carried_in("t1").unwrap().refused.len(), 1);

    let agree = |on: bool| {
        let ask = json!({ "program": "agy", "on": on });
        bench.hub.request(m::AGREE, ask, From::default()).unwrap()
    };
    agree(true);
    assert_eq!(names(), ["mine", "a"]);
    assert_eq!(
        bench
            .hub
            .board()
            .own
            .iter()
            .filter(|own| own.program == "agy")
            .count(),
        1
    );
    bench.carry("agy").unwrap();
    assert_eq!(bench.hub.carried_in("t1").unwrap().servers.len(), 1);
    let off = json!({ "id": "a", "program": "agy", "on": false });
    bench.hub.request(m::SWITCH, off, From::default()).unwrap();
    assert_eq!(names(), ["mine"]);
    let on = json!({ "id": "a", "program": "agy", "on": true });
    bench.hub.request(m::SWITCH, on, From::default()).unwrap();
    agree(false);
    assert_eq!(names(), ["mine"]);
}

/// 各程序自己配的里叫 `name` 的，照看到的样子交回去。
fn pick(bench: &Bench, name: &str, stay: Option<bool>) -> api::Pick {
    let board = bench.hub.board();
    let own = board.own.iter().find(|own| own.name == name).unwrap();
    api::Pick {
        program: own.program.clone(),
        name: own.name.clone(),
        path: own.path.clone(),
        digest: own.digest.clone(),
        stay,
    }
}

fn adopt(bench: &Bench, items: &[api::Pick]) -> Vec<api::Took> {
    let items = items.to_vec();
    bench.hub.adopt(&api::Adopt { items }).unwrap()
}

#[test]
fn 接管_移过来的从原来的配置里删掉_有备份() {
    let bench = Bench::new();
    let file = bench.home.join(".claude.json");
    let own = json!({ "z": 1, "mcpServers": {
        "a": { "type": "http", "url": "https://a/mcp", "headers": { "Authorization": "Bearer k9" } },
        "b": { "command": "npx", "args": ["-y", "b"] },
    }});
    std::fs::write(&file, own.to_string()).unwrap();
    let board = bench.hub.board();
    assert!(
        !serde_json::to_string(&board).unwrap().contains("k9"),
        "密钥不给各端"
    );
    let (a, b) = (pick(&bench, "a", None), pick(&bench, "b", None));
    let done = adopt(&bench, std::slice::from_ref(&a));
    assert!(done[0].added && done[0].why.is_empty(), "{done:?}");
    assert!(Path::new(&done[0].backup).is_file());
    let left = read(&file.to_string_lossy());
    assert!(left["mcpServers"].get("a").is_none() && left["z"] == 1);
    let ready = bench.hub.all().remove(0);
    assert_eq!(
        bench.hub.resolve(&ready, None).unwrap().env["Authorization"],
        "Bearer k9"
    );
    // 看过以后变了的说原因，不动
    assert!(!adopt(&bench, &[a])[0].added);
    // 从配置里去掉，不进清单
    let items = vec![b];
    let done = bench.hub.drop_own(&api::Adopt { items });
    assert!(done[0].why.is_empty() && Path::new(&done[0].backup).is_file());
    assert!(
        read(&file.to_string_lossy())["mcpServers"]
            .get("b")
            .is_none()
    );
    assert_eq!(bench.hub.board().servers.len(), 1);
}

#[test]
fn 接管_本机软件维护的留在原处_它改了跟着变_别家也用得上() {
    let bench = Bench::new();
    let file = bench.home.join(".claude.json");
    let write = |port: u16| {
        let own = json!({ "mcpServers": {
            "tool": { "type": "http", "url": format!("http://127.0.0.1:{port}/mcp"),
                      "headers": { "Authorization": "Bearer k9" } },
        }});
        std::fs::write(&file, own.to_string()).unwrap();
    };
    write(5101);
    let done = adopt(&bench, &[pick(&bench, "tool", None)]);
    assert!(done[0].added && done[0].backup.is_empty(), "{done:?}");
    assert!(
        read(&file.to_string_lossy())["mcpServers"]
            .get("tool")
            .is_some(),
        "原来的配置不动"
    );
    let row = bench.row("tool");
    assert!(row.stay.is_some() && row.missing.is_empty());
    assert!(
        bench.hub.board().own.iter().all(|own| own.kept),
        "不再列一遍"
    );
    assert!(
        !serde_json::to_string(&row).unwrap().contains("k9"),
        "密钥不给各端"
    );
    // 换了端口：照新的来，密钥也从那里读
    write(5202);
    let ready = bench.hub.all().remove(0);
    assert!(ready.server.at().contains("5202"));
    assert_eq!(
        bench.hub.resolve(&ready, None).unwrap().env["Authorization"],
        "Bearer k9"
    );
    // 能按程序停用，不能改内容
    let off = json!({ "id": "tool", "program": "codex", "on": false });
    bench
        .hub
        .request(api::method::SWITCH, off, From::default())
        .unwrap();
    assert!(bench.row("tool").server.off.contains("codex"));
    assert!(bench.put(url("tool"), &[]).is_err());
    // 原来的配置里没有了：说一声，不给各家
    std::fs::write(&file, "{}").unwrap();
    assert!(bench.row("tool").stay.is_some_and(|at| at.gone));
    bench.hub.remove("tool").unwrap();
    assert!(bench.hub.board().servers.is_empty());
}

#[test]
fn 移走以后又写回去的_再移除_或者改为留在原处() {
    let bench = Bench::new();
    let file = bench.home.join(".claude.json");
    let own = json!({ "mcpServers": { "b": { "command": "npx", "args": ["-y", "b"] } } });
    let write = || std::fs::write(&file, own.to_string()).unwrap();
    write();
    adopt(&bench, &[pick(&bench, "b", Some(false))]);
    assert!(bench.row("b").back.is_empty());
    write();
    assert!(!bench.row("b").back.is_empty());
    let mend = |stay| api::Mend {
        id: "b".into(),
        stay,
    };
    bench.hub.mend(&mend(false)).unwrap();
    assert!(bench.row("b").back.is_empty());
    assert!(bench.hub.mend(&mend(false)).is_err(), "已经去掉了");
    write();
    bench.hub.mend(&mend(true)).unwrap();
    let row = bench.row("b");
    assert!(row.stay.is_some() && row.back.is_empty());
    assert_eq!(bench.hub.board().servers.len(), 1);
}

#[test]
fn 同步_一条一行_只在本机的范围不往外说_密钥认着地方() {
    use crate::replica::homes::{Held, Swap};
    use fr_core::ledger::{self, Ledger, Step};
    let (one, two) = (Bench::new(), Bench::new());
    let mut server = url("docs");
    server.vars = vec![token()];
    server.off.insert("pi".into());
    let remote = fr_core::project::remote_id("example.com/me/app");
    // 没有远端的一个：只在这台主机上
    std::fs::create_dir_all(one.home.join("w/.git")).unwrap();
    let own = one
        .hub
        .projects
        .of(&one.home.join("w").to_string_lossy())
        .unwrap()
        .id;
    server.only = Some(vec![remote.clone(), own.clone()]);
    one.put(server, &[("Authorization", "k1")]).unwrap();
    let mut local = url("local");
    local.only = Some(vec![own]);
    one.put(local, &[]).unwrap();
    let asked = Save {
        server: url("asked"),
        secrets: BTreeMap::new(),
    };
    (one.hub.save(asked, Some(Asked::default()))).unwrap();

    let read = |bench: &Bench| bench.hub.read_sync(&Ledger::default(), false).unwrap();
    let home = read(&one);
    let keys: Vec<&str> = home.items.iter().map(|item| item.key.as_str()).collect();
    assert_eq!(keys, ["mcp:docs", "mcp:local"], "还没允许的不同步");
    assert_eq!(home.aside.apart.iter().collect::<Vec<_>>(), ["mcp:local"]);
    let fields = home.items[0].fields.clone();
    assert_eq!(fields["only"], json!([remote]));
    assert!(!serde_json::to_string(&fields).unwrap().contains("k1"));

    let step = |from: Option<ledger::Fields>, to: Option<ledger::Fields>| Step {
        key: "mcp:docs".into(),
        from,
        to,
        into: None,
    };
    let put = |step: &Step| {
        two.hub.put_sync(&Swap {
            step,
            secrets: &home.secrets,
            folded: &|_| None,
        })
    };
    let done = put(&step(None, Some(fields.clone())));
    assert!(matches!(&done, Ok(Some(now)) if *now == fields));
    assert!(two.row("docs").missing.is_empty());
    let ready = two.hub.all().remove(0);
    assert_eq!(
        two.hub.resolve(&ready, None).unwrap().env["Authorization"],
        "Bearer k1"
    );
    // 又变了的不盖
    assert!(matches!(
        put(&step(None, Some(fields.clone()))),
        Err(Held::Moved)
    ));
    // 换了地方，密钥跟不过去
    let mut moved = fields.clone();
    moved.insert(
        "run".into(),
        json!({ "url": { "url": "https://x.example.com/mcp" } }),
    );
    let done = put(&step(Some(fields.clone()), Some(moved.clone())));
    let Ok(Some(now)) = done else { panic!() };
    assert_eq!(two.row("docs").missing, ["Authorization"]);
    assert!(matches!(put(&step(Some(now), None)), Ok(None)));
    assert!(two.hub.board().servers.is_empty() && two.hub.values().is_empty());
}

#[test]
fn 同意写入配置的程序_在一台上同意_各台都算() {
    use crate::replica::homes::{Held, Swap};
    use fr_core::ledger::{Fields, Ledger, Step};
    let (one, two) = (Bench::new(), Bench::new());
    let agree = |bench: &Bench, on: bool| {
        let ask = json!({ "program": "agy", "on": on });
        bench.hub.request(m::AGREE, ask, From::default()).unwrap();
    };
    let read = |bench: &Bench| -> Option<Fields> {
        let home = bench.hub.read_sync(&Ledger::default(), false).unwrap();
        let mut items = home.items.into_iter();
        items
            .find(|item| item.key == "mcs:all")
            .map(|item| item.fields)
    };
    let put = |from: Option<Fields>, to: Option<Fields>| {
        let step = Step {
            key: "mcs:all".into(),
            from,
            to,
            into: None,
        };
        two.hub.put_agreed(&Swap {
            step: &step,
            secrets: &BTreeMap::new(),
            folded: &|_| None,
        })
    };
    assert_eq!(read(&one), None, "没同意过的不记");
    agree(&one, true);
    let said = read(&one);
    assert_eq!(json!(said), json!({ "agy": true }));
    assert!(matches!(put(None, said.clone()), Ok(now) if now == said));
    assert_eq!(read(&two), said);
    // 又变了的不盖；收回同意也跟着
    assert!(matches!(put(None, None), Err(Held::Moved)));
    assert!(matches!(put(said, None), Ok(None)));
    assert_eq!(read(&two), None);
}

#[test]
fn 目录里有了新版_看过再换_密钥接着用() {
    use fr_core::mcp::{Origin, Renew};
    use fr_core::mcp_market::{Listed, stamp};
    let listed = |version: &str| -> Vec<Listed> {
        let found = json!({ "server": {
            "name": "io.github.me/pg", "version": version, "packages": [{
                "registryType": "npm", "identifier": "@me/pg", "version": version,
                "transport": { "type": "stdio" },
                "environmentVariables": [{ "name": "PG_KEY", "isRequired": true, "isSecret": true }],
            }],
        } });
        let mut found = fr_core::mcp_market::read_latest(found.to_string().as_bytes()).unwrap();
        stamp(&mut found, "https://registry.test");
        found
    };
    let bench = Bench::new();
    let server = listed("0.1.0").remove(0).entry.unwrap().server;
    bench.put(server, &[("PG_KEY", "k1")]).unwrap();
    let id = bench.hub.board().servers[0].server.id.clone();
    assert_eq!(bench.row(&id).fresh, None, "还没问过");
    let learn = |version: &str| {
        let place = (
            "https://registry.test".to_string(),
            "io.github.me/pg".to_string(),
        );
        bench.hub.learn([(place, listed(version))].into());
    };
    learn("0.1.0");
    assert_eq!(bench.row(&id).fresh, None, "就是这一版");
    learn("0.2.0");
    let fresh = bench.row(&id).fresh.unwrap();
    assert_eq!(
        (&*fresh.version, &*fresh.at),
        ("0.2.0", "npx -y @me/pg@0.2.0")
    );

    // 看的时候是 0.2.0，又出了 0.3.0：不换
    let ask = Renew {
        id: id.clone(),
        version: fresh.version,
    };
    learn("0.3.0");
    let stale = bench.hub.renew(&ask).unwrap_err();
    assert_eq!(ApiError::from_anyhow(&stale).code, ErrorCode::Conflict);
    let ask = Renew {
        version: "0.3.0".into(),
        ..ask
    };
    bench.hub.renew(&ask).unwrap();
    let row = bench.row(&id);
    let from: Origin = row.server.from.clone().unwrap();
    assert_eq!((&*from.version, row.fresh), ("0.3.0", None));
    assert!(row.missing.is_empty(), "密钥接着用");
    let ready = bench.hub.all().remove(0);
    let opened = bench.hub.resolve(&ready, None).unwrap();
    assert_eq!(opened.env["PG_KEY"], "k1");
    let Kind::Cmd { args, .. } = &opened.kind else {
        panic!("{opened:?}");
    };
    assert_eq!(args.last().unwrap(), "@me/pg@0.3.0");
    assert!(bench.hub.renew(&ask).is_err(), "已经是这一版");
}
