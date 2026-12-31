//! 各家程序自己配的 MCP 服务：只读它们的配置文件（[`crate::about::Seat::own`]），另装的插件答 `carry.own`。

use fr_core::mcp::{self as api, Entry};
use fr_plugin::proto::{CarryKind, Ctx};
use serde_json::{Map, Value, json};

use super::Hub;
use crate::about::Seat;
use crate::native::Native;

/// 一个，密钥的值还在里面：不给各端。
#[derive(Debug, Clone, Default)]
pub struct Found {
    pub program: String,
    pub path: String,
    pub entry: Entry,
    pub off: bool,
    pub shared: bool,
}

impl Found {
    pub fn name(&self) -> &str {
        &self.entry.server.name
    }

    /// 导入时认的：连密钥的值一起算，变了就不是看到的那一条。
    pub fn digest(&self) -> String {
        let mut server = self.entry.server.clone();
        for var in &mut server.vars {
            if let Some(value) = self.entry.secrets.get(&var.name) {
                var.value.clone_from(value);
            }
        }
        server.digest()
    }
}

/// 程序 `ctx.program` 在 `ctx.cwd` 里真正生效的。
pub fn scan(native: &Native, ctx: &Ctx) -> Vec<Found> {
    if let Some(list) = native.carry_own(&ctx.program, ctx) {
        return (list.into_iter())
            .filter_map(|one| {
                let server = one.server;
                let mut value = Map::new();
                match server.kind {
                    CarryKind::Stdio => {
                        value.insert("command".into(), server.command.into());
                        value.insert("args".into(), server.args.into());
                        value.insert("env".into(), json!(server.env));
                    }
                    kind => {
                        let sse = kind == CarryKind::Sse;
                        value.insert("type".into(), if sse { "sse" } else { "http" }.into());
                        value.insert("url".into(), server.url.into());
                        value.insert("headers".into(), json!(server.headers));
                    }
                }
                Some(Found {
                    program: ctx.program.clone(),
                    path: one.path,
                    entry: api::json_entry(&server.name, &Value::Object(value))?,
                    off: one.off,
                    shared: one.shared,
                })
            })
            .collect();
    }
    (Seat::of(ctx).own().into_iter())
        .filter_map(|one| {
            Some(Found {
                program: ctx.program.clone(),
                path: crate::dirs::shown(&one.path.to_string_lossy()),
                entry: api::json_entry(&one.name, &one.value)?,
                off: one.off,
                shared: one.shared,
            })
        })
        .collect()
}

/// 用户级的：管理页列的、能导入的。
pub fn everywhere(hub: &Hub, program: &str) -> Vec<Found> {
    let ctx = hub.ctx(program, "", &hub.around.home);
    let mut list = scan(&hub.native, &ctx);
    list.retain(|one| !one.shared);
    list
}

/// 主目录里的写成 `~/…`。
pub fn shown(hub: &Hub, path: &str) -> String {
    let home = crate::dirs::shown(&hub.around.home);
    match path.strip_prefix(&home) {
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string(),
    }
}

pub fn listed(hub: &Hub, program: &str) -> Vec<api::Own> {
    (everywhere(hub, program).into_iter())
        .map(|one| api::Own {
            program: one.program.clone(),
            name: one.name().to_string(),
            digest: one.digest(),
            path: shown(hub, &one.path),
            kind: one.entry.server.kind,
            vars: one.entry.server.vars,
            off: one.off,
            shared: one.shared,
            kept: false,
        })
        .collect()
}
