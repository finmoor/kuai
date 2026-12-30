//! 带上 Kuai 的 MCP 服务：写成一份 `$CODEX_HOME/kuai-<会话>.config.toml`，用 `-p kuai-<会话>` 指过去，用户的
//! `config.toml` 照常在下面一层。0.134 起 `-p` 指的是单独的文件；一次只认一个，用户自己写了的合进来。

use std::path::Path;

use fr_plugin::proto::{CarryAsk, CarryFile, CarryKind, CarryPlan, CarryServer, Refused};
use fr_plugin::serve::Reply;
use serde_json::Value;

/// 等命令型的服务起来最多几秒：默认的 10 秒不够 `npx` 头一次下载
const STARTUP_SECS: u32 = 60;

pub fn plan(ask: &CarryAsk) -> Reply<CarryPlan> {
    let dir = crate::config::dir(&ask.ctx);
    let (drop, theirs) = profile(&ask.ctx.argv);
    let mut text = String::new();
    if let Some(name) = &theirs {
        match std::fs::read_to_string(dir.join(format!("{name}.config.toml"))) {
            Ok(read) => text = read,
            // 让 Codex 自己说没有这份
            Err(_) => return Ok(refuse(ask, name)),
        }
    }
    let had: toml::Table = match text.parse() {
        Ok(had) => had,
        Err(_) => return Ok(refuse(ask, theirs.as_deref().unwrap_or_default())),
    };
    let own = |name: &str| {
        had.get("mcp_servers")
            .is_some_and(|all| all.get(name).is_some())
    };
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    for server in ask.mcp.iter().filter(|one| !own(&one.name)) {
        text.push_str(&table(server));
    }
    // 用户的写成了一行（`mcp_servers = {…}`）时接不上
    if text.parse::<toml::Table>().is_err() {
        return Ok(refuse(ask, theirs.as_deref().unwrap_or_default()));
    }
    let name = format!("kuai-{}", tail(&ask.dir));
    Ok(CarryPlan {
        insert: vec!["-p".into(), name.clone()],
        drop,
        files: vec![CarryFile {
            path: (dir.join(format!("{name}.config.toml")))
                .to_string_lossy()
                .into_owned(),
            text,
        }],
        ..CarryPlan::default()
    })
}

fn refuse(ask: &CarryAsk, profile: &str) -> CarryPlan {
    let why = format!("无法读取 Codex 的配置 {profile}.config.toml");
    let why_en = format!("Cannot read the Codex profile {profile}.config.toml");
    CarryPlan {
        refused: (ask.mcp.iter())
            .map(|one| Refused::new(&one.name, why.clone(), why_en.clone()))
            .collect(),
        ..CarryPlan::default()
    }
}

/// 启动目录的最后一段：每次启动各不一样。
fn tail(dir: &str) -> String {
    let name = Path::new(dir).file_name().unwrap_or_default();
    (name.to_string_lossy().chars())
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect()
}

/// 命令里写的 `-p`、`--profile`：占了哪几个词，指的是哪份。
fn profile(argv: &[String]) -> (Vec<usize>, Option<String>) {
    let end = argv
        .iter()
        .position(|arg| arg == "--")
        .unwrap_or(argv.len());
    let mut at = 1;
    while at < end {
        let arg = &*argv[at];
        if matches!(arg, "-p" | "--profile") && at + 1 < end {
            return (vec![at, at + 1], Some(argv[at + 1].clone()));
        }
        let joined = arg.strip_prefix("--profile=").or_else(|| {
            let rest = arg.strip_prefix("-p")?;
            (!rest.is_empty()).then(|| rest.trim_start_matches('='))
        });
        if let Some(name) = joined {
            return (vec![at], Some(name.to_string()));
        }
        at += 1;
    }
    (Vec::new(), None)
}

/// TOML 的双引号字符串和 JSON 的写法一样，只多一个 DEL 要转义。
fn quoted(text: &str) -> String {
    Value::from(text).to_string().replace('\u{7f}', "\\u007f")
}

fn table(server: &CarryServer) -> String {
    let mut out = format!("\n[mcp_servers.{}]\n", quoted(&server.name));
    let pairs = |map: &std::collections::BTreeMap<String, String>| {
        let all: Vec<String> = (map.iter())
            .map(|(name, value)| format!("{} = {}", quoted(name), quoted(value)))
            .collect();
        format!("{{ {} }}", all.join(", "))
    };
    if server.kind == CarryKind::Stdio {
        let args: Vec<String> = server.args.iter().map(|arg| quoted(arg)).collect();
        out.push_str(&format!("command = {}\n", quoted(&server.command)));
        out.push_str(&format!("args = [{}]\n", args.join(", ")));
        out.push_str(&format!("startup_timeout_sec = {STARTUP_SECS}\n"));
        if !server.env.is_empty() {
            out.push_str(&format!("env = {}\n", pairs(&server.env)));
        }
        return out;
    }
    out.push_str(&format!("url = {}\n", quoted(&server.url)));
    if !server.headers.is_empty() {
        out.push_str(&format!("http_headers = {}\n", pairs(&server.headers)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_plugin::proto::Ctx;

    fn ask(home: &Path, argv: &str) -> CarryAsk {
        CarryAsk {
            ctx: Ctx {
                home: home.to_string_lossy().into_owned(),
                argv: argv.split(' ').map(str::to_string).collect(),
                ..Ctx::default()
            },
            dir: "/home/me/.kuai/launch/t12".into(),
            mcp: vec![
                CarryServer {
                    name: "a b".into(),
                    command: "C:\\kuai.exe".into(),
                    args: vec!["mcp".into(), "说\"话".into()],
                    ..CarryServer::default()
                },
                CarryServer {
                    name: "docs".into(),
                    kind: CarryKind::Http,
                    url: "https://example.com/mcp".into(),
                    headers: [("X-A".to_string(), "1".to_string())].into(),
                    ..CarryServer::default()
                },
            ],
            ..CarryAsk::default()
        }
    }

    #[test]
    fn 写成单独一份配置_用户指定的那份合进来() {
        let home = std::env::temp_dir().join(format!("codex-carry-{}", std::process::id()));
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        let made = plan(&ask(&home, "codex resume 0199")).unwrap();
        assert_eq!(made.insert, ["-p", "kuai-t12"]);
        assert!(made.drop.is_empty());
        let file = &made.files[0];
        assert!(file.path.ends_with("kuai-t12.config.toml"));
        let read: toml::Table = file.text.parse().unwrap();
        let servers = &read["mcp_servers"];
        assert_eq!(servers["a b"]["command"].as_str(), Some("C:\\kuai.exe"));
        assert_eq!(servers["a b"]["args"][1].as_str(), Some("说\"话"));
        assert_eq!(servers["docs"]["http_headers"]["X-A"].as_str(), Some("1"));

        let work = home.join(".codex/work.config.toml");
        std::fs::write(
            &work,
            "model = \"x\"\n[mcp_servers.docs]\nurl = \"https://own\"",
        )
        .unwrap();
        for argv in ["codex -p work exec", "codex --profile=work", "codex -pwork"] {
            let made = plan(&ask(&home, argv)).unwrap();
            assert_eq!(made.drop[0], 1, "{argv}");
            let read: toml::Table = made.files[0].text.parse().unwrap();
            assert_eq!(read["model"].as_str(), Some("x"));
            let docs = &read["mcp_servers"]["docs"];
            assert_eq!(
                docs["url"].as_str(),
                Some("https://own"),
                "同名的用它自己的"
            );
        }
        // 没有这一份、写坏了的：照原来的命令起
        std::fs::write(&work, "mcp_servers = { a = { url = \"x\" } }").unwrap();
        for argv in ["codex -p none", "codex -p work"] {
            let made = plan(&ask(&home, argv)).unwrap();
            assert!(made.insert.is_empty() && made.files.is_empty());
            assert_eq!(made.refused.len(), 2);
        }
        // `--` 后面的是提示词
        assert_eq!(plan(&ask(&home, "codex -- -p work")).unwrap().drop.len(), 0);
        let _ = std::fs::remove_dir_all(&home);
    }
}
