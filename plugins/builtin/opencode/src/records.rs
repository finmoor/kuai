//! 读对话：问服务要这个会话的消息（`GET /api/session/{号}/message`），出对话的条目。
//!
//! 消息一条条带类型（2.5.1 上核对过）：`user`；`assistant`（`content` 里是 `text`、`reasoning`、`tool`，
//! 工具带状态和结果）；`idle`（一轮结束，`outcome` 是 `succeeded`、`failed`、`interrupted`）；`compaction`；
//! 换模型、换 agent 这些不出条目。默认新的在前，带往前、往后翻的游标。
//!
//! - 最近的一段每次重新要一遍（干活时内容一直在变），条目变了才加版本号，kuaid 只收变了的。
//! - 一页的开头不在一轮中间：不是用户的话就接着往前要，到一轮的开头为止。
//! - 子任务（`subagent`，旧版叫 `task`）是另一个会话，号在 `metadata` 的 `sessionID`（旧版 `sessionId`）里：
//!   读它的消息，调的工具挂到起它的那次调用上。做完的读一次就记着，没做完的每次重读。
//! - 子任务起在后台：那次调用马上就有结果（一句「在后台跑」），做完了另来一条 `synthetic` 消息；同一个
//!   子任务可以接着派活，每一轮来一条。
//! - 第几轮：接口不给，从后往前读也数不出来。用这一轮第一句话的时刻当轮号（十分之一秒，只增不重）。
//! - 撤销（`/undo`）：先只在会话上记 `revert`（撤到哪条消息为止），消息都还在；再说一句话，撤掉的才删。撤掉的
//!   都不给，给过的少了就换一代，kuaid 丢掉手上的重新读。

use std::collections::HashMap;
use std::hash::{Hash as _, Hasher as _};
use std::sync::Mutex;

use fr_core::agent::{
    Body, EditOp, Fail, FileEdit, Image, Item, ItemStatus, Sub, SubTalk, Todo, TodoState, ToolClass,
};
use fr_core::i18n::tr;
use fr_plugin::proto::{
    ContextUse, ImageData, ReadMode, RecInfo, RecItem, RecSub, Records, RecordsAsk, RecordsState,
    Stop,
};
use serde_json::Value;

use crate::http::{Failed, Http};
use crate::service::CALL_WAIT;

/// 跟着读时每次重新要最近这么多条消息
const TAIL_MESSAGES: usize = 40;
/// 服务一次最多给这么多条消息
const PAGE_MAX: usize = 200;
/// 导出整个对话时最多要这么多页
const EXPORT_PAGES: usize = 25;
/// 导出的留多久
const EXPORT_KEPT: std::time::Duration = std::time::Duration::from_secs(24 * 3600);
/// 为了凑到一轮的开头，最多再往前要这么多次
const EXTEND: usize = 6;
/// 命令、工具的输出最多留这么多（尾部）
const OUTPUT_MAX: usize = 64 * 1024;
/// 派给子任务的话，服务在前面加的一行
const SPAWNED: &str = "You are a subagent spawned by another session.\n";
/// 子任务挂到调用上的最多这么多步（留最近的）
const STEPS: usize = 50;
/// 记着多少个做完的子任务，多了清掉重读
const SUBS_KEPT: usize = 200;
/// 记着多少个会话的条目，多了丢掉最久没读的
const SESSIONS_KEPT: usize = 100;

/// 各会话的条目上次是什么样、第几版。
#[derive(Default)]
pub struct Books {
    /// 这个进程什么时候起来的
    boot: u64,
    seen: Mutex<Seen>,
    /// 做完的子任务（它的会话号）：各步、最后的报告
    subs: Mutex<HashMap<(String, usize), (Sub, String)>>,
}

#[derive(Default)]
struct Seen {
    books: HashMap<String, Book>,
    /// 读了几次、换过几代：都只增不减
    reads: u64,
    epochs: u64,
}

/// 一个会话给过的。
#[derive(Default)]
struct Book {
    epoch: u64,
    used: u64,
    /// 各条目的哈希、第几版。只增不减：同一个会话几处一起读（几个终端开着它、别处照引用看一眼），手上的都算数
    revs: HashMap<String, (u64, u64)>,
    /// 最近一段给到的各条消息，旧的在前
    last: Vec<Given>,
    /// 还在跑的子任务。派它的那条可能已经不在读的这一段里了
    going: Vec<RecSub>,
}

/// 一条消息，和读它以前到了哪：第几轮、什么时候开始的、完了没有。
#[derive(Clone)]
struct Given {
    message: String,
    turn: u32,
    started: u64,
    open: bool,
}

impl Books {
    pub fn new(boot: u64) -> Books {
        Books {
            boot,
            seen: Mutex::default(),
            subs: Mutex::default(),
        }
    }

    fn seen(&self) -> std::sync::MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 这一份记录的代：会话号、进程起来的时刻、换过几次。
    fn generation(&self, session: &str) -> String {
        let epoch = self.seen().book(session).epoch;
        format!("{session}@{}.{epoch}", self.boot)
    }

    pub fn forget(&self, session: &str) {
        self.seen().books.remove(session);
    }

    /// `message` 上次给过的话，读它以前到了哪。
    fn given(&self, session: &str, message: &str) -> Option<Given> {
        let mut seen = self.seen();
        let last = &seen.book(session).last;
        last.iter().find(|one| one.message == message).cloned()
    }

    /// 最近一段这次读到 `now`。给过的有不在了的（撤销、删掉的）换一代；隔得太久、和上次接不上的也换，不然中间缺一截。
    fn turned(&self, session: &str, now: Vec<Given>) {
        let mut seen = self.seen();
        let last = &seen.book(session).last;
        let still = |one: &Given| now.iter().any(|new| new.message == one.message);
        let gone = match last.iter().position(still) {
            Some(first) => !last[first..].iter().all(still),
            None => !last.is_empty(),
        };
        if gone {
            seen.epochs += 1;
        }
        let epoch = seen.epochs;
        let book = seen.book(session);
        book.last = now;
        if gone {
            book.epoch = epoch;
            book.going.clear();
        }
    }

    /// 给条目定版本号：和上次一样的不变，变了的加一。
    fn stamp(&self, session: &str, items: &mut [RecItem]) {
        let mut seen = self.seen();
        let seen = &mut seen.book(session).revs;
        for rec in items {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            serde_json::to_string(&rec.item)
                .unwrap_or_default()
                .hash(&mut hasher);
            let hash = hasher.finish();
            let entry = seen.entry(rec.item.id.clone()).or_insert((hash, 0));
            if entry.1 == 0 || entry.0 != hash {
                *entry = (hash, entry.1 + 1);
            }
            rec.rev = entry.1;
        }
    }
}

impl Seen {
    /// 会话 `session` 的那一本。没有的新开一本，代次不和以前的重。
    fn book(&mut self, session: &str) -> &mut Book {
        self.reads += 1;
        if !self.books.contains_key(session) {
            if self.books.len() >= SESSIONS_KEPT {
                let oldest = (self.books.iter()).min_by_key(|(_, book)| book.used);
                if let Some(oldest) = oldest.map(|(id, _)| id.clone()) {
                    self.books.remove(&oldest);
                }
            }
            self.epochs += 1;
        }
        let (epoch, used) = (self.epochs, self.reads);
        let book = (self.books.entry(session.to_string())).or_insert_with(|| Book {
            epoch,
            ..Book::default()
        });
        book.used = used;
        book
    }
}

/// `records.read`。
pub fn read(
    http: &Http,
    books: &Books,
    session: &str,
    ask: &RecordsAsk,
    window: impl Fn(&str) -> u64,
) -> Records {
    let generation = books.generation(session);
    let gone = |state| Records {
        state,
        r#gen: generation.clone(),
        ..Records::default()
    };
    let info = match http.call("GET", &format!("/api/session/{session}"), None, CALL_WAIT) {
        Ok(info) => info["data"].clone(),
        Err(Failed::Said(404, _)) => return gone(RecordsState::Gone),
        Err(_) => return gone(RecordsState::Busy),
    };
    // 游标是上一代的（插件重启过）：从头来
    let stale = ask.mode != ReadMode::Open && ask.r#gen.as_deref() != Some(generation.as_str());
    if stale {
        return gone(RecordsState::Cursor);
    }
    let older = ask.mode == ReadMode::Before;
    let limit = match (ask.mode, ask.limit) {
        (ReadMode::Tail, _) => TAIL_MESSAGES,
        (_, 0) => TAIL_MESSAGES,
        (_, limit) => limit.min(PAGE_MAX),
    };
    let cursor = match older {
        true => ask.head.clone().filter(|head| !head.is_empty()),
        false => None,
    };
    if older && cursor.is_none() {
        return gone(RecordsState::Cursor);
    }
    // 往前翻的都在撤到的那条以前
    let until = (info["revert"]["messageID"].as_str()).filter(|_| !older);
    let (messages, head, full) = match page(http, session, cursor.as_deref(), limit, until) {
        Ok(found) => found,
        Err(_) => return gone(RecordsState::Busy),
    };
    let busy = info["time"]["busy"].as_u64() > info["time"]["idle"].as_u64();
    let mut maker = Maker::default();
    // 一轮长到凑不出开头的，接着上次给它的轮号
    let first = messages.first().filter(|first| first["type"] != "user");
    if let Some(known) = first.and_then(|first| books.given(session, first["id"].as_str()?)) {
        (maker.turn, maker.started, maker.open) = (known.turn, known.started, known.open);
    }
    let mut given = Vec::with_capacity(messages.len());
    for message in &messages {
        given.push(Given {
            message: message["id"].as_str().unwrap_or_default().to_string(),
            turn: maker.turn,
            started: maker.started,
            open: maker.open,
        });
        maker.message(message);
    }
    if !older {
        books.turned(session, given);
        let now = books.generation(session);
        if now != generation && ask.mode == ReadMode::Tail {
            return Records {
                state: RecordsState::Cursor,
                r#gen: now,
                ..Records::default()
            };
        }
    }
    let open_turn = !older && (busy || maker.open);
    let mut items = maker.items;
    let mut subs: Vec<RecSub> = Vec::new();
    let children: Vec<String> = (maker.children.iter())
        .map(|(_, child, _)| child.clone())
        .collect();
    for (at, child, running) in maker.children {
        if let Some(rec) = items.get_mut(at) {
            let rounds = maker.returned.get(&child).copied().unwrap_or(0);
            let going = attach_sub(http, books, rec, (child, rounds), running);
            if let Some(going) = going {
                // 同一个接着派了活的：照后一次的
                subs.retain(|sub| sub.talk.id != going.talk.id);
                subs.push(going);
            }
        }
    }
    if !older {
        // 派它的那条不在这一段里了：问它自己做完没有
        let seen = |id: &String| children.contains(id) || maker.returned.contains_key(id);
        let far = books.seen().book(session).going.clone();
        let far = far.into_iter().filter(|sub| !seen(&sub.talk.id));
        let far: Vec<RecSub> = far.filter_map(|sub| still_going(http, sub)).collect();
        subs.splice(0..0, far);
        books.seen().book(session).going = subs.clone();
        books.stamp(session, &mut items);
    }
    Records {
        state: RecordsState::Ok,
        r#gen: books.generation(session),
        tail: (messages.last())
            .and_then(|message| message["id"].as_str())
            .unwrap_or_default()
            .to_string(),
        head: head.unwrap_or_default(),
        more_before: full,
        open_turn,
        info: (!older).then(|| {
            let mut info = info_of(&info, &messages, maker.turn);
            // 上下文的上限照模型查
            if let (Some(context), Some(model)) = (info.context.as_mut(), info.model.as_deref()) {
                context.max = window(model);
            }
            info.subs = Some(subs);
            info
        }),
        items,
        ..Records::default()
    }
}

/// 以前列着的子任务还在不在跑：做完了的是 None，这次没问到的照旧。
fn still_going(http: &Http, mut sub: RecSub) -> Option<RecSub> {
    let Ok((messages, ..)) = page(http, &sub.talk.id, None, PAGE_MAX, None) else {
        return Some(sub);
    };
    let (steps, _, ended, round) = sub_of(&sub.talk.id, &messages);
    sub.talk.at = sub.talk.at.max(round.at);
    sub.talk.steps = round.steps;
    let last = steps.steps.last();
    sub.last = last.map_or(sub.last, |step| step.end.unwrap_or(step.at).max(sub.last));
    (!ended).then_some(sub)
}

/// 把子任务做的各步挂到起它的那次调用上。`child` 是它的会话号、在后台做完过几轮（又做完一轮就重读）。
/// 读不到的不挂，下次再读。还在做的给出列在会话信息里的样子。
fn attach_sub(
    http: &Http,
    books: &Books,
    rec: &mut RecItem,
    child: (String, usize),
    running: bool,
) -> Option<RecSub> {
    let kept = || books.subs.lock().unwrap_or_else(|e| e.into_inner());
    let known = kept().get(&child).filter(|_| !running).cloned();
    let id = child.0.clone();
    let (steps, report, ended, round) = match known {
        Some((sub, report)) => (sub, report, true, Round::default()),
        None => {
            let (messages, ..) = page(http, &id, None, PAGE_MAX, None).ok()?;
            let (sub, report, ended, round) = sub_of(&id, &messages);
            if ended && !running {
                let mut kept = kept();
                if kept.len() >= SUBS_KEPT {
                    kept.clear();
                }
                kept.insert(child, (sub.clone(), report.clone()));
            }
            (sub, report, ended, round)
        }
    };
    let at = rec.item.at;
    let Body::Tool {
        sub,
        output,
        target,
        ..
    } = &mut rec.item.body
    else {
        return None;
    };
    // 起在后台的：调用的结果里没有报告
    if output.is_empty() && ended && !running {
        *output = tail(&report, OUTPUT_MAX);
    }
    let last = steps
        .steps
        .last()
        .map_or(0, |step| step.end.unwrap_or(step.at));
    let going = (running || !ended).then(|| RecSub {
        talk: SubTalk {
            id,
            name: String::new(),
            title: target.clone(),
            at: at.max(round.at),
            steps: round.steps,
        },
        last: last.max(at),
    });
    *sub = Some(steps);
    going
}

/// 子任务的最近一轮：什么时候说的话、那以后做了几步。
#[derive(Default)]
struct Round {
    at: u64,
    steps: u32,
}

/// 子任务的消息 → 各步、最后说的一段话、做完没有、最近一轮。每步只留画一行要的，不带参数、对比和输出。
fn sub_of(id: &str, messages: &[Value]) -> (Sub, String, bool, Round) {
    let (mut steps, mut report, mut ended): (Vec<Item>, String, bool) = Default::default();
    // 这一轮什么时候开始的、从第几步开始
    let (mut at, mut from) = (0, 0);
    for message in messages {
        if message["type"] == "user" && (ended || at == 0) {
            at = message["time"]["created"].as_u64().unwrap_or(0);
            from = steps.len();
        }
        ended = match message["type"].as_str() {
            Some("idle") => true,
            Some("user") => false,
            // 旧版本转过来的没有 `idle`：最后一条回答写完了、没有再调工具
            Some("assistant") => message["finish"] == "stop",
            _ => ended,
        };
        for part in message["content"].as_array().into_iter().flatten() {
            let text = part["text"].as_str().unwrap_or_default().trim();
            match part["type"].as_str() {
                Some("text") if !text.is_empty() => report = text.to_string(),
                Some("tool") => {
                    let state = &part["state"];
                    let mut body =
                        tool_body(part["name"].as_str().unwrap_or_default(), &state["input"]);
                    match &mut body {
                        Body::Edit { files, .. } => {
                            files.iter_mut().for_each(|file| file.hunks.clear())
                        }
                        Body::Tool { input, .. } => input.clear(),
                        Body::Command {
                            command, detail, ..
                        } => {
                            let line = command.lines().next().unwrap_or_default();
                            *command = line.chars().take(300).collect();
                            detail.clear();
                        }
                        _ => {}
                    }
                    steps.push(Item {
                        id: part["id"].as_str().unwrap_or_default().to_string(),
                        turn: 0,
                        at: part["time"]["created"].as_u64().unwrap_or(0),
                        end: part["time"]["completed"].as_u64(),
                        status: status_of(state),
                        body,
                    });
                }
                _ => {}
            }
        }
    }
    let total = steps.len();
    let mut steps = steps.split_off(total.saturating_sub(STEPS));
    if ended {
        // 做完了还没结果的（被打断的）算停了
        for step in &mut steps {
            if step.status == ItemStatus::Running {
                step.status = ItemStatus::Stopped;
            }
        }
    }
    let sub = Sub {
        id: id.to_string(),
        total: total as u32,
        steps,
    };
    let round = Round {
        at,
        steps: (total - from) as u32,
    };
    (sub, report, ended, round)
}

/// 工具调用现在怎样。
fn status_of(state: &Value) -> ItemStatus {
    match state["status"].as_str() {
        Some("completed") => ItemStatus::Done,
        Some("error") => ItemStatus::Failed,
        _ => ItemStatus::Running,
    }
}

/// 子任务交回的结果外面包着 `<task_result>` 和怎么接着用它的说明（给模型看的）：只留里面的报告。
fn task_result(text: &str) -> &str {
    let Some((_, rest)) = text.split_once("<task_result>") else {
        return text;
    };
    rest.rsplit_once("</task_result>")
        .map_or(rest, |(report, _)| report)
        .trim()
}

/// 一页消息，旧的在前：游标 `cursor` 之前的（没给就是最近的）最多 `limit` 条，再往前凑到一轮的开头。`until` 那条
/// 和它后面的不要（撤掉的）。返回消息、再往前翻的游标、这一页满没满（满了才可能还有更早的）。
fn page(
    http: &Http,
    session: &str,
    cursor: Option<&str>,
    limit: usize,
    until: Option<&str>,
) -> Result<(Vec<Value>, Option<String>, bool), Failed> {
    let fetch =
        |cursor: Option<&str>, limit: usize| -> Result<(Vec<Value>, Option<String>), Failed> {
            let mut path = format!("/api/session/{session}/message?limit={limit}");
            if let Some(cursor) = cursor {
                path.push_str(&format!("&cursor={cursor}"));
            }
            let found = http.call("GET", &path, None, CALL_WAIT)?;
            let list = found["data"].as_array().cloned().unwrap_or_default();
            Ok((list, found["cursor"]["next"].as_str().map(str::to_string)))
        };
    // 新的在前
    let (mut newest_first, mut next) = fetch(cursor, limit)?;
    let mut full = newest_first.len() >= limit;
    if let Some(until) = until {
        for _ in 0..EXPORT_PAGES {
            if let Some(at) = newest_first.iter().position(|one| one["id"] == until) {
                newest_first.drain(..=at);
                break;
            }
            // 这一页全是撤掉的
            let Some(more) = next.clone().filter(|_| full) else {
                break;
            };
            (newest_first, next) = fetch(Some(&more), limit)?;
            full = newest_first.len() >= limit;
        }
    }
    for _ in 0..EXTEND {
        let starts_turn = (newest_first.last()).is_some_and(|oldest| oldest["type"] == "user");
        let Some(more) = next.clone().filter(|_| full && !starts_turn) else {
            break;
        };
        let (mut older, after) = fetch(Some(&more), TAIL_MESSAGES)?;
        full = older.len() >= TAIL_MESSAGES;
        next = after;
        newest_first.append(&mut older);
    }
    newest_first.reverse();
    Ok((newest_first, next.filter(|_| full), full))
}

/// 整个对话导出成一个文件（接续时交给接手的那家读）：会话的信息和一条条消息，旧的在前，原样。
pub fn export(http: &Http, session: &str, to: &std::path::Path) -> Result<(), String> {
    let failed = |failed: Failed| match failed {
        Failed::Away(text) | Failed::Lost(text) | Failed::Said(_, text) => text,
    };
    let info =
        (http.call("GET", &format!("/api/session/{session}"), None, CALL_WAIT)).map_err(failed)?;
    let until = info["data"]["revert"]["messageID"].as_str();
    let mut messages: Vec<Value> = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..EXPORT_PAGES {
        let mut path = format!("/api/session/{session}/message?limit={PAGE_MAX}");
        if let Some(cursor) = &cursor {
            path.push_str(&format!("&cursor={cursor}"));
        }
        let found = http.call("GET", &path, None, CALL_WAIT).map_err(failed)?;
        let list = found["data"].as_array().cloned().unwrap_or_default();
        let full = list.len() >= PAGE_MAX;
        messages.extend(list);
        cursor = found["cursor"]["next"].as_str().map(str::to_string);
        if !full || cursor.is_none() {
            break;
        }
    }
    // 撤掉的不给
    let revert = until.and_then(|until| messages.iter().position(|one| one["id"] == until));
    if let Some(at) = revert {
        messages.drain(..=at);
    }
    messages.reverse();
    let whole = serde_json::json!({ "session": info["data"], "messages": messages });
    let text = serde_json::to_string_pretty(&whole).map_err(|err| err.to_string())?;
    private(to, text.as_bytes()).map_err(|err| err.to_string())
}

/// 整段对话只给自己看：一台主机可能几个人用。
fn private(file: &std::path::Path, text: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    if let Some(dir) = file.parent() {
        let mut make = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
        make.recursive(true).create(dir)?;
        // 过了一天的没有人再读了
        for old in std::fs::read_dir(dir)?.flatten() {
            let old = old.path();
            if (old.metadata().and_then(|meta| meta.modified()))
                .is_ok_and(|at| at.elapsed().is_ok_and(|age| age >= EXPORT_KEPT))
            {
                let _ = std::fs::remove_file(old);
            }
        }
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(file)?.write_all(text)
}

/// 会话现在用的模型。没选过的（用着默认的）会话上没写：照最近一次回答用的（`messages` 旧的在前）。
pub fn model_of<'a>(info: &'a Value, messages: &'a [Value]) -> Option<&'a Value> {
    let own = Some(&info["model"]).filter(|model| model["id"].is_string());
    own.or_else(|| {
        (messages.iter().rev())
            .map(|message| &message["model"])
            .find(|model| model["id"].is_string())
    })
}

fn info_of(info: &Value, messages: &[Value], turn: u32) -> RecInfo {
    let text = |value: &Value| value.as_str().filter(|s| !s.is_empty()).map(str::to_string);
    let model = model_of(info, messages).unwrap_or(&Value::Null);
    let used = ["input", "output", "reasoning"]
        .iter()
        .filter_map(|key| info["tokens"][key].as_u64())
        .sum::<u64>()
        + info["tokens"]["cache"]["read"].as_u64().unwrap_or(0);
    RecInfo {
        turn,
        model: match (model["providerID"].as_str(), model["id"].as_str()) {
            (Some(provider), Some(id)) => Some(format!("{provider}/{id}")),
            _ => None,
        },
        effort: text(&model["variant"]),
        mode: info["agent"]
            .as_str()
            .map(|agent| mode_of(agent).to_string()),
        title: text(&info["title"]),
        cwd: text(&info["location"]["directory"]),
        context: (used > 0).then_some(ContextUse { used, max: 0 }),
        ..RecInfo::default()
    }
}

/// OpenCode 的主代理 → 统一的权限模式。
pub fn mode_of(agent: &str) -> &'static str {
    match agent {
        "plan" => "plan",
        _ => "edits",
    }
}

/// 统一的权限模式 → OpenCode 的主代理。
pub fn agent_of(mode: &str) -> &'static str {
    match mode {
        "plan" => "plan",
        _ => "build",
    }
}

/// 一条条消息变成条目。
#[derive(Default)]
struct Maker {
    items: Vec<RecItem>,
    turn: u32,
    started: u64,
    /// 这一轮还没读到结束
    open: bool,
    /// 子任务：起它的那次调用（在 `items` 里的位置）、它的会话号、还在做
    children: Vec<(usize, String, bool)>,
    /// 后台的子任务交回过几次结果
    returned: HashMap<String, usize>,
}

impl Maker {
    fn push(&mut self, id: String, at: u64, end: Option<u64>, status: ItemStatus, body: Body) {
        self.items.push(RecItem {
            rev: 1,
            item: Item {
                id,
                turn: self.turn,
                at,
                end,
                status,
                body,
            },
            stop: None,
        });
    }

    fn begin(&mut self, at: u64) {
        // 轮号：这一轮第一句话的时刻（十分之一秒）
        self.turn = (((at / 100) & 0x7fff_ffff) as u32).max(self.turn + 1);
        self.started = at;
        self.open = true;
    }

    fn message(&mut self, message: &Value) {
        let id = message["id"].as_str().unwrap_or_default().to_string();
        let at = message["time"]["created"].as_u64().unwrap_or(0);
        let text = |key: &str| message[key].as_str().unwrap_or_default().to_string();
        match message["type"].as_str().unwrap_or_default() {
            "user" => {
                self.begin(at);
                let files = message["files"].as_array().into_iter().flatten();
                let said = text("text");
                let body = Body::User {
                    text: said.strip_prefix(SPAWNED).unwrap_or(&said).to_string(),
                    images: pictures(files, &format!("{id}#")),
                };
                self.push(id, at, Some(at), ItemStatus::Done, body);
            }
            "assistant" => {
                if !self.open {
                    self.begin(at);
                }
                for (nth, part) in (message["content"].as_array().into_iter().flatten()).enumerate()
                {
                    self.part(&id, nth, part, at);
                }
                // 被打断的不算出错（这一轮的结束那一条会写「已停止」）
                let failed = (message.get("error"))
                    .filter(|error| !error.is_null() && error["type"] != "aborted");
                if let Some(error) = failed {
                    let text = error_text(error);
                    let end = message["time"]["completed"].as_u64().unwrap_or(at);
                    let body = Body::failure(text, Fail::Other);
                    self.push(format!("{id}:e"), end, Some(end), ItemStatus::Done, body);
                }
            }
            "idle" => {
                if !self.open {
                    return;
                }
                let stop = match message["outcome"].as_str() {
                    Some("interrupted") => Stop::Interrupted,
                    Some("failed") => Stop::Error,
                    _ => Stop::Done,
                };
                // 没问到模型就失败的（没有这个模型、没登录）回答里没有错误，只有这里写着原因
                let why = error_text(&message["error"]);
                let told = (self.items.iter())
                    .any(|rec| matches!(&rec.item.body, Body::Error { text, .. } if *text == why));
                if stop == Stop::Error && !why.is_empty() && !told {
                    let body = Body::failure(why, Fail::Other);
                    self.push(format!("{id}:e"), at, Some(at), ItemStatus::Done, body);
                }
                let took = at.saturating_sub(self.started);
                let mut rec = RecItem::turn(self.turn, at, took, stop);
                rec.item.id = id;
                self.items.push(rec);
                self.open = false;
            }
            // 人用 `!` 运行的命令：自成一轮（没有 `idle`），干活时运行的算这一轮
            "shell" => {
                let alone = !self.open;
                if alone {
                    self.begin(at);
                }
                let command = text("command");
                let said = Body::User {
                    text: format!("!{command}"),
                    images: Vec::new(),
                };
                self.push(id.clone(), at, Some(at), ItemStatus::Done, said);
                let end = message["time"]["completed"].as_u64();
                let exit = message["exit"].as_i64().map(|code| code as i32);
                let status = match message["status"].as_str() {
                    Some("running") => ItemStatus::Running,
                    Some("killed" | "timeout") => ItemStatus::Stopped,
                    _ if exit.is_some_and(|code| code != 0) => ItemStatus::Failed,
                    _ => ItemStatus::Done,
                };
                let output = message["output"]["output"].as_str().unwrap_or_default();
                let body = Body::Command {
                    command,
                    cwd: String::new(),
                    detail: String::new(),
                    output: tail(output.trim_end(), OUTPUT_MAX),
                    exit,
                    background: false,
                };
                self.push(format!("{id}:run"), at, end, status, body);
                if let Some(end) = end.filter(|_| alone) {
                    let mut rec = RecItem::turn(self.turn, end, end.saturating_sub(at), Stop::Done);
                    rec.item.id = format!("{id}:end");
                    self.items.push(rec);
                    self.open = false;
                }
            }
            // 后台的子任务做完一轮：不是人说的，程序接着干
            "synthetic" if message["metadata"]["source"] == "subagent" => {
                let child = message["metadata"]["childID"].as_str().unwrap_or_default();
                *self.returned.entry(child.to_string()).or_default() += 1;
                if !self.open {
                    self.begin(at);
                }
                let state = message["metadata"]["state"].as_str();
                let warn = matches!(state, Some("error" | "failed"));
                // 做了什么、答了什么都在派它的那一条上
                if !warn && self.children.iter().any(|(_, known, _)| known == child) {
                    return;
                }
                let body = match message["description"].as_str() {
                    Some(text) if !text.trim().is_empty() => Body::notice(text, warn),
                    _ => Body::note(|| tr("后台任务有了结果").to_string(), warn),
                };
                self.push(id, at, Some(at), ItemStatus::Done, body);
            }
            "compaction" => {
                let body = match message["status"].as_str() {
                    Some("completed") => {
                        Body::note(|| fr_core::agent_view::compacted_note(None, None), false)
                    }
                    Some("failed") => Body::note(|| tr("压缩对话失败").to_string(), true),
                    _ => return,
                };
                self.push(id, at, Some(at), ItemStatus::Done, body);
            }
            _ => {}
        }
    }

    fn part(&mut self, message: &str, nth: usize, part: &Value, at: u64) {
        let text = part["text"].as_str().unwrap_or_default();
        let created = part["time"]["created"].as_u64().unwrap_or(at);
        let done = part["time"]["completed"].as_u64();
        let id = format!("{message}:{nth}");
        match part["type"].as_str().unwrap_or_default() {
            "text" if !text.trim().is_empty() => {
                let body = Body::Assistant {
                    text: text.to_string(),
                };
                self.push(id, created, done.or(Some(created)), ItemStatus::Done, body);
            }
            "reasoning" if !text.trim().is_empty() => {
                let body = Body::Reasoning {
                    text: text.to_string(),
                    folded: false,
                };
                self.push(id, created, done.or(Some(created)), ItemStatus::Done, body);
            }
            "tool" => {
                let state = &part["state"];
                let name = part["name"].as_str().unwrap_or_default();
                let mut body = tool_body(name, &state["input"]);
                let status = status_of(state);
                if status != ItemStatus::Running {
                    let out = match status {
                        ItemStatus::Failed if state["content"].is_null() => {
                            error_text(&state["error"])
                        }
                        _ => content_text(&state["content"]),
                    };
                    let failed = status == ItemStatus::Failed;
                    apply_result(&mut body, &out, &state["metadata"], failed);
                }
                let status = match (&body, status) {
                    (
                        Body::Command {
                            exit: Some(code), ..
                        },
                        ItemStatus::Done,
                    ) if *code != 0 => ItemStatus::Failed,
                    (_, status) => status,
                };
                let id = (part["id"].as_str().map(str::to_string)).unwrap_or(id);
                if let Body::Tool { images, .. } = &mut body {
                    let content = state["content"].as_array().into_iter().flatten();
                    *images = pictures(content, &format!("{message}#{nth}."));
                }
                if let Body::Tool {
                    class: ToolClass::Agent,
                    output,
                    ..
                } = &mut body
                {
                    let metadata = &state["metadata"];
                    // 起在后台：结果是给模型看的话
                    if metadata["background"] == true || metadata["status"] == "running" {
                        output.clear();
                    }
                    *output = task_result(output).to_string();
                    let child =
                        (metadata["sessionID"].as_str()).or_else(|| metadata["sessionId"].as_str());
                    if let Some(child) = child.filter(|child| child.starts_with("ses_")) {
                        let running = status == ItemStatus::Running;
                        self.children
                            .push((self.items.len(), child.to_string(), running));
                    }
                }
                self.push(id, created, done, status, body);
            }
            _ => {}
        }
    }
}

/// `files` 里的图。编号是 `head` 加它是第几个，取的时候照它找（[`image`]）。
fn pictures<'a>(files: impl Iterator<Item = &'a Value>, head: &str) -> Vec<Image> {
    (files.enumerate())
        .filter(|(_, file)| {
            file["mime"]
                .as_str()
                .is_some_and(|mime| mime.starts_with("image/"))
        })
        .map(|(nth, file)| Image {
            id: format!("{head}{nth}"),
            mime: file["mime"].as_str().unwrap_or_default().to_string(),
            name: file["name"].as_str().unwrap_or_default().to_string(),
        })
        .collect()
}

/// `records.image`：编号是「消息#第几个附件」，工具结果里的是「消息#第几段.第几个」。
pub fn image(http: &Http, session: &str, id: &str) -> Option<ImageData> {
    let (message, at) = id.split_once('#')?;
    let plain = |id: &str| id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !plain(message) {
        return None;
    }
    let path = format!("/api/session/{session}/message/{message}");
    let found = &http.call("GET", &path, None, CALL_WAIT).ok()?["data"];
    let file = match at.split_once('.') {
        Some((part, nth)) => {
            let part = &found["content"][part.parse::<usize>().ok()?];
            &part["state"]["content"][nth.parse::<usize>().ok()?]
        }
        None => &found["files"][at.parse::<usize>().ok()?],
    };
    let mime = file["mime"].as_str()?.to_string();
    // 用户附的，内容就在里面；工具结果里的是网址：`data:…;base64,…`，或者另外存着的 `media:<摘要>`
    let data = match file["data"].as_str() {
        Some(data) => data.to_string(),
        None => match file["uri"].as_str()?.split_once(";base64,") {
            Some((_, data)) => data.to_string(),
            None => {
                let hash = file["uri"].as_str()?.strip_prefix("media:")?;
                let hash = hash.rsplit([':', '/']).next().filter(|hash| plain(hash))?;
                let path = format!("/api/experimental/media/{hash}");
                fr_core::b64::encode(&http.bytes(&path, CALL_WAIT)?)
            }
        },
    };
    Some(ImageData { mime, data })
}

fn error_text(error: &Value) -> String {
    (error["message"].as_str())
        .or_else(|| error["data"]["message"].as_str())
        .or_else(|| error.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| match error.is_null() {
            true => String::new(),
            false => error.to_string(),
        })
}

fn content_text(content: &Value) -> String {
    (content.as_array().into_iter().flatten())
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn tail(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut from = text.len() - max;
    while !text.is_char_boundary(from) {
        from += 1;
    }
    text[from..].to_string()
}

/// 消息里的一次调用 `part` 要做什么，不带结果。
pub fn call_body(part: &Value) -> Body {
    let name = part["name"].as_str().unwrap_or_default();
    tool_body(name, &part["state"]["input"])
}

/// 一次工具调用 → 条目（照它的名字和参数）。
fn tool_body(name: &str, input: &Value) -> Body {
    let arg = |key: &str| input[key].as_str().unwrap_or_default().to_string();
    let path = || {
        (input["filePath"].as_str())
            .or_else(|| input["path"].as_str())
            .unwrap_or_default()
            .to_string()
    };
    let tool = |class: ToolClass, target: String, detail: String| Body::Tool {
        class,
        name: name.to_string(),
        target,
        detail,
        input: String::new(),
        output: String::new(),
        images: Vec::new(),
        sub: None,
    };
    match name {
        "bash" | "shell" => Body::Command {
            command: arg("command"),
            cwd: arg("workdir"),
            detail: arg("description"),
            output: String::new(),
            exit: None,
            background: false,
        },
        "edit" => Body::Edit {
            files: vec![FileEdit::new(
                path(),
                EditOp::Update,
                vec![fr_core::agent::replace_hunk(
                    input["oldString"].as_str().unwrap_or_default(),
                    input["newString"].as_str().unwrap_or_default(),
                )],
            )],
            output: String::new(),
        },
        "write" => Body::Edit {
            files: vec![FileEdit::new(
                path(),
                EditOp::Add,
                fr_core::agent::whole_file(input["content"].as_str().unwrap_or_default()),
            )],
            output: String::new(),
        },
        "patch" | "apply_patch" => Body::Edit {
            files: fr_core::agent::parse_apply_patch(
                input["patchText"].as_str().unwrap_or_default(),
            ),
            output: String::new(),
        },
        "multiedit" => Body::Edit {
            files: vec![FileEdit::new(path(), EditOp::Update, Vec::new())],
            output: String::new(),
        },
        "read" => {
            let lines = match (input["offset"].as_u64(), input["limit"].as_u64()) {
                (Some(offset), Some(limit)) => format!("{offset}-{}", offset + limit),
                _ => String::new(),
            };
            tool(ToolClass::Read, path(), lines)
        }
        "glob" => tool(ToolClass::List, arg("pattern"), arg("path")),
        "list" | "ls" => tool(ToolClass::List, path(), String::new()),
        "grep" => tool(ToolClass::Search, arg("pattern"), arg("path")),
        "websearch" => tool(ToolClass::Web, arg("query"), String::new()),
        "webfetch" => tool(ToolClass::Fetch, arg("url"), String::new()),
        "subagent" => tool(ToolClass::Agent, arg("description"), arg("agent")),
        "task" => tool(ToolClass::Agent, arg("description"), arg("subagent_type")),
        "todowrite" => Body::Todo {
            todos: (input["todos"].as_array().into_iter().flatten())
                .map(|todo| Todo {
                    text: todo["content"].as_str().unwrap_or_default().to_string(),
                    state: match todo["status"].as_str() {
                        Some("completed") => TodoState::Done,
                        Some("in_progress") => TodoState::Active,
                        _ => TodoState::Pending,
                    },
                })
                .collect(),
        },
        _ => Body::Tool {
            class: match name.contains('_') && !name.starts_with("todo") {
                true => ToolClass::Mcp,
                false => ToolClass::Other,
            },
            name: name.to_string(),
            target: (input.as_object())
                .and_then(|map| map.values().find_map(|v| v.as_str()))
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect(),
            detail: String::new(),
            input: match input.as_object().is_some_and(|map| !map.is_empty()) {
                true => serde_json::to_string_pretty(input).unwrap_or_default(),
                false => String::new(),
            },
            output: String::new(),
            images: Vec::new(),
            sub: None,
        },
    }
}

/// 结果放进那一条：命令的输出、改文件的对比（`metadata.files`、`metadata.diff`）。
fn apply_result(body: &mut Body, text: &str, metadata: &Value, failed: bool) {
    match body {
        Body::Command { output, exit, .. } => {
            let out = metadata["output"].as_str().unwrap_or(text);
            *output = tail(out.trim_end(), OUTPUT_MAX);
            *exit = metadata["exit"].as_i64().map(|code| code as i32);
        }
        Body::Edit { files, output } => {
            if failed {
                *output = tail(text, OUTPUT_MAX);
                return;
            }
            // 补丁：一个文件一段 `patch`
            if let Some(list) = metadata["files"].as_array().filter(|list| !list.is_empty()) {
                *files = (list.iter())
                    .map(|file| {
                        let op = match file["status"].as_str() {
                            Some("added") => EditOp::Add,
                            Some("deleted") => EditOp::Delete,
                            Some("moved" | "renamed") => EditOp::Move,
                            _ => EditOp::Update,
                        };
                        let hunks =
                            fr_core::agent::parse_hunks(file["patch"].as_str().unwrap_or_default());
                        FileEdit::new(file["file"].as_str().unwrap_or_default(), op, hunks)
                    })
                    .collect();
                return;
            }
            if let Some(diff) = metadata["diff"].as_str().filter(|diff| !diff.is_empty()) {
                let hunks = fr_core::agent::parse_hunks(diff);
                match files.first_mut() {
                    Some(file) => {
                        let op = file.op;
                        *file = FileEdit::new(file.path.clone(), op, hunks);
                    }
                    None => files.push(FileEdit::new(
                        metadata["filepath"].as_str().unwrap_or_default(),
                        EditOp::Update,
                        hunks,
                    )),
                }
            }
            if metadata["exists"].as_bool() == Some(true)
                && let Some(file) = files.first_mut()
                && file.op == EditOp::Add
            {
                file.op = EditOp::Update;
            }
        }
        Body::Tool { class, output, .. } => {
            *output = match (class, failed) {
                (ToolClass::Read, false) => String::new(),
                _ => tail(text, OUTPUT_MAX),
            };
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::Fake;
    use fr_core::agent::TurnEnd;
    use serde_json::json;

    #[test]
    fn 自己写的提示带着两种语言() {
        let mut maker = Maker::default();
        let at = json!({"created": 1_000_000});
        maker.message(&json!({"id": "m1", "type": "synthetic", "time": at,
            "metadata": {"source": "subagent", "childID": "ses_child"}}));
        for (id, status) in [("m2", "completed"), ("m3", "failed")] {
            let note = json!({"id": id, "type": "compaction", "status": status, "time": at});
            maker.message(&note);
        }
        let notes: Vec<_> = (maker.items.iter())
            .filter_map(|rec| match &rec.item.body {
                Body::Notice {
                    text,
                    text_en,
                    warn,
                } => Some((text.as_str(), text_en.as_str(), *warn)),
                _ => None,
            })
            .collect();
        let wanted = [
            ("后台任务有了结果", "A background task has a result", false),
            ("对话已压缩", "Conversation compacted", false),
            ("压缩对话失败", "Failed to compact the conversation", true),
        ];
        assert_eq!(notes, wanted);
    }

    #[test]
    fn 派给子任务的话_不带服务加的那一行() {
        let mut maker = Maker::default();
        maker.message(
            &json!({"id": "m1", "type": "user", "time": {"created": 1_000_000},
            "text": "You are a subagent spawned by another session.\n看看改了什么\n第二行"}),
        );
        let Body::User { text, .. } = &maker.items[0].item.body else {
            panic!("{:?}", maker.items[0].item);
        };
        assert_eq!(text, "看看改了什么\n第二行");
    }

    #[test]
    fn 消息变成条目_一轮从用户的话到_idle() {
        let messages = [
            json!({"id": "m1", "type": "user", "text": "跑一下", "time": {"created": 1_000_000}}),
            json!({"id": "m2", "type": "assistant", "agent": "build", "time": {"created": 1_000_100},
            "content": [
                {"type": "reasoning", "text": "想一想", "time": {"created": 1_000_200, "completed": 1_000_300}},
                {"type": "tool", "id": "call_1", "name": "shell",
                 "state": {"status": "completed", "input": {"command": "echo hi", "workdir": "/w"},
                           "content": [{"type": "text", "text": "hi\n"}], "metadata": {"exit": 0}},
                 "time": {"created": 1_000_400, "completed": 1_000_900}},
            ]}),
            json!({"id": "m3", "type": "assistant", "agent": "build", "time": {"created": 1_001_000},
            "content": [
                {"type": "tool", "id": "call_2", "name": "patch",
                 "state": {"status": "completed", "input": {"patchText": "*** Begin Patch\n*** Add File: a.txt\n+hi\n*** End Patch\n"},
                           "content": [{"type": "text", "text": "Success"}],
                           "metadata": {"files": [{"file": "a.txt", "status": "added", "patch": "@@ -0,0 +1 @@\n+hi\n"}]}},
                 "time": {"created": 1_001_100, "completed": 1_001_200}},
                {"type": "tool", "id": "call_3", "name": "shell",
                 "state": {"status": "running", "input": {"command": "sleep 9"}},
                 "time": {"created": 1_001_300}},
                {"type": "text", "text": "好了。"},
            ]}),
            json!({"id": "m4", "type": "idle", "outcome": "interrupted", "time": {"created": 1_003_000}}),
            json!({"id": "m5", "type": "model-switched", "time": {"created": 1_003_500}}),
            json!({"id": "m6", "type": "user", "text": "再来", "time": {"created": 1_004_000}}),
        ];
        let mut maker = Maker::default();
        for message in &messages {
            maker.message(message);
        }
        let kinds: Vec<String> = (maker.items.iter())
            .map(|rec| {
                let value = serde_json::to_value(&rec.item).unwrap();
                format!(
                    "{}:{}",
                    value["kind"].as_str().unwrap(),
                    value["status"].as_str().unwrap()
                )
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "user:done",
                "reasoning:done",
                "command:done",
                "edit:done",
                "command:running",
                "assistant:done",
                "turn:done",
                "user:done"
            ]
        );
        let first = maker.items[0].item.turn;
        assert!(first > 0 && maker.items[..7].iter().all(|rec| rec.item.turn == first));
        assert!(maker.items[7].item.turn > first, "第二轮的轮号更大");
        assert!(maker.open);
        assert!(matches!(&maker.items[2].item.body,
            Body::Command { command, output, exit: Some(0), .. } if command == "echo hi" && output == "hi"));
        assert!(matches!(&maker.items[3].item.body,
            Body::Edit { files, .. } if files.len() == 1 && files[0].path == "a.txt" && files[0].op == EditOp::Add));
        assert!(matches!(
            &maker.items[6].item.body,
            Body::Turn {
                ms: 3000,
                outcome: TurnEnd::Stopped
            }
        ));
        assert_eq!(maker.items[6].item.id, "m4");
        assert_eq!(maker.items[2].item.id, "call_1");
    }

    #[test]
    fn 人用感叹号运行的命令自成一轮_干活时的算这一轮() {
        let shell = |id: &str, at: u64, more: Value| {
            let mut message =
                json!({"id": id, "type": "shell", "command": "ls", "time": {"created": at}});
            for (key, value) in more.as_object().unwrap() {
                message[key] = value.clone();
            }
            message
        };
        let exited = |at: u64, end: u64, code: i32| {
            json!({"time": {"created": at, "completed": end}, "status": "exited", "exit": code,
                "output": {"output": "a.txt\n"}})
        };
        let mut maker = Maker::default();
        maker.message(&shell("m1", 1_000_000, exited(1_000_000, 1_000_300, 2)));
        maker.message(
            &json!({"id": "m2", "type": "user", "text": "看看", "time": {"created": 1_001_000}}),
        );
        maker.message(&shell("m3", 1_002_000, exited(1_002_000, 1_002_100, 0)));
        maker.message(&json!({"id": "m4", "type": "idle", "outcome": "succeeded", "time": {"created": 1_003_000}}));
        maker.message(&shell("m5", 1_004_000, json!({"status": "running"})));
        let shown: Vec<_> = (maker.items.iter())
            .map(|rec| match &rec.item.body {
                Body::User { text, .. } => format!("说 {text}"),
                Body::Command { output, exit, .. } => {
                    format!("跑 {output} {exit:?} {:?}", rec.item.status)
                }
                Body::Turn { ms, .. } => format!("完 {ms}"),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            shown,
            [
                "说 !ls",
                "跑 a.txt Some(2) Failed",
                "完 300",
                "说 看看",
                "说 !ls",
                "跑 a.txt Some(0) Done",
                "完 2000",
                "说 !ls",
                "跑  None Running",
            ]
        );
        assert!(maker.open);
        let ids: std::collections::HashSet<&str> =
            maker.items.iter().map(|rec| rec.item.id.as_str()).collect();
        assert_eq!(ids.len(), maker.items.len());
    }

    #[test]
    fn 失败的一轮写出原因_回答里写过的不重复() {
        let failed = |id: &str, at: u64, error: Value| json!({"id": id, "type": "idle", "outcome": "failed", "error": error, "time": {"created": at}});
        let user = |id: &str, at: u64| json!({"id": id, "type": "user", "text": "跑一下", "time": {"created": at}});
        let no_route = json!({"type": "provider.no-route", "message": "No route for model"});
        let no_auth = json!({"type": "provider.auth", "message": "Not logged in"});
        let mut maker = Maker::default();
        for message in [
            // 没问到模型：没有回答
            user("m1", 1_000_000),
            failed("m2", 1_001_000, no_route),
            // 问到了、回答里带着错误
            user("m3", 1_002_000),
            json!({"id": "m4", "type": "assistant", "content": [], "error": no_auth.clone(), "time": {"created": 1_002_500}}),
            failed("m5", 1_003_000, no_auth),
        ] {
            maker.message(&message);
        }
        let said: Vec<(&str, &str)> = (maker.items.iter())
            .map(|rec| match &rec.item.body {
                Body::Error { text, .. } => (rec.item.id.as_str(), text.as_str()),
                Body::Turn { outcome, .. } => {
                    assert_eq!(*outcome, TurnEnd::Failed);
                    (rec.item.id.as_str(), "")
                }
                _ => (rec.item.id.as_str(), "话"),
            })
            .collect();
        assert_eq!(
            said,
            [
                ("m1", "话"),
                ("m2:e", "No route for model"),
                ("m2", ""),
                ("m3", "话"),
                ("m4:e", "Not logged in"),
                ("m5", ""),
            ]
        );
    }

    #[test]
    fn 没选过模型的_照最近一次回答用的() {
        let used = |id: &str| json!({"type": "assistant", "model": {"id": id, "providerID": "p"}});
        let messages = [used("old"), used("new"), json!({"type": "idle"})];
        let model = |info: Value| info_of(&info, &messages, 1).model;
        assert_eq!(model(json!({})).as_deref(), Some("p/new"));
        let picked = json!({"model": {"id": "picked", "providerID": "q"}});
        assert_eq!(model(picked).as_deref(), Some("q/picked"));
        assert_eq!(info_of(&json!({}), &[], 0).model, None);
    }

    #[test]
    fn 附的图_工具看的图_照编号取() {
        let uri =
            |data: &str| json!({"type": "file", "mime": "image/png", "uri": data, "name": null});
        let user = json!({"id": "m1", "type": "user", "text": "看", "time": {"created": 1_000_000},
            "files": [{"mime": "text/plain", "data": "eA==", "source": {"type": "inline"}},
                {"mime": "image/jpeg", "data": "QUJD", "source": {"type": "inline"}, "name": "a.jpg"}]});
        let hash = "ab".repeat(32);
        let reply = json!({"id": "m2", "type": "assistant", "time": {"created": 1_000_100},
            "content": [{"type": "text", "text": "看到了"},
                {"type": "tool", "id": "call_1", "name": "read",
                 "state": {"status": "completed", "input": {"filePath": "/w/a.png"},
                    "content": [{"type": "text", "text": "ok"}, uri("data:image/png;base64,REVG"),
                        uri(&format!("media:{hash}"))]}}]});
        let mut maker = Maker::default();
        maker.message(&user);
        maker.message(&reply);
        let images: Vec<(String, String)> = (maker.items.iter())
            .flat_map(|rec| match &rec.item.body {
                Body::User { images, .. } | Body::Tool { images, .. } => images.clone(),
                _ => Vec::new(),
            })
            .map(|image| (image.id, image.name))
            .collect();
        let want = [("m1#1", "a.jpg"), ("m2#1.1", ""), ("m2#1.2", "")];
        assert_eq!(images, want.map(|(id, name)| (id.into(), name.into())));

        let http = answering(move |path| {
            let one = |message: &Value| json!({ "data": message }).to_string();
            match path {
                "/api/session/ses_1/message/m1" => one(&user),
                "/api/session/ses_1/message/m2" => one(&reply),
                path if path.ends_with(&format!("/media/{hash}")) => "raw".into(),
                other => panic!("{other}"),
            }
        });
        let get = |id: &str| image(&http, "ses_1", id).map(|found| (found.mime, found.data));
        let found = |mime: &str, data: &str| Some((mime.to_string(), data.to_string()));
        assert_eq!(get("m1#1"), found("image/jpeg", "QUJD"));
        assert_eq!(get("m2#1.1"), found("image/png", "REVG"));
        assert_eq!(get("m2#1.2"), found("image/png", "cmF3"));
        for none in ["m1#9", "m2#1", "m2#0.0", "../m1#1", "m1", ""] {
            assert_eq!(get(none), None, "{none}");
        }
    }

    /// 照 `answer`（问的地址 → 正文）回答的服务。
    fn answering(answer: impl Fn(&str) -> String + Send + 'static) -> Http {
        use std::io::{BufRead as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let http = Http::new(listener.local_addr().unwrap().port(), "u", "p");
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = std::io::BufReader::new(stream.try_clone().unwrap()).lines();
                let first = lines.next().unwrap().unwrap();
                while (lines.next()).is_some_and(|line| line.is_ok_and(|line| !line.is_empty())) {}
                let body = answer(first.split(' ').nth(1).unwrap());
                let head = "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: ";
                write!(stream, "{head}{}\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        http
    }

    /// 只答子会话 `ses_child` 的消息（新的在前），数问了几次。
    fn serve(messages: Value) -> (Http, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = asked.clone();
        let http = answering(move |path| {
            assert!(path.starts_with("/api/session/ses_child/message"));
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            json!({ "data": messages, "cursor": {} }).to_string()
        });
        (http, asked)
    }

    #[test]
    fn 子任务的各步挂到起它的调用上() {
        let task = |state: Value| {
            let mut maker = Maker::default();
            maker.message(
                &json!({"id": "m1", "type": "assistant", "time": {"created": 1_000_000},
                "content": [{"type": "tool", "id": "call_1", "name": "task", "state": state,
                             "time": {"created": 1_000_100}}]}),
            );
            maker
        };
        let input = json!({"description": "查调用方", "subagent_type": "explore", "prompt": "…"});
        let metadata = json!({"parentSessionId": "ses_main", "sessionId": "ses_child"});
        let steps = json!([
            {"type": "assistant", "finish": "stop", "content": [{"type": "text", "text": "共 3 处"}]},
            {"type": "assistant", "finish": "tool-calls", "content": [
                {"type": "text", "text": "先搜"},
                {"type": "tool", "id": "s1", "name": "grep", "time": {"created": 5, "completed": 9},
                 "state": {"status": "completed", "input": {"pattern": "login", "path": "src"},
                           "content": [{"type": "text", "text": "很长的结果"}]}},
                {"type": "tool", "id": "s2", "name": "bash", "time": {"created": 10},
                 "state": {"status": "running", "input": {"command": "ls\ncat x"}}}]},
            {"type": "user", "text": "查调用方"},
        ]);
        let (http, asked) = serve(steps);
        let books = Books::new(1);
        let shown = |maker: Maker| {
            let (at, child, running) = maker.children[0].clone();
            let mut rec = maker.items[at].clone();
            let rounds = maker.returned.get(&child).copied().unwrap_or(0);
            attach_sub(&http, &books, &mut rec, (child, rounds), running);
            match rec.item.body {
                Body::Tool { sub, output, .. } => (sub.unwrap(), output),
                other => panic!("{other:?}"),
            }
        };

        // 还在做：每次重读，不写报告
        let state = json!({"status": "running", "input": input, "metadata": metadata});
        let (sub, output) = shown(task(state));
        assert_eq!((sub.total, output.as_str()), (2, ""));
        assert!(matches!(&sub.steps[0].body,
            Body::Tool { class: ToolClass::Search, target, output, .. } if target == "login" && output.is_empty()));
        assert!(matches!(&sub.steps[1].body, Body::Command { command, .. } if command == "ls"));

        // 做完了：结果去掉外面包着的，读一次就记着
        let state = json!({"status": "completed", "input": input, "metadata": metadata,
            "content": [{"type": "text", "text": "<task id=\"ses_child\" state=\"completed\">\n<task_result>\n一共 3 处\n</task_result>\n</task>"}]});
        for _ in 0..2 {
            let (sub, output) = shown(task(state.clone()));
            assert_eq!((sub.total, output.as_str()), (2, "一共 3 处"));
            assert_eq!(sub.steps[1].status, ItemStatus::Stopped);
        }
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 2);

        // 起在后台的：调用的结果是给模型看的话，换成子任务最后说的
        let mut metadata = metadata;
        metadata["background"] = json!(true);
        let state = json!({"status": "completed", "input": input, "metadata": metadata,
            "content": [{"type": "text", "text": "The task is working in the background."}]});
        assert_eq!(shown(task(state)).1, "共 3 处");

        // 2.5.1：叫 `subagent`，都起在后台；做完一轮来一条消息，又做完一轮就重读
        let started = json!({"id": "m1", "type": "assistant", "time": {"created": 1_000_000},
            "content": [{"type": "tool", "id": "call_2", "name": "subagent", "time": {"created": 1_000_100},
                "state": {"status": "completed",
                    "input": {"agent": "explore", "description": "查调用方", "prompt": "…"},
                    "content": [{"type": "text", "text": "The subagent is working in the background"}],
                    "metadata": {"sessionID": "ses_child", "status": "running"}}}]});
        let back = json!({"id": "m3", "type": "synthetic", "time": {"created": 1_009_000},
            "metadata": {"source": "subagent", "childID": "ses_child", "state": "completed"},
            "description": "查调用方", "text": "<background-result kind=\"subagent\">…"});
        let idle = json!({"id": "m2", "type": "idle", "outcome": "succeeded", "time": {"created": 1_001_000}});
        let before = asked.load(std::sync::atomic::Ordering::SeqCst);
        for rounds in [1, 1, 2] {
            let mut maker = Maker::default();
            maker.message(&started);
            maker.message(&idle);
            (0..rounds).for_each(|_| maker.message(&back));
            assert_eq!(maker.items.len(), 2, "都在派它的那一条上，不另写一行");
            assert!(maker.turn > maker.items[0].item.turn, "另起一轮");
            assert!(matches!(&maker.items[0].item.body,
                Body::Tool { class: ToolClass::Agent, target, detail, .. }
                    if target == "查调用方" && detail == "explore"));
            assert_eq!(shown(maker).1, "共 3 处");
        }
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), before + 2);
    }

    #[test]
    fn 条目变了才加版本号() {
        let books = Books::new(7);
        let rec = |text: &str| RecItem {
            rev: 1,
            item: Item {
                id: "a".into(),
                turn: 1,
                at: 0,
                end: None,
                status: ItemStatus::Done,
                body: Body::Assistant { text: text.into() },
            },
            stop: None,
        };
        let mut items = [rec("好")];
        books.stamp("ses_1", &mut items);
        assert_eq!(items[0].rev, 1);
        books.stamp("ses_1", &mut items);
        assert_eq!(items[0].rev, 1);
        let mut items = [rec("好了")];
        books.stamp("ses_1", &mut items);
        assert_eq!(items[0].rev, 2);
        let one = books.generation("ses_1");
        assert!(one.starts_with("ses_1@7."));
        // 忘掉以后版本号重新数，代也换
        books.forget("ses_1");
        assert_ne!(books.generation("ses_1"), one);
    }

    fn said(n: usize) -> [Value; 3] {
        let at = |more: usize| json!({"created": 1_000_000 + n * 10_000 + more});
        [
            json!({"id": format!("u{n}"), "type": "user", "text": format!("第 {n} 句"), "time": at(0)}),
            json!({"id": format!("a{n}"), "type": "assistant", "time": at(100),
                "content": [{"type": "text", "text": format!("答 {n}")}]}),
            json!({"id": format!("i{n}"), "type": "idle", "outcome": "succeeded", "time": at(200)}),
        ]
    }

    const MESSAGES: &str = "/api/session/ses_1/message";

    fn look(fake: &Fake, books: &Books, mode: ReadMode, last: &Records) -> Records {
        let ask = RecordsAsk {
            mode,
            r#gen: Some(last.r#gen.clone()),
            head: Some(last.head.clone()),
            limit: 6,
            ..RecordsAsk::default()
        };
        read(&fake.http, books, "ses_1", &ask, |_| 0)
    }

    fn users(found: &Records) -> Vec<&str> {
        (found.items.iter())
            .filter_map(|rec| match &rec.item.body {
                Body::User { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn 撤销的不给_手上有的重新读() {
        let fake = Fake::new();
        let books = Books::new(1);
        let info = |revert: Value| json!({"id": "ses_1", "time": {}, "revert": revert});
        let set = |all: Vec<Value>| fake.data(MESSAGES, json!(all));
        let all: Vec<Value> = (1..=5).flat_map(said).collect();
        fake.data("/api/session/ses_1", info(Value::Null));
        set(all.clone());
        let first = look(&fake, &books, ReadMode::Open, &Records::default());
        assert_eq!(users(&first), ["第 4 句", "第 5 句"]);
        let same = look(&fake, &books, ReadMode::Tail, &first);
        assert_eq!((same.state, &same.r#gen), (RecordsState::Ok, &first.r#gen));

        // 撤到第 5 句：消息还在，只在会话上记着
        fake.data("/api/session/ses_1", info(json!({"messageID": "u5"})));
        let cut = look(&fake, &books, ReadMode::Tail, &first);
        assert_eq!(cut.state, RecordsState::Cursor);
        let again = look(&fake, &books, ReadMode::Open, &cut);
        assert_ne!(again.r#gen, first.r#gen);
        assert_eq!(users(&again).last(), Some(&"第 4 句"));
        // 再往前撤，最近一整页都是撤掉的
        fake.data("/api/session/ses_1", info(json!({"messageID": "u2"})));
        let far = look(&fake, &books, ReadMode::Open, &again);
        assert_eq!(users(&far), ["第 1 句"]);
        // 再说一句：撤掉的真的删了，接着往下
        fake.data("/api/session/ses_1", info(Value::Null));
        set(all[..3].iter().cloned().chain(said(9)).collect());
        let next = look(&fake, &books, ReadMode::Tail, &far);
        assert_eq!((next.state, &next.r#gen), (RecordsState::Ok, &far.r#gen));
        assert_eq!(users(&next).last(), Some(&"第 9 句"));
        // 全撤了
        fake.data("/api/session/ses_1", info(json!({"messageID": "u1"})));
        assert_eq!(
            look(&fake, &books, ReadMode::Tail, &next).state,
            RecordsState::Cursor
        );
        assert!(users(&look(&fake, &books, ReadMode::Open, &next)).is_empty());
    }

    /// 子任务做完了又来话：时长、步数从那句话算起；干着时来的话不算。
    #[test]
    fn 子任务最近一轮_从做完以后的那句话算起() {
        let user = |at: u64| json!({"type": "user", "text": "看看", "time": {"created": at}});
        let step = |at: u64| {
            json!({"type": "assistant", "time": {"created": at}, "content": [
                {"type": "tool", "id": format!("t{at}"), "name": "shell", "time": {"created": at},
                 "state": {"status": "running", "input": {"command": "ls"}}}]})
        };
        let mut all = vec![user(10), step(11), user(12), step(13)];
        let round = |all: &[Value]| {
            let (sub, _, ended, round) = sub_of("ses_kid", all);
            (sub.total, ended, round.at, round.steps)
        };
        assert_eq!(round(&all), (2, false, 10, 2));
        all.extend([json!({"type": "idle"}), user(50), step(51)]);
        assert_eq!(round(&all), (3, false, 50, 1));
    }

    /// 派出去的子任务还在跑，主对话接着往下走了很多：一直列着，它做完了才不列。
    #[test]
    fn 后台的子任务_派它的那条读不到了还列着_做完不列() {
        let fake = Fake::new();
        let books = Books::new(1);
        fake.data("/api/session/ses_1", json!({"id": "ses_1", "time": {}}));
        let child = |done: bool| {
            let mut all = vec![
                json!({"id": "c1", "type": "user", "text": "看看", "time": {"created": 1_020_000}}),
                json!({"id": "c2", "type": "assistant", "time": {"created": 1_020_100}, "content": [
                    {"type": "tool", "id": "t1", "name": "shell", "time": {"created": 1_020_200},
                     "state": {"status": "running", "input": {"command": "sleep 9"}}}]}),
            ];
            all.extend(done.then(|| json!({"id": "c3", "type": "idle", "outcome": "succeeded", "time": {"created": 1_900_000}})));
            fake.data("/api/session/ses_kid/message", json!(all));
        };
        child(false);
        let mut all: Vec<Value> = said(1).to_vec();
        all[1]["content"] = json!([{"type": "tool", "id": "call", "name": "subagent", "time": {"created": 1_010_100},
            "state": {"status": "completed", "input": {"description": "看改动", "prompt": "看看"},
                "content": [{"type": "text", "text": "running"}],
                "metadata": {"sessionID": "ses_kid", "background": true}}}]);
        let listed = |found: &Records| -> Vec<(String, u32)> {
            let subs = found.info.clone().unwrap().subs.unwrap();
            subs.iter()
                .map(|sub| (sub.talk.id.clone(), sub.talk.steps))
                .collect()
        };
        let kid = vec![("ses_kid".to_string(), 1)];
        fake.data(MESSAGES, json!(all));
        let mut last = look(&fake, &books, ReadMode::Open, &Records::default());
        assert_eq!(listed(&last), kid);
        // 每次多说一点，中间不断开；到最后派它的那条早就不在这一段里了
        for n in 2..=TAIL_MESSAGES * 3 / 2 {
            all.extend(said(n));
            fake.data(MESSAGES, json!(all));
            last = look(&fake, &books, ReadMode::Tail, &last);
            assert_eq!(
                (last.state, listed(&last)),
                (RecordsState::Ok, kid.clone()),
                "{n}"
            );
        }
        assert!(!users(&last).contains(&"第 1 句"));
        child(true);
        last = look(&fake, &books, ReadMode::Tail, &last);
        assert_eq!(listed(&last), []);
    }

    /// 同一个对话两个终端开着：后开的那个重新读，不动先开的手上的。
    #[test]
    fn 别处重新读_版本号不倒退() {
        let fake = Fake::new();
        let books = Books::new(1);
        fake.data("/api/session/ses_1", json!({"id": "ses_1", "time": {}}));
        let mut all: Vec<Value> = said(1).to_vec();
        let rev = |found: &Records| {
            found
                .items
                .iter()
                .find(|rec| rec.item.id.starts_with("a1"))
                .unwrap()
                .rev
        };
        fake.data(MESSAGES, json!(all));
        let first = look(&fake, &books, ReadMode::Open, &Records::default());
        all[1]["content"][0]["text"] = json!("答 1，还有");
        fake.data(MESSAGES, json!(all));
        let more = look(&fake, &books, ReadMode::Tail, &first);
        assert!(rev(&more) > rev(&first));
        let other = look(&fake, &books, ReadMode::Open, &Records::default());
        assert_eq!((rev(&other), &other.r#gen), (rev(&more), &first.r#gen));
        let still = look(&fake, &books, ReadMode::Tail, &more);
        assert_eq!((still.state, rev(&still)), (RecordsState::Ok, rev(&more)));
    }

    /// 一轮长到往前凑也凑不出开头：接着上次给它的轮号。
    #[test]
    fn 很长的一轮_轮号不变() {
        let fake = Fake::new();
        let books = Books::new(1);
        fake.data("/api/session/ses_1", json!({"id": "ses_1", "time": {}}));
        let mut all = vec![said(1)[0].clone()];
        let mut last = Records::default();
        let mut turn = 0;
        let whole = TAIL_MESSAGES * (EXTEND + 2);
        let mut step = 0;
        while all.len() < whole {
            for _ in 0..TAIL_MESSAGES / 2 {
                step += 1;
                all.push(json!({"id": format!("s{step}"), "type": "assistant",
                    "time": {"created": 1_010_100 + step * 1000}, "content": [{"type": "text", "text": "一步"}]}));
            }
            fake.data(MESSAGES, json!(all));
            let mode = if turn == 0 {
                ReadMode::Open
            } else {
                ReadMode::Tail
            };
            last = look(&fake, &books, mode, &last);
            assert_eq!(last.state, RecordsState::Ok);
            assert!(last.open_turn);
            if turn == 0 {
                turn = last.items[0].item.turn;
            }
            assert!(last.items.iter().all(|rec| rec.item.turn == turn), "{step}");
        }
        assert!(users(&last).is_empty(), "开头已经够不着了");
    }

    #[test]
    fn 导出的只给自己看_撤掉的不给_旧的删掉() {
        let fake = Fake::new();
        let info = json!({"id": "ses_1", "revert": {"messageID": "u2"}});
        fake.data("/api/session/ses_1", info);
        fake.data(MESSAGES, json!((1..=2).flat_map(said).collect::<Vec<_>>()));
        let dir = std::env::temp_dir().join(format!("opencode-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, hours) in [("old.json", 25), ("new.json", 1)] {
            let file = std::fs::File::create(dir.join(name)).unwrap();
            let age = std::time::Duration::from_secs(hours * 3600);
            (file.set_modified(std::time::SystemTime::now() - age)).unwrap();
        }
        let to = dir.join("one.json");
        export(&fake.http, "ses_1", &to).unwrap();
        let whole: Value = serde_json::from_slice(&std::fs::read(&to).unwrap()).unwrap();
        let ids: Vec<&str> = (whole["messages"].as_array().unwrap().iter())
            .map(|one| one["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["u1", "a1", "i1"]);
        assert!(!dir.join("old.json").exists() && dir.join("new.json").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&to).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
