//! 在存着的全部对话里搜字（`sessions.search`）：直接读它的库（[`fr_plugin::sqlite`]），不起服务。
//!
//! 主会话照最近更新的先后往前看。一个会话的消息在 `session_message`（照 `seq`）：`user` 的话在 `text`，
//! `assistant` 的内容在 `content`，或者拆开放在 `session_part`（照 `ordinal`）。工具的输出占了库的绝大部分，
//! 只看是哪一种，不读内容。2.5.1 上核对过。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use fr_core::talk_search::{Hit, Role};
use fr_plugin::proto::{Ctx, Matched, Origin, Ref, SearchAsk, Searched};
use fr_plugin::rpc::RpcError;
use fr_plugin::search::{Needle, first, newest_first, real};
use fr_plugin::serve::Reply;
use fr_plugin::sqlite::{Broken, Db, Read, Table, Value};
use serde_json::Value as Json;

struct Store {
    path: PathBuf,
    /// 记在引用里的：是哪一套目录
    told: Json,
    db: Db,
    sessions: Table,
    messages: Table,
    parts: Table,
}

/// 一个主会话：在第几个库、哪一行。
struct Talk {
    store: usize,
    row: i64,
    updated: u64,
}

/// 库在哪：`OPENCODE_DB`（不是绝对路径的，在数据目录里），没有就是数据目录下的 `opencode.db`。
fn file(ctx: &Ctx) -> PathBuf {
    let set = |name: &str| {
        (ctx.env.get(name).cloned())
            .or_else(|| std::env::var(name).ok())
            .filter(|value| !value.is_empty())
    };
    let home = match ctx.home.is_empty() {
        true => fr_core::dir::home(),
        false => ctx.home.clone(),
    };
    let data = (set("XDG_DATA_HOME").map(PathBuf::from))
        .unwrap_or_else(|| Path::new(&home).join(".local").join("share"));
    (data.join("opencode")).join(set("OPENCODE_DB").unwrap_or_else(|| "opencode.db".into()))
}

pub fn search(ask: &SearchAsk) -> Reply<Searched> {
    let Some(needle) = Needle::new(&ask.query) else {
        return Ok(Searched::default());
    };
    let mut seen = HashSet::new();
    let (mut stores, mut list) = (Vec::new(), Vec::new());
    for ctx in &ask.ctxs {
        let path = file(ctx);
        // 没用过的没有库
        if !path.is_file() || !seen.insert(real(&path)) {
            continue;
        }
        let told = crate::service::told(ctx);
        let opened =
            (Store::open(&path, &told)).and_then(|store| Ok((store.talks(stores.len())?, store)));
        let (talks, store) = opened.map_err(|Broken| {
            RpcError::other("读不了这一版 OpenCode 的库")
                .en("Cannot read the database of this version of OpenCode")
        })?;
        list.extend(talks);
        stores.push(store);
    }
    list.sort_by_key(|talk| std::cmp::Reverse((talk.updated, talk.store, talk.row)));
    let (sessions, until) = newest_first(
        &list,
        |talk| talk.updated,
        ask,
        || (),
        |(), talk| {
            let store = &stores[talk.store];
            // 读到一半库变了：重开再读一次
            (store.look(&needle, talk))
                .or_else(|Broken| Store::open(&store.path, &store.told)?.look(&needle, talk))
                .unwrap_or(None)
        },
    );
    Ok(Searched { sessions, until })
}

impl Store {
    fn open(path: &Path, told: &Json) -> Read<Store> {
        let db = Db::open(path)?;
        let table = |name: &str| db.table(name)?.ok_or(Broken);
        Ok(Store {
            path: path.to_path_buf(),
            told: told.clone(),
            sessions: table("session_v2")?,
            messages: table("session_message")?,
            parts: table("session_part")?,
            db,
        })
    }

    /// 全部主会话。子任务的有上级。
    fn talks(&self, store: usize) -> Read<Vec<Talk>> {
        let index = self.sessions.index(&["parent_id", "time_updated"])?;
        let keys = self.db.keys(index, &[Value::Null])?;
        let talk = |key: &Vec<Value>| {
            Some(Talk {
                store,
                updated: u64::try_from(key[1].int()?).ok()?,
                row: key.last()?.int()?,
            })
        };
        Ok(keys.iter().filter_map(talk).collect())
    }

    fn look(&self, needle: &Needle, talk: &Talk) -> Read<Option<Matched>> {
        let db = &self.db;
        let Some(mut session) = db.row(&self.sessions, talk.row)? else {
            return Ok(None);
        };
        let id = session.get(db, self.sessions.column("id")?)?;
        let (kind, data) = (self.messages.column("type")?, self.messages.column("data")?);
        let mut parts: Option<HashMap<Vec<u8>, Vec<i64>>> = None;
        let mut found: Vec<Hit> = Vec::new();
        let mut title = None;
        let index = self.messages.index(&["session_id", "seq"])?;
        for key in db.keys(index, std::slice::from_ref(&id))? {
            let row = key.last().and_then(Value::int).ok_or(Broken)?;
            let Some(mut row) = db.row(&self.messages, row)? else {
                continue;
            };
            let kind = row.get(db, kind)?;
            let user = kind.text() == "user";
            if !user && kind.text() != "assistant" {
                continue;
            }
            let message = row.get(db, self.messages.column("id")?)?;
            let Value::Text(raw) = row.get(db, data)? else {
                continue;
            };
            // 头一句话留着当标题；回答的内容可能不在这里
            let split = !user && !raw.windows(8).any(|part| part == b"\"text\":\"");
            if !(needle.maybe(&raw) || split || (user && title.is_none())) {
                continue;
            }
            let value: Json = serde_json::from_slice(&raw).unwrap_or_default();
            if user {
                let text = value["text"].as_str().unwrap_or_default();
                title.get_or_insert_with(|| text.lines().next().unwrap_or_default().to_string());
                found.extend(needle.hit(message.text(), Role::User, text));
                continue;
            }
            let said = |nth: usize, part: &Json| {
                let text = (part["text"].as_str()).filter(|text| !text.trim().is_empty())?;
                needle.hit(&format!("{}:{nth}", message.text()), Role::Assistant, text)
            };
            let inside = value["content"]
                .as_array()
                .filter(|parts| !parts.is_empty());
            if let Some(parts) = inside {
                let texts = (parts.iter().enumerate()).filter(|(_, part)| part["type"] == "text");
                found.extend(texts.filter_map(|(nth, part)| said(nth, part)));
                continue;
            }
            let parts = match &mut parts {
                Some(parts) => parts,
                None => parts.insert(self.parts_of(&id)?),
            };
            let rows = (parts.get(message.text().as_bytes())).map_or(&[][..], |rows| rows);
            for (nth, row) in rows.iter().enumerate() {
                let Some(mut row) = db.row(&self.parts, *row)? else {
                    continue;
                };
                if row.get(db, self.parts.column("type")?)?.text() != "text" {
                    continue;
                }
                if let Value::Text(raw) = row.get(db, self.parts.column("data")?)?
                    && needle.maybe(&raw)
                {
                    let part: Json = serde_json::from_slice(&raw).unwrap_or_default();
                    found.extend(said(nth, &part));
                }
            }
        }
        if found.is_empty() {
            return Ok(None);
        }
        let mut text = |name: &str| -> Read<String> {
            let value = session.get(db, self.sessions.column(name)?)?;
            Ok(value.text().to_string())
        };
        let named = text("title")?;
        let (hits, more) = first(found.into_iter());
        Ok(Some(Matched {
            reference: Ref {
                program: crate::PROGRAM.into(),
                conversation: id.text().to_string(),
                origin: Origin {
                    cwd: text("directory")?,
                    ..Origin::default()
                },
                records: self.told.clone(),
            },
            title: match named.trim().is_empty() {
                true => title.unwrap_or_default(),
                false => named,
            },
            updated: talk.updated,
            hits,
            more,
        }))
    }

    /// 这个会话的回答拆开放的各段：消息的号 → 各段在哪一行，照先后。
    fn parts_of(&self, session: &Value) -> Read<HashMap<Vec<u8>, Vec<i64>>> {
        let index = (self.parts).index(&["session_id", "message_id", "ordinal"])?;
        let mut parts: HashMap<Vec<u8>, Vec<i64>> = HashMap::new();
        for key in self.db.keys(index, std::slice::from_ref(session))? {
            if let (Value::Text(message), Some(row)) = (&key[1], key.last().and_then(Value::int)) {
                parts.entry(message.clone()).or_default().push(row);
            }
        }
        Ok(parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 用 Python 自带的 sqlite3 建一个库。
    fn python(dir: &Path, code: &str) {
        let script = dir.join("make.py");
        std::fs::write(&script, code).unwrap();
        let bin = if cfg!(windows) { "python" } else { "python3" };
        let mut command = std::process::Command::new(bin);
        command.arg("-I").arg(&script).current_dir(dir);
        let out = command.output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("agent-opencode-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// 建库的几句：列只留用得上的，写法照 2.5.1。
    const MAKE: &str = r#"
import json, os, sqlite3
os.makedirs("opencode", exist_ok=True)
db = sqlite3.connect("opencode/opencode.db")
db.execute("pragma journal_mode = wal")
db.executescript("""
create table session_v2 (id text primary key, parent_id text, directory text not null, title text, time_updated integer not null);
create index a on session_v2 (parent_id, time_updated);
create table session_message (id text primary key, session_id text not null, type text not null, seq integer not null, data text not null);
create unique index b on session_message (session_id, seq);
create table session_part (message_id text not null, session_id text not null, ordinal integer not null, type text not null, data text not null);
create index c on session_part (session_id, message_id, ordinal);
""")
def session(id, parent, title, at): db.execute("insert into session_v2 values (?, ?, '/work/repo', ?, ?)", (id, parent, title, at))
def message(id, session, kind, seq, data): db.execute("insert into session_message values (?, ?, ?, ?, ?)", (id, session, kind, seq, json.dumps(data)))
def part(message, session, nth, kind, data): db.execute("insert into session_part values (?, ?, ?, ?, ?)", (message, session, nth, kind, json.dumps(data, ensure_ascii=False)))
session("ses_a", None, "修登录", 1000)
message("msg_1", "ses_a", "user", 1, {"text": "失败要重试"})
message("msg_2", "ses_a", "assistant", 2, {"content": []})
part("msg_2", "ses_a", 0, "reasoning", {"text": "重试怎么写"})
part("msg_2", "ses_a", 1, "tool", {"state": {"content": "重试" * 5000}})
part("msg_2", "ses_a", 2, "text", {"text": "加了重试"})
message("msg_3", "ses_a", "assistant", 3, {"content": [{"type": "reasoning", "text": "重试"}, {"type": "text", "text": "重试写在里面的"}]})
session("ses_b", None, "", 2000)
message("msg_4", "ses_b", "user", 1, {"text": "看看重试\n第二行"})
session("ses_c", "ses_a", "子任务", 3000)
message("msg_5", "ses_c", "user", 1, {"text": "重试"})
session("ses_d", None, "只有工具里有", 4000)
message("msg_6", "ses_d", "assistant", 1, {"content": []})
part("msg_6", "ses_d", 0, "tool", {"state": {"content": "重试"}})
db.commit()
os._exit(0)
"#;

    #[test]
    fn 只算说的话和回答_子任务不列() {
        let dir = temp("search");
        python(&dir, MAKE);
        let ctx = Ctx {
            env: [("XDG_DATA_HOME".to_string(), dir.to_string_lossy().into())].into(),
            ..Ctx::default()
        };
        let mut ask = SearchAsk {
            ctxs: vec![ctx.clone(), ctx],
            query: "重试".into(),
            limit: 10,
            ms: 60_000,
            ..SearchAsk::default()
        };
        let found = search(&ask).unwrap();
        let of = |talk: &Matched| {
            let id = talk.reference.conversation.clone();
            (id, talk.title.clone(), talk.updated)
        };
        assert_eq!(found.until, None);
        assert_eq!(
            found.sessions.iter().map(of).collect::<Vec<_>>(),
            [
                ("ses_b".into(), "看看重试".into(), 2000),
                ("ses_a".into(), "修登录".into(), 1000)
            ]
        );
        assert_eq!(found.sessions[1].reference.origin.cwd, "/work/repo");
        let hits: Vec<_> = (found.sessions[1].hits.iter())
            .map(|hit| (&*hit.item, hit.role, &*hit.text))
            .collect();
        // 条目的编号和读对话时的一样
        assert_eq!(
            hits,
            [
                ("msg_1", Role::User, "失败要重试"),
                ("msg_2:2", Role::Assistant, "加了重试"),
                ("msg_3:1", Role::Assistant, "重试写在里面的")
            ]
        );
        // 没用过的没有库；不认得的报错
        ask.ctxs[0]
            .env
            .insert("OPENCODE_DB".into(), "none.db".into());
        ask.ctxs.truncate(1);
        assert_eq!(search(&ask).unwrap(), Searched::default());
        std::fs::write(dir.join("opencode").join("none.db"), "x").unwrap();
        assert!(search(&ask).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
