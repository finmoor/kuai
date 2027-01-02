//! pi 把会话存在哪、哪个文件是这次运行的。
//!
//! - 默认在 `~/.pi/agent/sessions/--<目录>--/<时刻>_<会话号>.jsonl`，`<目录>` 是工作目录去掉开头的分隔符、把 `/`、
//!   `\`、`:` 换成 `-`。另指了目录的（`--session-dir`、`PI_CODING_AGENT_SESSION_DIR`、设置里的 `sessionDir`，先写
//!   的优先）直接放在那里，各个工作目录的混在一起。
//! - 文件的第一行是 `{"type":"session","id":…,"cwd":…}`。说第一句话之前不写文件。

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::UNIX_EPOCH;

use fr_core::quota::parse_time_ms;
use fr_core::worktree::same_path;
use fr_plugin::proto::{
    Ctx, Matched, Origin, Ref, SearchAsk, Searched, SessionEntry, Sessions, SessionsAsk,
};
use fr_plugin::search::{Needle, hits, newest_first, real};
use serde_json::{Value, json};

use crate::records;

/// 指定配置目录、会话目录的变量
const CONFIG: &str = "PI_CODING_AGENT_DIR";
const SESSIONS: &str = "PI_CODING_AGENT_SESSION_DIR";
/// 不说要几条时一页几条
const PAGE: usize = 50;
/// 第一行最多读这么多字节
const HEAD: u64 = 1 << 20;
/// 起来、新开以后这么久以内建好对话（毫秒）：第一行里写的时刻
const BORN: u64 = 10_000;
/// 两边的钟差这么多（毫秒）也算
const SLACK: u64 = 2000;
/// 已经连着对话的，别的记录建了这么久（毫秒）才当成在程序里换过去的：另一个终端刚起来的，kuaid 要过一会儿才告诉
/// 这里
const ODD: u64 = 5000;

/// 参数表里头一个 `names` 后面的那个值；没有是空的。`--` 后面的是话。
pub fn flag<'a>(argv: &'a [String], names: &[&str]) -> &'a str {
    let options = argv.split(|arg| arg == "--").next().unwrap_or_default();
    (options.windows(2))
        .find(|pair| names.contains(&&*pair[0]))
        .map_or("", |pair| &pair[1])
}

pub fn home(ctx: &Ctx) -> String {
    match ctx.home.is_empty() {
        true => fr_core::dir::home(),
        false => ctx.home.clone(),
    }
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

/// 展开开头的 `~`；相对的从 `cwd` 算。
fn full(ctx: &Ctx, cwd: &str, text: &str) -> PathBuf {
    match text.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            clean(Path::new(&format!("{}{rest}", home(ctx))))
        }
        _ => clean(&Path::new(cwd).join(text)),
    }
}

/// 设的变量：这个终端里另设的，没有的照这个进程的。
fn var(ctx: &Ctx, name: &str) -> String {
    let own = ctx.env.get(name).filter(|value| !value.is_empty());
    let own = own.cloned().or_else(|| std::env::var(name).ok());
    own.unwrap_or_default()
}

/// pi 的配置目录。
pub fn agent_dir(ctx: &Ctx) -> PathBuf {
    let own = flag(&ctx.argv, &["--agent-dir"]);
    if !own.is_empty() {
        return full(ctx, &ctx.cwd, own);
    }
    match &*var(ctx, CONFIG) {
        "" => full(ctx, "", "~/.pi/agent"),
        dir => full(ctx, &home(ctx), dir),
    }
}

/// 目录里的 `settings.json`；没有、写坏了的是空的。
pub fn settings(dir: &Path) -> Value {
    let text = std::fs::read(dir.join("settings.json")).unwrap_or_default();
    let read: Value = serde_json::from_slice(&text).unwrap_or_default();
    if read.is_object() { read } else { json!({}) }
}

/// 会话另放在哪个目录；没另指的是 None。
pub fn moved_to(ctx: &Ctx) -> Option<PathBuf> {
    let own = [
        flag(&ctx.argv, &["--session-dir"]).to_string(),
        var(ctx, SESSIONS),
    ];
    let own = own.into_iter().find(|dir| !dir.is_empty());
    let dir = own.or_else(|| {
        // 工作目录里的设置盖过配置目录里的
        let project = Path::new(&ctx.cwd).join(".pi");
        let dirs = [
            (!ctx.cwd.is_empty()).then_some(project),
            Some(agent_dir(ctx)),
        ];
        (dirs.into_iter().flatten())
            .find_map(|dir| Some(settings(&dir)["sessionDir"].as_str()?.to_string()))
    });
    dir.filter(|dir| !dir.is_empty())
        .map(|dir| full(ctx, &ctx.cwd, &dir))
}

/// 在 `ctx.cwd` 里运行的 pi 把会话存在哪个目录。
pub fn session_dir(ctx: &Ctx) -> PathBuf {
    moved_to(ctx).unwrap_or_else(|| {
        let cwd = ctx.cwd.strip_prefix(['/', '\\']).unwrap_or(&ctx.cwd);
        let name = cwd.replace(['/', '\\', ':'], "-");
        agent_dir(ctx).join("sessions").join(format!("--{name}--"))
    })
}

/// 会话文件的第一行，写下就不变。
pub struct Head {
    pub id: String,
    pub cwd: String,
    /// 什么时候建的
    created: u64,
}

/// 不是会话文件、还没写好第一行的是 None。
pub fn header(file: &Path) -> Option<Arc<Head>> {
    static KNOWN: LazyLock<Mutex<HashMap<PathBuf, Arc<Head>>>> = LazyLock::new(Mutex::default);
    let known = || KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(head) = known().get(file) {
        return Some(head.clone());
    }
    let mut line = Vec::new();
    BufReader::new(File::open(file).ok()?.take(HEAD))
        .read_until(b'\n', &mut line)
        .ok()?;
    let entry: Value = serde_json::from_slice(line.strip_suffix(b"\n")?).ok()?;
    if entry["type"] != "session" {
        return None;
    }
    let text = |name: &str| entry[name].as_str();
    let head = Arc::new(Head {
        id: text("id")?.into(),
        cwd: text("cwd").unwrap_or_default().into(),
        created: text("timestamp").and_then(parse_time_ms).unwrap_or(0),
    });
    known().insert(file.to_path_buf(), head.clone());
    Some(head)
}

/// 最近一次写是什么时候（毫秒）；没有了的是 0。
fn updated(file: &Path) -> u64 {
    let at = file.metadata().and_then(|meta| meta.modified()).ok();
    at.and_then(|at| at.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_millis() as u64)
}

/// `dir` 里的各个 `.jsonl`，照名字排。
fn inside(dir: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut files: Vec<PathBuf> = (entries.map(|entry| entry.path()))
        .filter(|file| file.extension().is_some_and(|end| end == "jsonl"))
        .collect();
    files.sort();
    files
}

/// 一个会话文件。
#[derive(Clone)]
pub struct Session {
    pub file: PathBuf,
    pub head: Arc<Head>,
}

/// `dir` 里的会话文件。`cwd` 不空的只要这个目录的。
fn files(dir: &Path, cwd: &str) -> Vec<Session> {
    let ours = |head: &Head| cwd.is_empty() || head.cwd.is_empty() || same_path(&head.cwd, cwd);
    (inside(dir).into_iter())
        .filter_map(|file| {
            let head = header(&file).filter(|head| ours(head))?;
            Some(Session { file, head })
        })
        .collect()
}

/// 最近改的在前，带着什么时候改的；同一毫秒改的，后建的在前。
fn latest(sessions: impl IntoIterator<Item = Session>) -> Vec<(u64, Session)> {
    let mut all: Vec<_> = (sessions.into_iter())
        .map(|one| (updated(&one.file), one))
        .collect();
    all.sort_by_key(|(at, one)| std::cmp::Reverse((*at, one.head.created)));
    all
}

/// 最近改过的 `most` 个。
pub fn recent(ctx: &Ctx, most: usize) -> Vec<PathBuf> {
    let all = latest(files(&session_dir(ctx), &ctx.cwd));
    (all.into_iter().take(most).map(|(_, one)| one.file)).collect()
}

/// 引用里记的：记录在哪个文件、哪个目录。
pub fn records_at(file: Option<&Path>, dir: &Path) -> Value {
    let file = file.map_or(String::new(), |file| file.to_string_lossy().into());
    json!({ "file": file, "dir": dir.to_string_lossy() })
}

/// 一个对话引用指的那个文件：记着的还在就用它，不在了照会话号在它的目录里找。
pub fn referred(reference: Option<&Ref>) -> Option<PathBuf> {
    let Ref {
        conversation,
        origin,
        records,
        ..
    } = reference?;
    let known = records["file"].as_str().filter(|file| !file.is_empty());
    if let Some(file) = known.map(PathBuf::from).filter(|file| file.exists()) {
        return Some(file);
    }
    let dir = match records["dir"].as_str().filter(|dir| !dir.is_empty()) {
        Some(dir) => dir.into(),
        None => session_dir(&Ctx {
            cwd: origin.cwd.clone(),
            env: [(CONFIG.to_string(), origin.config_dir.clone())].into(),
            ..Ctx::default()
        }),
    };
    let mut all = files(&dir, "").into_iter();
    let found = all.find(|one| one.head.id == *conversation)?;
    Some(found.file)
}

/// 在程序里换过对话没有、什么时候换的（毫秒）。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Moved {
    #[default]
    Never,
    /// 新开了一个
    Fresh(u64),
    /// 换到了别的
    Switched(u64),
}

/// 认会话要看的：一次运行的命令、时刻、在程序里换过没有。
#[derive(Debug, Clone, Default)]
pub struct Trace {
    /// `argv` 是进程的命令行
    pub ctx: Ctx,
    /// 进程什么时候起的（毫秒）
    pub started: u64,
    /// Kuai 启动时指定的会话号
    pub conversation: String,
    pub moved: Moved,
    /// [`Moved::Switched`]：照屏幕认出来的、或者认过一次定下来的那个
    pub guess: Option<PathBuf>,
}

/// 认出来的。
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// 还没说话的没有
    pub file: Option<PathBuf>,
    pub id: String,
    pub sure: bool,
}

impl Found {
    fn new(one: &Session, sure: bool) -> Found {
        Found {
            file: Some(one.file.clone()),
            id: one.head.id.clone(),
            sure,
        }
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    same_path(&a.to_string_lossy(), &b.to_string_lossy())
}

impl Trace {
    /// 命令里指定的对话：会话号，`--session` 的也可以是文件、号的开头。没指定是空的。
    fn wanted(&self) -> &str {
        match &*self.conversation {
            "" => flag(&self.ctx.argv, &["--session-id", "--session"]),
            id => id,
        }
    }

    /// `one` 是不是命令里指定的那个。
    fn named(&self, one: &Session) -> bool {
        let wanted = self.wanted();
        !wanted.is_empty()
            && (one.head.id.starts_with(wanted)
                || same_file(&one.file, &full(&self.ctx, &self.ctx.cwd, wanted)))
    }

    /// 还没认出来的这次运行该是 `one`：命令里指定了的照它；没指定、在程序里又另开了的，照什么时候建的。
    fn claims(&self, one: &Session) -> bool {
        let from = match self.moved {
            Moved::Fresh(at) | Moved::Switched(at) => at,
            Moved::Never if self.wanted().is_empty() => self.started,
            Moved::Never => 0,
        };
        match from {
            0 => self.named(one),
            from => (from.saturating_sub(SLACK)..from + BORN).contains(&one.head.created),
        }
    }

    /// 这次运行连着哪个会话文件。`others` 是别的终端连着的、连过的会话号，`rivals` 是别的还没认出来的运行，`held` 是
    /// 现在连着的会话号。
    pub fn locate(
        &self,
        others: &HashSet<String>,
        rivals: &[Trace],
        held: Option<&str>,
    ) -> Option<Found> {
        let guessed =
            |one: &Session| (self.guess.as_ref()).is_some_and(|guess| same_file(&one.file, guess));
        // 同一个目录里别的终端的不算；自己指定的、屏幕上认出来的照样是它
        let theirs = |one: &Session| {
            (others.contains(&one.head.id) || rivals.iter().any(|other| other.claims(one)))
                && !self.named(one)
                && !guessed(one)
        };
        let mut all = files(&session_dir(&self.ctx), &self.ctx.cwd);
        all.retain(|one| !theirs(one));
        let made = |since: u64| {
            let since = since.saturating_sub(SLACK);
            (all.iter()).filter(move |one| one.head.created >= since)
        };
        let written = |since: u64| {
            let all = latest(all.iter().cloned()).into_iter();
            all.filter(move |(at, _)| *at >= since).map(|(_, one)| one)
        };
        let first = |some: Vec<Session>| Some(Found::new(some.first()?, some.len() == 1));
        match self.moved {
            // 照屏幕上重画的那几句话认出来的；认不出的等它被写（说了下一句话）
            Moved::Switched(at) => match all.iter().find(|one| guessed(one)) {
                Some(one) => return Some(Found::new(one, false)),
                None => return first(written(at).collect()),
            },
            // 说了第一句话才有文件
            Moved::Fresh(at) => {
                let mut some: Vec<Session> = made(at).cloned().collect();
                some.sort_by_key(|one| std::cmp::Reverse(one.head.created));
                return first(some);
            }
            Moved::Never => {}
        }
        // 进程起来以后建的：在程序里新开过对话（/new）就换到新的那个
        let settled = |one: &&Session| {
            let age = crate::now().saturating_sub(one.head.created);
            held.is_none_or(|held| one.head.id == held) || age >= ODD
        };
        let born: Vec<(u64, Session)> = match self.started {
            0 => Vec::new(),
            started => latest(made(started).filter(settled).cloned()),
        };
        let wanted = self.wanted();
        if !wanted.is_empty() {
            if let Some(own) = all.iter().find(|one| self.named(one)) {
                let spoken = updated(&own.file);
                let newer = born
                    .iter()
                    .find(|(at, one)| one.head.created > own.head.created && *at > spoken);
                return Some(match newer {
                    Some((_, one)) => Found::new(one, false),
                    None => Found::new(own, true),
                });
            }
            // 指定了会话号、还没说话：文件还没有
            if flag(&self.ctx.argv, &["--session"]).is_empty() {
                return Some(Found {
                    file: None,
                    id: wanted.into(),
                    sure: true,
                });
            }
        }
        if let Some((_, one)) = born.first() {
            return Some(Found::new(one, born.len() == 1));
        }
        // 接着原来的会话（-c、--resume）：进程起来以后改过的
        match self.started {
            0 => None,
            started => first(written(started).collect()),
        }
    }
}

/// 屏幕上重画的是哪个对话：`rows` 是「Resumed session」上面的各行，`said(file)` 给一个对话里人最后说的几句。取
/// 最后一句离记号最近的那个；有两个一样近的认不出。
pub fn shown(
    all: &[PathBuf],
    rows: &[&str],
    said: impl Fn(&Path) -> Vec<String>,
) -> Option<PathBuf> {
    let lines: Vec<&str> = (rows.iter().map(|row| row.trim()))
        .filter(|row| !row.is_empty())
        .collect();
    // 长的话折了行：屏幕上那一行是它的开头
    let fits = |line: &str, text: &str| {
        line == text || (line.chars().count() >= 20 && text.starts_with(line))
    };
    let place = |file: &PathBuf| {
        (said(file).iter())
            .filter_map(|text| lines.iter().rposition(|line| fits(line, text)))
            .max()
    };
    let places: Vec<_> = (all.iter())
        .filter_map(|file| Some((place(file)?, file)))
        .collect();
    let nearest = places.iter().map(|(at, _)| *at).max()?;
    let mut nearest = places.into_iter().filter(|(at, _)| *at == nearest);
    match (nearest.next(), nearest.next()) {
        (Some((_, file)), None) => Some(file.clone()),
        _ => None,
    }
}

/// 一个目录下的对话（目录空着的要全部），最近的在前。
pub fn list(ask: &SessionsAsk) -> Sessions {
    let ctx = &ask.ctx;
    let (dir, config) = (session_dir(ctx), agent_dir(ctx));
    let all = latest(match ctx.cwd.is_empty() {
        true => (everything(std::slice::from_ref(ctx)).into_iter())
            .filter_map(|one| {
                let head = header(&one.file)?;
                Some(Session {
                    file: one.file,
                    head,
                })
            })
            .collect(),
        false => files(&dir, &ctx.cwd),
    });
    let limit = if ask.limit > 0 { ask.limit } else { PAGE };
    let from = ask.after.as_deref().and_then(|after| after.parse().ok());
    let from: usize = from.unwrap_or(0);
    let to = from.saturating_add(limit);
    let page = all.iter().skip(from).take(limit);
    Sessions {
        sessions: page
            .map(|(updated, one)| SessionEntry {
                reference: Ref {
                    program: ctx.program.clone(),
                    conversation: one.head.id.clone(),
                    origin: Origin {
                        config_dir: config.to_string_lossy().into(),
                        cwd: one.head.cwd.clone(),
                    },
                    records: records_at(Some(&one.file), one.file.parent().unwrap_or(&dir)),
                },
                title: records::title(&one.file),
                updated: *updated,
                branch: String::new(),
                scheduled: false,
            })
            .collect(),
        next: (to < all.len()).then(|| to.to_string()),
    }
}

/// 存着的一份记录，还没看第一行。
struct Stored {
    file: PathBuf,
    dir: Arc<PathBuf>,
    config: Arc<PathBuf>,
    updated: u64,
}

/// 几套配置存着的全部会话文件。几套存在同一处的只算一次。
fn everything(ctxs: &[Ctx]) -> Vec<Stored> {
    let mut seen = HashSet::new();
    let mut all = Vec::new();
    for ctx in ctxs {
        let config = Arc::new(agent_dir(ctx));
        let own = std::fs::read_dir(config.join("sessions"));
        let own = (own.into_iter().flatten().flatten()).map(|entry| entry.path());
        for dir in moved_to(ctx).into_iter().chain(own) {
            if !seen.insert(real(&dir)) {
                continue;
            }
            let dir = Arc::new(dir);
            all.extend(inside(&dir).into_iter().map(|file| Stored {
                updated: updated(&file),
                file,
                dir: dir.clone(),
                config: config.clone(),
            }));
        }
    }
    all
}

/// 在存着的全部对话里找字。
pub fn search(ask: &SearchAsk) -> Searched {
    let Some(needle) = Needle::escaped(&ask.query) else {
        return Searched::default();
    };
    let mut list = everything(&ask.ctxs);
    list.sort_by_key(|one| std::cmp::Reverse(one.updated));
    let program = ask.ctxs.first().map_or("", |ctx| &ctx.program);
    let look = |_: &mut (), one: &Stored| -> Option<Matched> {
        if !needle.in_lines(&one.file, |_| true) {
            return None;
        }
        let items = match records::items(&one.file) {
            Ok(items) => items,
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
        let head = header(&one.file)?;
        Some(Matched {
            reference: Ref {
                program: program.into(),
                conversation: head.id.clone(),
                origin: Origin {
                    config_dir: one.config.to_string_lossy().into(),
                    cwd: head.cwd.clone(),
                },
                records: records_at(Some(&one.file), &one.dir),
            },
            title: records::title(&one.file),
            updated: one.updated,
            hits,
            more,
        })
    };
    let (sessions, until) = newest_first(&list, |one| one.updated, ask, || (), look);
    Searched { sessions, until }
}
