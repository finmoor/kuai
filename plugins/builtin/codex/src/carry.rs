//! 带上 Kuai 的 MCP 服务：一个服务一个 `-c mcp_servers.<名字>={…}`。
//!
//! 项目的说明：`-c developer_instructions=…`，它每次开、接着对话都带着，压缩以后也在。命令要敲进终端，放不下几行的字，
//! 只写一句「去读这个文件」。用户自己配过的接在前面；那里有换行、引号这些敲不进去的，不动他的，说明就不带了。
//!
//! 不用 `-p <另一份配置>`：Codex 把信任的文件夹、换过的模型这些都存进 `-p` 指的那份，会话一关就跟着没了。

use std::collections::BTreeMap;

use fr_plugin::proto::{CarryAsk, CarryKind, CarryPlan, CarryServer, Refused};
use fr_plugin::serve::Reply;
use serde_json::Value;

/// 等命令型的服务起来最多几秒：默认的 10 秒不够 `npx` 头一次下载
const STARTUP_SECS: u32 = 60;

pub fn plan(ask: &CarryAsk) -> Reply<CarryPlan> {
    let own = profile(&ask.ctx.argv).and_then(|name| {
        let path = crate::config::dir(&ask.ctx).join(format!("{name}.config.toml"));
        std::fs::read_to_string(path)
            .ok()?
            .parse::<toml::Table>()
            .ok()
    });
    let own = |name: &str| (own.as_ref()?.get("mcp_servers")?.get(name)).map(|_| ());
    let mut plan = CarryPlan::default();
    for server in &ask.mcp {
        // 用户选的那份配置里有同名的。清单里同名的 kuaid 看过了，它看不到 `-p` 的
        if own(&server.name).is_some() {
            let why = "使用自身配置中的同名服务";
            let why_en = "Using the server of the same name in its own configuration";
            (plan.refused).push(Refused::new(&server.name, why, why_en));
            continue;
        }
        let set = format!("mcp_servers.{}={}", server.name, table(server));
        plan.insert.extend(["-c".to_string(), set]);
    }
    if let Some(project) = &ask.project {
        match instructions(ask, &project.file) {
            Ok(text) => {
                let set = format!("developer_instructions='{text}'");
                plan.insert.extend(["-c".to_string(), set]);
            }
            Err(why) => plan.project = Some(why),
        }
    }
    Ok(plan)
}

/// 说明里写什么：用户自己的（命令里的、`-p` 那份的、`config.toml` 的），接着去读 `file` 的一句。
fn instructions(ask: &CarryAsk, file: &str) -> Result<String, Refused> {
    const KEY: &str = "developer_instructions";
    let refuse = |why: &str, why_en: &str| Err(Refused::new("project", why, why_en));
    if (ask.ctx.argv.iter()).any(|arg| arg.contains("developer_instructions=")) {
        return refuse(
            "命令已设置 developer_instructions",
            "The command already sets developer_instructions",
        );
    }
    let dir = crate::config::dir(&ask.ctx);
    let named = profile(&ask.ctx.argv).map(|name| format!("{name}.config.toml"));
    let own = (named.into_iter().chain(["config.toml".to_string()])).find_map(|name| {
        let text = std::fs::read_to_string(dir.join(name)).ok()?;
        let read = text.parse::<toml::Table>().ok()?;
        Some(read.get(KEY)?.as_str()?.trim().to_string())
    });
    let own = own.filter(|own| !own.is_empty());
    let said = format!(
        "This session works on a project that spans several folders. Before you read or change any \
         file, read {file} in full: it lists the folders and the rule files to read first for \
         each. After the conversation has been summarized, read it again."
    );
    let text = match own {
        Some(own) => format!("{own} {said}"),
        None => said,
    };
    // 单引号里的，外面还有一层 shell 的双引号
    match text.contains(|c: char| c.is_control() || "'\"`$%!\\".contains(c)) {
        true => refuse(
            "其配置中已有 developer_instructions",
            "Its configuration already has developer_instructions",
        ),
        false => Ok(text),
    }
}

/// 命令里写的 `-p`、`--profile` 指的是哪份。
fn profile(argv: &[String]) -> Option<&str> {
    let args = argv.iter().skip(1).take_while(|arg| *arg != "--");
    let mut args = args.map(String::as_str);
    while let Some(arg) = args.next() {
        if matches!(arg, "-p" | "--profile") {
            return args.next();
        }
        let short = || {
            arg.strip_prefix("-p")
                .map(|rest| rest.trim_start_matches('='))
        };
        if let Some(name) = arg.strip_prefix("--profile=").or_else(short) {
            return Some(name);
        }
    }
    None
}

/// 单引号的放进各家 shell 的双引号里不用再转义；放不下的才写成双引号的（写法和 JSON 一样，只多一个 DEL）。
fn quoted(text: &str) -> String {
    match text.contains(|c: char| c == '\'' || c.is_control()) {
        false => format!("'{text}'"),
        true => Value::from(text).to_string().replace('\u{7f}', "\\u007f"),
    }
}

fn table(server: &CarryServer) -> String {
    let list = |all: &[String]| {
        all.iter()
            .map(|one| quoted(one))
            .collect::<Vec<_>>()
            .join(",")
    };
    let pairs = |map: &BTreeMap<String, String>| {
        let all = map
            .iter()
            .map(|(name, value)| format!("{}={}", quoted(name), quoted(value)));
        all.collect::<Vec<_>>().join(",")
    };
    let mut parts = Vec::new();
    if server.kind == CarryKind::Stdio {
        parts.push(format!("command={}", quoted(&server.command)));
        parts.push(format!("args=[{}]", list(&server.args)));
        if !server.env.is_empty() {
            parts.push(format!("env={{{}}}", pairs(&server.env)));
        }
        parts.push(format!("startup_timeout_sec={STARTUP_SECS}"));
    } else {
        parts.push(format!("url={}", quoted(&server.url)));
        if !server.headers.is_empty() {
            parts.push(format!("http_headers={{{}}}", pairs(&server.headers)));
        }
    }
    format!("{{{}}}", parts.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_plugin::proto::Ctx;

    fn ask(home: &std::path::Path, argv: &str) -> CarryAsk {
        CarryAsk {
            ctx: Ctx {
                home: home.to_string_lossy().into_owned(),
                argv: argv.split(' ').map(str::to_string).collect(),
                ..Ctx::default()
            },
            dir: "/home/me/.kuai/launch/t12".into(),
            mcp: vec![
                CarryServer {
                    name: "local".into(),
                    command: "C:/o'k/kuai.exe".into(),
                    args: vec!["mcp".into(), "说 \"话".into()],
                    env: [("A".to_string(), "b c".to_string())].into(),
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
    fn 一个服务一个参数_用户选的那份里有同名的不带() {
        let home = std::env::temp_dir().join(format!("codex-carry-{}", std::process::id()));
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        let made = plan(&ask(&home, "codex resume 0199")).unwrap();
        assert_eq!(
            (made.insert.len(), &*made.insert[0], &*made.insert[2]),
            (4, "-c", "-c")
        );
        assert!(made.drop.is_empty() && made.files.is_empty());
        let docs = "mcp_servers.docs={url='https://example.com/mcp',http_headers={'X-A'='1'}}";
        assert_eq!(made.insert[3], docs);
        let read: toml::Table = made.insert[1].parse().unwrap();
        let local = &read["mcp_servers"]["local"];
        assert_eq!(local["command"].as_str(), Some("C:/o'k/kuai.exe"));
        assert_eq!(local["args"][1].as_str(), Some("说 \"话"));
        assert_eq!(local["env"]["A"].as_str(), Some("b c"));

        let work = home.join(".codex/work.config.toml");
        std::fs::write(&work, "[mcp_servers.docs]\nurl = \"https://own\"").unwrap();
        for argv in ["codex -p work exec", "codex --profile=work", "codex -pwork"] {
            let made = plan(&ask(&home, argv)).unwrap();
            assert_eq!((made.insert.len(), made.refused.len()), (2, 1), "{argv}");
        }
        // 没有这一份的让 Codex 自己说；`--` 后面的是提示词
        for argv in ["codex -p none", "codex -- -p work"] {
            assert_eq!(plan(&ask(&home, argv)).unwrap().insert.len(), 4, "{argv}");
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn 项目的说明只写去读哪个文件_用户自己的接在前面() {
        let home = std::env::temp_dir().join(format!("codex-project-{}", std::process::id()));
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        let file = "C:/Users/me/.kuai/launch/t1/project.md";
        let made = |argv: &str| {
            let project = fr_plugin::proto::CarryProject {
                file: file.into(),
                note: "两行\n说明".into(),
                ..Default::default()
            };
            let asked = CarryAsk {
                mcp: Vec::new(),
                project: Some(project),
                ..ask(&home, argv)
            };
            plan(&asked).unwrap()
        };
        let read = |plan: &CarryPlan| -> String {
            let table: toml::Table = plan.insert[1].parse().unwrap();
            table["developer_instructions"].as_str().unwrap().into()
        };
        let plain = made("codex resume 0199");
        assert_eq!((&*plain.insert[0], plain.insert.len()), ("-c", 2));
        assert!(read(&plain).contains(&format!("read {file} in full")));
        let config = |name: &str, text: &str| {
            std::fs::write(home.join(".codex").join(name), text).unwrap();
        };
        config(
            "config.toml",
            "developer_instructions = \"Answer in Chinese.\"",
        );
        assert!(read(&made("codex")).starts_with("Answer in Chinese. This session"));
        config("work.config.toml", "developer_instructions = \"a\\nb\"");
        let refused = made("codex -p work");
        assert!(refused.insert.is_empty() && refused.project.is_some());
        assert!(
            made("codex -c developer_instructions='x'")
                .project
                .is_some()
        );
        let _ = std::fs::remove_dir_all(&home);
    }
}
