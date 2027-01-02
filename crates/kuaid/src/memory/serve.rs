//! `kuai mcp run kuai.memory`：会话里的 AI 读写项目记忆用的 MCP 服务。工具在 [`fr_core::memory::tools`]，做事的是
//! 常驻进程（[`Memory::tool`]），这里只转话。哪个项目、谁写的由凭条决定，不听程序自己说的。

use fr_core::memory::{
    FOUND_MOST, INSTRUCTIONS, Kind, Note, Reader, Told, Tool, WIRE, Wrong, briefing, method, named,
    without_far,
};
use fr_core::memory::{index_line, search, tools};
use serde_json::{Value, json};

use super::{Act, Denied, Memory, now};
use crate::cli::client::Client;

/// 标准输入输出上说 MCP；`ticket` 是凭条。没有凭条的当一个没有工具的服务。
pub fn run(ticket: &str) -> i32 {
    talk(WIRE, INSTRUCTIONS, &tools(), ticket)
}

/// 一个工具由常驻进程做（[`method::TOOL`]）的服务。
pub fn talk(name: &str, instructions: &str, tools: &Value, ticket: &str) -> i32 {
    let mut client: Option<Client> = None;
    for message in crate::mcp::run::heard() {
        let id = &message["id"];
        if id.is_null() || message["method"].is_null() {
            continue;
        }
        let result = match message["method"].as_str().unwrap_or_default() {
            "initialize" => json!({
                "protocolVersion": message["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": name, "version": env!("CARGO_PKG_VERSION") },
                "instructions": instructions,
            }),
            "tools/list" => json!({ "tools": tools }),
            "ping" => json!({}),
            "tools/call" => {
                let told = call(&mut client, ticket, &message["params"]);
                json!({ "content": [{ "type": "text", "text": told.text }], "isError": told.error })
            }
            _ => {
                let error = json!({ "code": -32601, "message": "Method not found" });
                crate::mcp::run::say(&json!({ "jsonrpc": "2.0", "id": id, "error": error }));
                continue;
            }
        };
        crate::mcp::run::say(&json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }
    0
}

/// 问常驻进程；升级、重启过的连不上时重连一次。
fn call(client: &mut Option<Client>, ticket: &str, params: &Value) -> Told {
    let ask = Tool {
        ticket: ticket.to_string(),
        name: params["name"].as_str().unwrap_or_default().to_string(),
        args: params["arguments"].clone(),
    };
    let ask = serde_json::to_value(&ask).unwrap_or_default();
    let mut why = String::new();
    for _ in 0..2 {
        if client.is_none() {
            match Client::nearby() {
                Ok(made) => *client = Some(made),
                Err(err) => {
                    why = format!("{err:#}");
                    continue;
                }
            }
        }
        let Some(open) = client else { continue };
        match open.call_as::<Told>(method::TOOL, ask.clone()) {
            Ok(told) => return told,
            Err(err) => {
                why = format!("{err:#}");
                // 常驻进程回了话的不再问一遍
                if err.downcast_ref::<fr_core::protocol::ApiError>().is_some() {
                    break;
                }
                *client = None;
            }
        }
    }
    Told {
        text: format!("Kuai is unavailable: {why}"),
        error: true,
    }
}

fn told(text: impl Into<String>) -> Told {
    Told {
        text: text.into(),
        error: false,
    }
}

fn wrong(text: impl Into<String>) -> Told {
    Told {
        text: text.into(),
        error: true,
    }
}

impl Memory {
    fn shown(&self, note: &Note) -> String {
        format!("rev: {}\n\n{}", note.rev(), self.told_far(note).write())
    }

    /// 会话里的 `by`（程序的编号）在 `cwd` 里用工具 `name`。
    pub fn tool(&self, by: &str, cwd: &str, name: &str, args: &Value) -> Told {
        let Some(one) = self.serves(by).then(|| self.on(cwd)).flatten() else {
            return wrong("Project memory is turned off for this project.");
        };
        let word = |key: &str| args[key].as_str().unwrap_or_default().trim().to_string();
        let missing = |name: &str| wrong(format!("There is no note named {name}."));
        let whole = self.whole(&one).here();
        match name {
            "memory_index" => {
                let index = whole.index(Reader::Tools).text;
                told(briefing(&index, fr_core::i18n::lang()))
            }
            "memory_search" => {
                let query = word("query");
                let found = search(&whole.notes, &query);
                let more = found.len().saturating_sub(FOUND_MOST);
                let mut found: Vec<String> = (found.into_iter().take(FOUND_MOST))
                    .map(|note| {
                        let gone = whole.state.archived.contains(&note.name);
                        let mark = if gone { " (archived)" } else { "" };
                        format!("{}{mark}", index_line(note))
                    })
                    .collect();
                if more > 0 {
                    found.push(format!("{more} more. Add words to narrow the search."));
                }
                match found.is_empty() {
                    true => told("Nothing found."),
                    false => told(found.join("\n")),
                }
            }
            "memory_read" => {
                let name = word("name");
                match whole.get(&named(&name)) {
                    Some(note) => told(self.shown(note)),
                    None => missing(&name),
                }
            }
            "memory_archive" => {
                let name = named(&word("name"));
                match whole.get(&name) {
                    None => missing(&word("name")),
                    Some(note) if note.rev() != word("rev") => wrong(format!(
                        "The note has changed. It now reads:\n\n{}",
                        self.shown(note)
                    )),
                    Some(_) => {
                        match self.change(&one, std::slice::from_ref(&name), Act::Archive, "") {
                            Ok(_) => {
                                self.touched(&one);
                                told(format!("Archived {name}."))
                            }
                            Err(err) => wrong(format!("{err:#}")),
                        }
                    }
                }
            }
            "memory_save" => {
                let (name, quote) = (named(&word("name")), word("quote"));
                let old = whole.get(&name);
                let mut note = Note {
                    name: name.clone(),
                    about: word("description"),
                    kind: Kind::read(&word("type")),
                    by: by.to_string(),
                    at: now(),
                    title: old.map(|old| old.title.clone()).unwrap_or_default(),
                    quote,
                    text: without_far(&word("text")).to_string(),
                    host: self.around.projects.machine().to_string(),
                    only: match (args["only_here"].as_bool(), old) {
                        (Some(true), _) => self.machine().to_string(),
                        (None, Some(old)) => old.only.clone(),
                        _ => String::new(),
                    },
                    past: Vec::new(),
                };
                // 只用于别的主机的那条占着这个名称：它看不到，换一个
                if old.is_none()
                    && let whole = self.whole(&one)
                    && whole.get(&name).is_some()
                {
                    note.name = whole.free(&name);
                }
                // 改一条带着原话的：没再写原话的照旧
                if let Some(old) = old
                    && note.quote.is_empty()
                {
                    note.quote = old.quote.clone();
                }
                if note.wrong() == Some(Wrong::Quote) {
                    return wrong(Wrong::Quote.tell());
                }
                match self.put(&one, note, &word("rev")) {
                    Ok(note) => {
                        self.touched(&one);
                        let listed = self.whole(&one).index(Reader::Tools);
                        let full = match () {
                            _ if listed.full.contains(&note.name) => "",
                            _ if listed.named.contains(&note.name) => {
                                " The index is full, so it lists this note by name only."
                            }
                            _ => {
                                " The index is full, so sessions will not see it until older notes are archived."
                            }
                        };
                        told(format!("Saved {} (rev {}).{full}", note.name, note.rev()))
                    }
                    Err(Denied::Wrong(why)) => wrong(why.tell()),
                    Err(Denied::Stale(note)) => wrong(format!(
                        "A note with this name exists and has changed. Merge your text with it and save again \
                         with this rev, or choose another name.\n\n{}",
                        self.shown(&note)
                    )),
                    Err(Denied::Full) => {
                        wrong("This project has too many notes. Archive some that no longer apply.")
                    }
                    Err(Denied::Failed(err)) => wrong(format!("{err:#}")),
                }
            }
            _ => wrong(format!("Unknown tool {name}.")),
        }
    }
}
