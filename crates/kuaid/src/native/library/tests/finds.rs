//! 来源的名单：里面有什么由 Kuai 认，插件、技能、MCP 共用一份。

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;

use super::*;
use fr_core::source::{Add, Ask, Set, What};

fn add(library: &Library, url: &str) -> Result<rules::Source, String> {
    add_as(library, url, "")
}

fn skills_of(library: &Library, url: &str, query: &str) -> Vec<String> {
    let ask = Ask {
        url: url.into(),
        what: What::Skill,
        query: query.into(),
        ..Ask::default()
    };
    let items = library.items(&ask).unwrap();
    assert!(items.servers.is_empty(), "只给要的那一样");
    items.skills.into_iter().map(|one| one.name).collect()
}

fn skill(name: &str, about: &str) -> String {
    format!("---\nname: {name}\ndescription: {about}\n---\n{about}\n")
}

/// 只有技能和服务、没有插件的仓库。
fn kit(dir: PathBuf) -> Hub {
    let hub = Hub::new(dir);
    hub.write("skills/pdf/SKILL.md", &skill("pdf", "Read PDFs"));
    hub.write("skills/pdf/scripts/run.py", "print(1)");
    hub.write("skills/docx/SKILL.md", &skill("docx", "Write documents"));
    hub.write(
        ".mcp.json",
        r#"{"mcpServers":{"docs":{"type":"http","url":"https://mcp.example.com/"}}}"#,
    );
    hub.commit();
    hub
}

#[test]
fn 一个来源_里面有什么由_kuai_认_不进插件库() {
    let three = Three::new("finds");
    let library = three.library();
    let hub = kit(three.dir.0.join("kit"));
    let added = add(&library, &hub.url()).unwrap();
    assert_eq!(
        (added.plugins, added.skills, added.servers),
        (0, 2, 1),
        "{added:?}"
    );
    assert_eq!(skills_of(&library, &hub.url(), ""), ["docx", "pdf"]);
    assert_eq!(skills_of(&library, &hub.url(), "read"), ["pdf"]);
    let ask = Ask {
        url: hub.url(),
        what: What::Mcp,
        ..Ask::default()
    };
    assert_eq!(library.items(&ask).unwrap().servers[0].name, "docs");
    let all = listed(&library, "", false);
    assert!(all.sources.iter().all(|one| one.url != hub.url()));

    // 名单：官方的在前，自己加的在中间，公开目录在最后
    let rows = library.rows(false);
    let kinds: Vec<Kind> = rows.iter().map(|one| one.kind).rev().take(2).collect();
    assert_eq!(kinds, [Kind::Market, Kind::Registry]);
    assert!(rows[0].builtin && rows.iter().any(|one| one.url == hub.url() && !one.builtin));

    // 取一个：只有它自己的文件。文件夹的不用取，当成别处的仓库
    library.remove(&hub.url()).unwrap();
    hold_as(&library, &hub.url(), "").unwrap();
    let beside = three.dir.0.join("beside");
    std::fs::create_dir_all(&beside).unwrap();
    let (staged, found) = (library.take_skill(&hub.url(), "pdf", &beside).unwrap()).unwrap();
    assert_eq!(found.path, "skills/pdf");
    assert_eq!(file(&staged, "scripts/run.py").trim(), "print(1)");
    assert!(!staged.dir().join("skills").exists());
    assert!(library.take_skill(&hub.url(), "none", &beside).is_none());

    // 重启以后还在，不用再读
    drop((library, staged));
    let url = hub.url();
    tree::remove(&hub.0);
    let library = three.library();
    assert_eq!(skills_of(&library, &url, ""), ["docx", "pdf"]);
}

#[test]
fn 公开目录能关不能移除_自己加的能移除不能关() {
    let three = Three::new("open");
    let library = three.library();
    let hub = kit(three.dir.0.join("kit"));
    add(&library, &hub.url()).unwrap();
    let set = |url: &str, off, auto| {
        let url = url.to_string();
        library.set(&Set { url, off, auto })
    };
    assert!(set(rules::SKILLS_SH, Some(true), None).unwrap().off);
    assert!(library.remove(rules::SKILLS_SH).is_err());
    assert!(set(&hub.url(), Some(true), None).is_err());
    assert!(set(rules::REGISTRY, None, Some(true)).is_err());
    assert!(set(&hub.url(), None, Some(true)).unwrap().auto);
    assert_eq!(library.auto().len(), 1);
    assert_eq!(skills_of(&library, rules::SKILLS_SH, "pdf"), [""; 0]);
    assert!(add(&library, rules::REGISTRY).is_err(), "已经有了");
    drop(library);
    let library = three.library();
    let rows = library.rows(false);
    let row = |url: &str| rows.iter().find(|one| one.url == url).unwrap();
    assert!(row(rules::SKILLS_SH).off && !row(rules::REGISTRY).off);
    assert!(row(&hub.url()).auto);
    library.remove(&hub.url()).unwrap();
    assert!(library.rows(false).iter().all(|one| one.url != hub.url()));
    assert!(library.auto().is_empty());
}

#[test]
fn 文件夹也是来源_盘上现在有什么就是什么_不同步() {
    let three = Three::new("folder");
    let library = three.library();
    let dir = three.dir.0.join("mine");
    let write = |name: &str| {
        std::fs::create_dir_all(dir.join(name)).unwrap();
        std::fs::write(dir.join(name).join("SKILL.md"), skill(name, "mine")).unwrap();
    };
    std::fs::create_dir_all(&dir).unwrap();
    let url = source::shown(&dir.to_string_lossy());
    assert!(add(&library, &url).is_err(), "空的不加");
    write("one");
    let added = add(&library, &url).unwrap();
    assert_eq!((added.kind, added.skills), (Kind::Dir, 1));
    assert!(added.alone);
    write("two");
    assert_eq!(skills_of(&library, &url, ""), ["one", "two"]);
    assert!(library.added().unwrap().iter().all(|one| one.url != url));
}

/// 只答 `pages` 里有的，别的 404。`needs`：要带的请求头。
fn serve(pages: Vec<(String, Vec<u8>)>, needs: Option<&'static str>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(&stream);
            let mut first = String::new();
            let _ = reader.read_line(&mut first);
            let mut allowed = needs.is_none();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                allowed |= needs.is_some_and(|needs| line.trim().eq_ignore_ascii_case(needs));
            }
            let path = first.split(' ').nth(1).unwrap_or_default();
            let page = pages.iter().find(|(at, _)| at == path && allowed);
            let (status, body) = match page {
                Some((_, body)) => ("200 OK", body.as_slice()),
                None => ("404 Not Found", &b""[..]),
            };
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let mut out = &stream;
            let _ = out.write_all(head.as_bytes());
            let _ = out.write_all(body);
        }
    });
    url
}

fn digest(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    format!("sha256:{:x}", sha2::Sha256::digest(bytes))
}

#[test]
fn 网站发布的技能_内容和清单的摘要不一样的不要() {
    let good = skill("review", "Review code").into_bytes();
    let index = serde_json::json!({
        "$schema": "https://schemas.agentskills.io/discovery/0.2.0/schema.json",
        "skills": [
            { "name": "review", "type": "skill-md", "description": "Review code",
              "url": "review/SKILL.md", "digest": digest(&good) },
            { "name": "other", "type": "skill-md", "description": "Changed since",
              "url": "review/SKILL.md", "digest": digest(b"else") },
        ],
    });
    let at = "/.well-known/agent-skills";
    let pages = vec![
        (format!("{at}/index.json"), index.to_string().into_bytes()),
        (format!("{at}/review/SKILL.md"), good),
    ];
    let url = serve(pages, Some("x-key: s3"));
    let three = Three::new("site");
    let library = three.library();
    assert!(add(&library, &url).is_err(), "没给请求头的读不到");
    let ask = Add {
        url: url.clone(),
        header: "X-Key".into(),
        ..Add::default()
    };
    let added = library.add(&ask, "s3").unwrap();
    assert_eq!((added.kind, added.skills), (Kind::Site, 2));
    assert!(!format!("{added:?}").contains("s3"), "密钥不给各端");
    let beside = three.dir.0.join("beside");
    std::fs::create_dir_all(&beside).unwrap();
    let (staged, _) = (library.take_skill(&url, "review", &beside).unwrap()).unwrap();
    assert!(file(&staged, "SKILL.md").contains("Review code"));
    assert!((library.take_skill(&url, "other", &beside).unwrap()).is_err());
}

#[test]
fn 照格式写的_mcp_目录_一页一页列() {
    let entry = |name: &str| {
        serde_json::json!({ "server": {
            "name": name, "description": "x", "version": "1.0.0",
            "remotes": [{ "type": "streamable-http", "url": "https://mcp.example.com/a" }],
        }, "_meta": {} })
    };
    let page = |name: &str, next: Option<&str>| {
        let meta = serde_json::json!({ "nextCursor": next, "count": 1 });
        serde_json::json!({ "servers": [entry(name)], "metadata": meta })
            .to_string()
            .into_bytes()
    };
    let base = "http://127.0.0.1:1";
    let path = |next: &str| {
        let urls = fr_core::mcp_market::searches(base, "", next);
        urls[0].strip_prefix(base).unwrap().to_string()
    };
    let pages = vec![
        (path(""), page("com.example/a", Some("c2"))),
        (path("c2"), page("com.example/b", None)),
    ];
    let url = serve(pages, None);
    let three = Three::new("registry");
    let library = three.library();
    let added = add(&library, &url).unwrap();
    assert_eq!(added.kind, Kind::Registry);
    let ask = |next: &str| {
        let ask = Ask {
            url: url.clone(),
            what: What::Mcp,
            next: next.into(),
            ..Ask::default()
        };
        library.items(&ask).unwrap()
    };
    let first = ask("");
    assert_eq!((first.servers.len(), &*first.next), (1, "c2"));
    let second = ask(&first.next);
    assert_eq!(second.servers[0].id, "com.example/b");
    assert!(second.next.is_empty());
}
