//! 清单和别的主机同步（[`fr_core::ledger`]，一条一行）：读现在在用的、照账上的换一条。
//!
//! 运行什么、连哪里、密钥是一组，整组取后改的；名称、不带给哪几家、哪些项目各算各的。都带着改它的那台的签名。只在
//! 这台主机上的范围（没有远端的仓库、定时任务）不往外说；AI 加的还没允许的、插件带来的不同步。

use std::collections::BTreeSet;

use fr_core::ledger::{self, Fields, Item, Ledger, Secret};
use fr_core::mcp::{Kind, Server, Var};
use fr_core::protocol::ErrorCode;
use serde_json::json;

use super::{Hub, One, RING, refuse};
use crate::keyring::{Kept as Stored, Kepts};
use crate::replica::homes::{self, Held, Home, Swap};
use crate::sync::LockExt as _;

/// 一个密钥现在怎样。
enum Seen {
    Has(Secret),
    /// 存着的是给别的地方用的：地址改过，不再算数
    Moved,
    /// 找不到，或者凭据管理器读不了
    Lost,
}

/// 哪些项目只在这台主机上。
type Own<'a> = dyn Fn(&str) -> bool + 'a;

/// 能同步出去的范围；都只在这台主机上的是 None。
fn shared_range<'a>(only: &'a [String], own: &Own) -> Option<Vec<&'a String>> {
    let shared: Vec<&String> = only.iter().filter(|id| !own(id)).collect();
    (!shared.is_empty()).then_some(shared)
}

fn fields_of(server: &Server, own: &Own) -> Fields {
    let mut fields = Fields::from([
        ("name".to_string(), json!(server.name)),
        ("run".to_string(), json!(server.kind)),
    ]);
    if !server.vars.is_empty() {
        fields.insert("vars".into(), json!(server.vars));
    }
    if let Some(client) = &server.client {
        fields.insert("client".into(), json!(client));
    }
    if let Some(from) = &server.from {
        fields.insert("from".into(), json!(from));
    }
    if !server.off.is_empty() {
        fields.insert("off".into(), json!(server.off));
    }
    if let Some(only) = &server.only {
        fields.insert("only".into(), json!(shared_range(only, own)));
    }
    fields
}

/// 账上的 → 一条；`now` 是这台现在的，只在这台上的范围照留。
fn server_of(id: &str, fields: &Fields, now: Option<&Server>, own: &Own) -> Option<Server> {
    fn read<T: serde::de::DeserializeOwned>(fields: &Fields, name: &str) -> Option<T> {
        serde_json::from_value(fields.get(name)?.clone()).ok()
    }
    let only = fields.get("only").map(|_| {
        let mut only: Vec<String> = read(fields, "only").unwrap_or_default();
        let here = now.and_then(|now| now.only.as_ref()).into_iter().flatten();
        only.extend(here.filter(|id| own(id)).cloned());
        only
    });
    let kind: Kind = read(fields, "run")?;
    let mut vars: Vec<Var> = read(fields, "vars").unwrap_or_default();
    // 密钥的值只从账上的摘要认
    for var in vars.iter_mut().filter(|var| var.secret) {
        var.value.clear();
    }
    let server = Server {
        id: id.to_string(),
        name: read(fields, "name")?,
        kind,
        vars,
        client: read(fields, "client"),
        off: read(fields, "off").unwrap_or_default(),
        only,
        from: read(fields, "from"),
    };
    server.wrong().is_none().then_some(server)
}

fn agreed_of(kept: &super::Kept) -> Fields {
    let agreed = kept.agreed.iter();
    agreed.map(|one| (one.clone(), json!(true))).collect()
}

impl Hub {
    fn seen(&self, all: &Kepts, server: &Server, var: &str) -> Seen {
        if let Some(value) = self.secret_in(all, server, var) {
            let binding = server.target();
            return Seen::Has(Secret { value, binding });
        }
        let name = format!("{}/{var}", server.id);
        let bound = matches!(all.get(&name), Some(Stored::Bound { .. }));
        match bound || RING.stored(&name).is_ok_and(|found| !found.is_empty()) {
            true => Seen::Moved,
            false => Seen::Lost,
        }
    }

    /// 一条现在是什么样：字段、密钥、有没有丢了的。`used` 是账上记着在用的。
    fn whole(&self, all: &Kepts, server: &Server, used: Option<&Fields>) -> (Fields, Home, bool) {
        let mut fields = fields_of(server, &|id| self.projects.is_own(id));
        let mut home = Home::default();
        let mut lost = false;
        for var in server.secrets() {
            let cell = format!("{}{var}", ledger::HIDDEN);
            match self.seen(all, server, var) {
                Seen::Has(secret) => {
                    fields.insert(cell, secret.digest().into());
                    home.keep(std::iter::once(secret));
                }
                Seen::Moved => {}
                // 账上有的不当成删了
                Seen::Lost => {
                    if let Some(digest) = used.and_then(|used| used.get(&cell)) {
                        fields.insert(cell, digest.clone());
                        lost = true;
                    }
                }
            }
        }
        (fields, home, lost)
    }

    /// 清单变没变：开着的页面据此重读。
    pub fn mark(&self) -> String {
        let fresh = self.latest.mark();
        let mut kept = self.kept.locked();
        let now = kept.get();
        fr_core::mcp::digest_of(&json!([now.servers, now.agreed, fresh]).to_string())
    }

    pub fn read_sync(&self, ledger: &Ledger, others: bool) -> Result<Home, String> {
        let servers = {
            let mut kept = self.kept.locked();
            kept.ready().map_err(|err| format!("{err:#}"))?;
            kept.get().servers.clone()
        };
        let all = self.values();
        let mut home = Home::default();
        home.items.extend(self.read_agreed());
        for One { server, asked } in servers {
            if asked.is_some() {
                continue;
            }
            let key = ledger::key(ledger::MCP, &server.id);
            let (fields, secrets, lost) = self.whole(&all, &server, ledger.used(&key));
            home.secrets.extend(secrets.secrets);
            if lost && others {
                home.aside.lost.insert(key.clone());
            }
            if (server.only.as_ref())
                .is_some_and(|only| shared_range(only, &|id| self.projects.is_own(id)).is_none())
            {
                home.aside.apart.insert(key.clone());
            }
            home.items.push(Item {
                key,
                fields,
                since: None,
            });
        }
        Ok(home)
    }

    /// 同意往里写的几家程序：在一台上同意，各台都算。
    fn read_agreed(&self) -> Option<Item> {
        let fields = agreed_of(self.kept.locked().get());
        (!fields.is_empty()).then(|| Item {
            key: ledger::key(ledger::MCP_SET, "all"),
            fields,
            since: None,
        })
    }

    pub fn put_agreed(&self, swap: &Swap) -> Result<Option<Fields>, Held> {
        let some = |fields: Fields| (!fields.is_empty()).then_some(fields);
        {
            let mut kept = self.kept.locked();
            kept.ready()?;
            if some(agreed_of(kept.get())) != swap.step.from {
                return Err(Held::Moved);
            }
            let to = swap.step.to.iter().flatten();
            let to = to.filter(|(_, on)| **on == json!(true));
            let to: BTreeSet<String> = to.map(|(program, _)| program.clone()).collect();
            kept.change(|kept| kept.agreed = to)?;
        }
        self.write_files();
        Ok(some(agreed_of(self.kept.locked().get())))
    }

    pub fn put_sync(&self, swap: &Swap) -> Result<Option<Fields>, Held> {
        let step = swap.step;
        let id = ledger::id_of(&step.key);
        let find = |hub: &Hub| -> Option<One> {
            let mut kept = hub.kept.locked();
            let servers = &kept.get().servers;
            servers.iter().find(|one| one.server.id == id).cloned()
        };
        self.kept.locked().ready()?;
        let now = find(self);
        // AI 在这台上加了编号一样的，还没人允许
        if now.as_ref().is_some_and(|one| one.asked.is_some()) {
            return Err(Held::Moved);
        }
        let from = (now.as_ref()).map(|one| {
            self.whole(&self.values(), &one.server, step.from.as_ref())
                .0
        });
        if from != step.from {
            return Err(Held::Moved);
        }
        let old = now.map(|one| one.server);
        match &step.to {
            None => {
                self.kept.locked().change(|kept| {
                    kept.servers.retain(|one| one.server.id != id);
                    kept.checked.remove(id);
                })?;
                if let Some(old) = &old {
                    self.drop_secrets(old);
                }
            }
            Some(to) => {
                let server = server_of(id, to, old.as_ref(), &|id| self.projects.is_own(id))
                    .ok_or_else(|| {
                        let bad = fr_core::i18n::tr("内容无法识别");
                        Held::from(refuse(ErrorCode::Failed, bad))
                    })?;
                for (var, secret) in homes::secrets(to, swap.secrets) {
                    // 给别的地方用的不收
                    if secret.binding == server.target() {
                        self.put_secret(&server, &var, &secret.value)?;
                    }
                }
                self.kept.locked().change(|kept| {
                    let made = One {
                        server: server.clone(),
                        asked: None,
                    };
                    match (kept.servers.iter_mut()).find(|one| one.server.id == id) {
                        Some(one) => *one = made,
                        None => kept.servers.push(made),
                    }
                })?;
            }
        }
        self.write_files();
        let back = find(self);
        Ok(back.map(|one| self.whole(&self.values(), &one.server, step.to.as_ref()).0))
    }
}
