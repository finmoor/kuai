//! Antigravity CLI 把会话存在哪。
//!
//! 配置目录是 `~/.gemini`（参数 `--gemini_dir` 另指），下面的 `antigravity-cli/` 里：
//!
//! - `brain/<会话号>/.system_generated/logs/transcript_full.jsonl`：记录，旁边的 `transcript.jsonl` 是截短的。
//!   子代理也各有一个会话号。
//! - `conversation_summaries.db`：列表，标题、工作目录都在里面。
//! - `history.jsonl`：每说一句记一行，带着工作目录和会话号。列表读不了时照它认目录。

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use fr_core::worktree::same_path;
use fr_plugin::proto::{
    Ctx, Matched, Origin, Ref, SearchAsk, Searched, SessionEntry, Sessions, SessionsAsk,
};
use fr_plugin::search::{Needle, hits, newest_first, real};
use fr_plugin::sqlite::{Broken, Db, Read};
use serde_json::{Value, json};

use crate::records;

/// `history.jsonl` 看末尾这么多字节
const HISTORY: u64 = 16 << 20;
/// 不说要几条时一页几条
const PAGE: usize = 50;

/// 参数表里 `names` 后面的那个值（`--flag 值`、`--flag=值`）；没有是空的。
pub fn flag<'a>(argv: &'a [String], names: &[&str]) -> &'a str {
    (argv.iter().enumerate())
        .find_map(|(at, arg)| match arg.split_once('=') {
            _ if names.contains(&arg.as_str()) => argv.get(at + 1).map(String::as_str),
            Some((name, value)) if names.contains(&name) => Some(value),
            _ => None,
        })
        .unwrap_or_default()
}

/// 走掉 `.`、`..`、重复的斜杠，斜杠照这台电脑的写法。
fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    // `//主机/目录`：开头的那一段会照原样留着
    #[cfg(windows)]
    let path = &PathBuf::from(path.to_string_lossy().replace('/', "\\"));
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => drop(out.pop()),
            part => out.push(part),
        }
    }
    out
}

/// 参数里另指了配置目录的照它，没有是 `~/.gemini`。
pub fn config_dir(ctx: &Ctx, argv: &[String]) -> PathBuf {
    let home = match ctx.home.is_empty() {
        true => fr_core::dir::home(),
        false => ctx.home.clone(),
    };
    match flag(argv, &["--gemini_dir", "-gemini_dir"]) {
        "" => clean(&Path::new(&home).join(".gemini")),
        dir => match dir.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
                clean(Path::new(&format!("{home}{rest}")))
            }
            // 相对的是照程序运行的目录说的
            _ => clean(&Path::new(&ctx.cwd).join(dir)),
        },
    }
}

/// 一个对话引用指的配置目录。
pub fn origin_dir(reference: Option<&Ref>) -> PathBuf {
    match reference.map(|reference| &*reference.origin.config_dir) {
        None | Some("") => config_dir(&Ctx::default(), &[]),
        Some(dir) => PathBuf::from(dir),
    }
}

pub fn data_dir(config: &Path) -> PathBuf {
    config.join("antigravity-cli")
}

/// 会话号要拼进路径和命令行，别的样子的不要。
pub fn proper(id: &str) -> bool {
    let fits = |byte: u8| byte.is_ascii_alphanumeric() || b"_-".contains(&byte);
    (1..=64).contains(&id.len()) && id.bytes().all(fits)
}

/// 一个会话的记录文件；还没有的是 None。
pub fn transcript(config: &Path, id: &str) -> Option<PathBuf> {
    logged(&data_dir(config).join("brain"), id)
}

/// 同 [`transcript`]，`brain` 是放着各个会话的那个目录。
pub fn logged(brain: &Path, id: &str) -> Option<PathBuf> {
    if !proper(id) {
        return None;
    }
    let dir = brain.join(id).join(".system_generated").join("logs");
    (["transcript_full.jsonl", "transcript.jsonl"].iter())
        .map(|name| dir.join(name))
        .find(|file| file.exists())
}

/// 存着的一个会话。
struct Stored {
    config: PathBuf,
    id: String,
    file: PathBuf,
    updated: u64,
}

/// 存着的全部会话，子代理的也在里面。
fn everything(config: &Path) -> Vec<Stored> {
    let ids = std::fs::read_dir(data_dir(config).join("brain"));
    (ids.into_iter().flatten().flatten())
        .filter_map(|entry| {
            let id = entry.file_name().into_string().ok()?;
            let file = transcript(config, &id)?;
            let at = file.metadata().ok()?.modified().ok()?;
            Some(Stored {
                config: config.to_path_buf(),
                id,
                file,
                updated: at.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64,
            })
        })
        .collect()
}

/// 列表里的一行。
#[derive(Debug, Clone, Default, PartialEq)]
struct Detail {
    title: String,
    cwd: String,
    /// 子代理的
    child: bool,
}

/// 列表里的各行：会话号 → 标题、在哪个目录、是不是子代理的。`only` 不空的只要那一个。
fn summaries(config: &Path, only: &str) -> Read<Vec<(String, Detail)>> {
    let db = Db::open(&data_dir(config).join("conversation_summaries.db"))?;
    let table = db.table("conversation_summaries")?.ok_or(Broken)?;
    let id = table.column("conversation_id")?;
    let title = table.column("title")?;
    let uris = table.column("workspace_uris")?;
    let child = table.column("non_top_level")?;
    let mut found = Vec::new();
    db.rows(&table, |mut row| {
        let known = row.get(&db, id)?;
        if only.is_empty() || known.text() == only {
            let detail = Detail {
                title: row.get(&db, title)?.text().into(),
                cwd: workspace(row.get(&db, uris)?.text()),
                child: row.get(&db, child)?.int().unwrap_or(0) != 0,
            };
            found.push((known.text().to_string(), detail));
        }
        Ok(())
    })?;
    Ok(found)
}

/// 记录里写的位置：`file:///home/me/a.png`，或者本来就是路径。
pub fn local(uri: &str) -> PathBuf {
    let path = match uri.strip_prefix("file:") {
        Some(rest) => match rest.strip_prefix("//") {
            // 共享目录：`file://主机/目录`
            Some(rest) if !rest.starts_with('/') && !rest.starts_with("localhost/") => {
                format!("//{}", fr_core::term_link::file_url_path(rest))
            }
            Some(rest) => fr_core::term_link::file_url_path(rest),
            None => fr_core::term_link::file_url_path(rest),
        },
        None => uri.to_string(),
    };
    clean(Path::new(&path))
}

/// `["file:///home/me/app"]` → 第一个目录。
fn workspace(uris: &str) -> String {
    let uris: Vec<String> = serde_json::from_str(uris).unwrap_or_default();
    (uris.first()).map_or_else(String::new, |uri| local(uri).to_string_lossy().into())
}

/// 各个会话的标题、在哪个目录、是不是子代理的。
fn details(config: &Path) -> HashMap<String, Detail> {
    let mut found = HashMap::new();
    for entry in records::peek(&data_dir(config).join("history.jsonl"), HISTORY, true) {
        let id = entry["conversationId"].as_str().filter(|id| !id.is_empty());
        if let (Some(id), Some(cwd)) = (id, entry["workspace"].as_str()) {
            let detail = Detail {
                cwd: cwd.into(),
                ..Detail::default()
            };
            found.insert(id.to_string(), detail);
        }
    }
    for (id, mut detail) in summaries(config, "").unwrap_or_default() {
        if detail.cwd.is_empty()
            && let Some(known) = found.remove(&id)
        {
            detail.cwd = known.cwd;
        }
        found.insert(id, detail);
    }
    found
}

/// 程序给一个会话起的标题；还没起、读不了是空的。
pub fn named(config: &Path, id: &str) -> String {
    let found = summaries(config, id).unwrap_or_default();
    (found.into_iter().next()).map_or_else(String::new, |(_, detail)| detail.title)
}

/// 列表里写什么：程序起的标题，没有的用头一句话。子代理的、没说过话的是 None。
fn title(one: &Stored, detail: Option<&Detail>) -> Option<String> {
    if detail.is_some_and(|detail| detail.child) {
        return None;
    }
    let said = records::first(&one.file)?;
    let named = detail
        .map(|detail| &detail.title)
        .filter(|title| !title.is_empty());
    Some(named.cloned().unwrap_or(said))
}

fn reference(program: &str, one: &Stored, cwd: &str) -> Ref {
    Ref {
        program: program.into(),
        conversation: one.id.clone(),
        origin: Origin {
            config_dir: one.config.to_string_lossy().into(),
            cwd: cwd.into(),
        },
        records: records_at(&one.file),
    }
}

/// 引用里记的：记录在哪个文件。
pub fn records_at(file: &Path) -> Value {
    json!({ "file": file.to_string_lossy() })
}

/// 一个目录下的对话（目录空着的要全部），最近的在前。子代理的、没说过话的不列。
pub fn list(ask: &SessionsAsk) -> Sessions {
    let config = config_dir(&ask.ctx, &ask.ctx.argv);
    let about = details(&config);
    let cwd_of = |one: &Stored| about.get(&one.id).map_or("", |detail| &detail.cwd);
    let mut all = everything(&config);
    let here = &ask.ctx.cwd;
    all.retain(|one| !cwd_of(one).is_empty() && (here.is_empty() || same_path(cwd_of(one), here)));
    all.sort_by(|a, b| (b.updated, &a.id).cmp(&(a.updated, &b.id)));
    let limit = if ask.limit > 0 { ask.limit } else { PAGE };
    let mut from = (ask.after.as_deref())
        .and_then(|after| after.parse().ok())
        .unwrap_or(0);
    let mut sessions = Vec::new();
    // 说没说过话要读文件才知道：凑够一页就停，下一页从这里接着
    while sessions.len() < limit
        && let Some(one) = all.get(from)
    {
        from += 1;
        if let Some(title) = title(one, about.get(&one.id)) {
            sessions.push(SessionEntry {
                reference: reference(&ask.ctx.program, one, cwd_of(one)),
                title,
                updated: one.updated,
                branch: String::new(),
                scheduled: false,
            });
        }
    }
    Sessions {
        sessions,
        next: (from < all.len()).then(|| from.to_string()),
    }
}

/// 在存着的全部对话里找字。
pub fn search(ask: &SearchAsk) -> Searched {
    let Some(needle) = Needle::escaped(&ask.query) else {
        return Searched::default();
    };
    // 几套配置可能连到同一处（目录联接）：照真实的路径只看一遍
    let mut seen = Vec::new();
    let mut list: Vec<Stored> = Vec::new();
    for ctx in &ask.ctxs {
        let config = config_dir(ctx, &ctx.argv);
        if !seen.contains(&real(&config)) {
            seen.push(real(&config));
            list.extend(everything(&config));
        }
    }
    list.sort_by(|a, b| (b.updated, &a.id).cmp(&(a.updated, &b.id)));
    let program = ask.ctxs.first().map_or("", |ctx| &ctx.program);
    let about = std::sync::Mutex::new(HashMap::new());
    // 有命中的才去看标题、目录
    let detail_of = |one: &Stored| -> Option<Detail> {
        let mut about = about.lock().unwrap_or_else(|e| e.into_inner());
        let all: &HashMap<String, Detail> =
            (about.entry(one.config.clone())).or_insert_with(|| details(&one.config));
        all.get(&one.id).cloned()
    };
    let look = |_: &mut (), one: &Stored| -> Option<Matched> {
        if !needle.in_lines(&one.file, |_| true) {
            return None;
        }
        let items = match records::items(&one.file) {
            Ok(items) => items.collect::<Vec<_>>(),
            Err(err) => {
                // 一份读不了的不耽误别的
                eprintln!("Could not search {}: {err}", one.file.display());
                return None;
            }
        };
        let (hits, more) = hits(&needle, items.iter());
        if hits.is_empty() {
            return None;
        }
        let detail = detail_of(one);
        let cwd = detail.as_ref().map_or("", |detail| &detail.cwd);
        Some(Matched {
            title: title(one, detail.as_ref())?,
            reference: reference(program, one, cwd),
            updated: one.updated,
            hits,
            more,
        })
    };
    let (sessions, until) = newest_first(&list, |one| one.updated, ask, || (), look);
    Searched { sessions, until }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 记录里写的位置() {
        let at = |uri: &str| local(uri).to_string_lossy().replace('\\', "/");
        assert_eq!(at("file:///home/me/a%20b.png"), "/home/me/a b.png");
        assert_eq!(at("/home/me/./b/../a.png"), "/home/me/a.png");
        if cfg!(windows) {
            assert_eq!(at("file:///C:/work/%E5%9B%BE.png"), "C:/work/图.png");
            assert_eq!(at("file://srv/share/x"), "//srv/share/x");
            assert_eq!(local("file://srv/share/x"), Path::new(r"\\srv\share\x"));
        }
    }

    #[test]
    fn 配置目录照参数_没写的在主目录里() {
        let ctx = Ctx {
            home: "/home/me".into(),
            cwd: "/work/demo".into(),
            ..Ctx::default()
        };
        let at = |argv: &[&str]| {
            let argv: Vec<String> = argv.iter().map(|arg| arg.to_string()).collect();
            config_dir(&ctx, &argv).to_string_lossy().replace('\\', "/")
        };
        assert_eq!(at(&["agy"]), "/home/me/.gemini");
        assert_eq!(at(&["agy", "--gemini_dir", "/conf"]), "/conf");
        assert_eq!(at(&["agy", "-gemini_dir=/conf/"]), "/conf");
        assert_eq!(at(&["agy", "--gemini_dir", "~/conf"]), "/home/me/conf");
        assert_eq!(at(&["agy", "--gemini_dir", "../conf"]), "/work/conf");
        // 后面没有了的当没写
        assert_eq!(at(&["agy", "--gemini_dir"]), "/home/me/.gemini");
    }
}
