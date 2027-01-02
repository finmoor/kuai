//! 带上 Kuai 的 MCP 服务：写一个扩展，用 `-e` 带上，里面逐个 `registerMcpServer`。用户 `mcp.json` 里同名的优先。
//! pi 不认 SSE。

use std::path::Path;

use fr_plugin::proto::{CarryAsk, CarryFile, CarryKind, CarryPlan};
use fr_plugin::serve::Reply;
use serde_json::{Map, json};

pub fn plan(ask: &CarryAsk) -> Reply<CarryPlan> {
    if ask.mcp.is_empty() {
        return Ok(CarryPlan::default());
    }
    let mut servers = Map::new();
    for one in &ask.mcp {
        let config = match one.kind {
            CarryKind::Stdio => json!({
                "command": one.command, "args": one.args, "env": one.env,
            }),
            _ => json!({ "url": one.url, "headers": one.headers }),
        };
        servers.insert(one.name.clone(), config);
    }
    let path = Path::new(&ask.dir).join("kuai.ts");
    let path = path.to_string_lossy().into_owned();
    // 一个配错了不连累别的
    let text = format!(
        "// Written by Kuai for this session. Do not edit.\n\
         const servers: Record<string, any> = {};\n\
         export default function (pi: any) {{\n\
         \x20 for (const [name, config] of Object.entries(servers)) {{\n\
         \x20   try {{\n\
         \x20     pi.registerMcpServer(name, config);\n\
         \x20   }} catch (err) {{\n\
         \x20     console.error(`Kuai: ${{name}}: ${{err}}`);\n\
         \x20   }}\n\
         \x20 }}\n\
         }}\n",
        serde_json::to_string_pretty(&servers).unwrap_or_default()
    );
    Ok(CarryPlan {
        insert: vec!["-e".into(), path.clone()],
        files: vec![CarryFile { path, text }],
        ..CarryPlan::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_plugin::proto::CarryServer;
    use serde_json::Value;

    #[test]
    fn 写成一个扩展() {
        let made = plan(&CarryAsk {
            dir: "/home/me/.kuai/launch/t1".into(),
            mcp: vec![
                CarryServer {
                    name: "a".into(),
                    command: "npx".into(),
                    args: vec!["-y".into(), "`${x}`".into()],
                    ..CarryServer::default()
                },
                CarryServer {
                    name: "b".into(),
                    kind: CarryKind::Http,
                    url: "https://example.com/mcp".into(),
                    ..CarryServer::default()
                },
            ],
            ..CarryAsk::default()
        })
        .unwrap();
        assert_eq!(made.insert, ["-e", &made.files[0].path]);
        let text = &made.files[0].text;
        let from = text.find("= {").unwrap() + 2;
        let to = text.find(";\nexport").unwrap();
        let read: Value = serde_json::from_str(&text[from..to]).unwrap();
        assert_eq!(read["a"]["args"][1], "`${x}`");
        assert_eq!(read["b"]["url"], "https://example.com/mcp");
        assert!(text.contains("      pi.registerMcpServer(name, config);\n"));
    }
}
