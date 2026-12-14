//! 订阅（`events.subscribe`，格式见 `fr_core::events`）：主机状态、定时任务、归档、会话四个主题。
//!
//! 各模块改了自己的东西以后，持着自己的锁调 [`Events::publish`]：这里和上一份比出改动、记修订号、
//! 推给订阅的。登记订阅也由模块持着锁调 [`Events::join`]，快照和之后的改动不漏、不乱序。锁的先后
//! 一律是模块的锁在外、这里的锁在里。
//!
//! 每个主题留最近 [`KEEP`] 次改动，带 `since` 重连的补发；补发不了的推快照。对方收得慢、上一条还
//! 没发出去又有改动时，那一条换成最新的快照（见 `Outbox::push_change`）。

use crate::sync::LockExt as _;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use fr_core::events::{Event, Topic};
use fr_core::protocol::{ApiError, Response};
use serde_json::{Value, json};

use crate::out::{Key, Outbox};

/// 每个主题留这么多次改动，给带 `since` 重连的补发。
const KEEP: usize = 256;

/// 一个对象：种类、编号、内容。`mark` 是判断变没变看的（会话只看列表上显示的几样）；空着看
/// `data`。
pub struct Item {
    pub kind: &'static str,
    pub id: String,
    pub data: Value,
    pub mark: Option<String>,
}

/// 一个主题现在的样子。
pub enum Now {
    /// `state`：整份；`via` 是改之前的那份和这次执行的改动。订阅的手上的正是改之前的那份才推改动，
    /// 不然（文件被别处改过）推快照
    State {
        store: Value,
        via: Option<(Value, Value)>,
    },
    /// 别的主题：全部对象，按顺序
    Items(Vec<Item>),
}

/// 上一份：算改动、给跟不上的推快照用。
#[derive(Default)]
enum Last {
    #[default]
    Empty,
    State(Value),
    Items(Vec<Kept>),
}

/// 记着的一个对象。
struct Kept {
    kind: &'static str,
    id: String,
    mark: String,
    data: Value,
}

/// 一次改动：推出去的内容，或者「只能给快照」。
#[derive(Clone)]
enum Change {
    Delta {
        changes: Value,
        order: BTreeMap<String, Vec<String>>,
    },
    Reset,
}

#[derive(Default)]
struct Feed {
    rev: u64,
    recent: VecDeque<(u64, Change)>,
    last: Last,
}

impl Feed {
    /// 照 `now` 换掉上一份，返回改动；没变是 None。
    fn advance(&mut self, now: Now) -> Option<Change> {
        let change = match (now, &self.last) {
            (Now::State { store, via }, Last::State(old)) => {
                if *old == store {
                    return None;
                }
                let change = match via {
                    Some((base, ops)) if base == *old => Change::Delta {
                        changes: json!({ "ops": ops }),
                        order: BTreeMap::new(),
                    },
                    _ => Change::Reset,
                };
                self.last = Last::State(store);
                change
            }
            (Now::State { store, .. }, _) => {
                self.last = Last::State(store);
                Change::Reset
            }
            (Now::Items(items), last) => {
                let empty = Vec::new();
                let old = match last {
                    Last::Items(old) => old,
                    _ => &empty,
                };
                let kept: Vec<Kept> = items.into_iter().map(keep).collect();
                let (changes, order) = diff(old, &kept);
                // 没变的也换成新的：`mark` 不看的那几样（会话的 `idle_ms`）快照里要新的
                self.last = Last::Items(kept);
                if changes.is_empty() && order.is_empty() {
                    return None;
                }
                Change::Delta {
                    changes: Value::Array(changes),
                    order,
                }
            }
        };
        self.rev += 1;
        self.recent.push_back((self.rev, change.clone()));
        if self.recent.len() > KEEP {
            self.recent.pop_front();
        }
        Some(change)
    }

    /// 现在的快照（上一份）。
    fn snapshot(&self, topic: Topic) -> Event {
        let snapshot = match &self.last {
            Last::Empty => match topic {
                Topic::State => Value::Null,
                _ => json!([]),
            },
            Last::State(store) => store.clone(),
            Last::Items(kept) => Value::Array(
                kept.iter()
                    .map(|k| json!({ "kind": k.kind, "id": k.id, "data": k.data }))
                    .collect(),
            ),
        };
        Event {
            topic,
            rev: self.rev,
            snapshot: Some(snapshot),
            changes: None,
            order: BTreeMap::new(),
        }
    }

    /// `since` 以后的改动都还留着、里面没有只能给快照的：按顺序返回。
    fn since(&self, since: u64) -> Option<Vec<(u64, Change)>> {
        if since > self.rev {
            return None;
        }
        if since == self.rev {
            return Some(Vec::new());
        }
        let first = self.recent.front()?.0;
        if first > since + 1 {
            return None;
        }
        let missed: Vec<(u64, Change)> = (self.recent.iter())
            .filter(|(rev, _)| *rev > since)
            .cloned()
            .collect();
        missed
            .iter()
            .all(|(_, change)| matches!(change, Change::Delta { .. }))
            .then_some(missed)
    }
}

fn keep(item: Item) -> Kept {
    let mark = item.mark.unwrap_or_else(|| item.data.to_string());
    Kept {
        kind: item.kind,
        id: item.id,
        mark,
        data: item.data,
    }
}

/// 从 `old` 到 `new` 的改动，和顺序变了的种类的新顺序。
fn diff(old: &[Kept], new: &[Kept]) -> (Vec<Value>, BTreeMap<String, Vec<String>>) {
    let before: HashMap<(&str, &str), &Kept> =
        old.iter().map(|k| ((k.kind, k.id.as_str()), k)).collect();
    let after: HashMap<(&str, &str), &Kept> =
        new.iter().map(|k| ((k.kind, k.id.as_str()), k)).collect();
    let mut changes = Vec::new();
    for k in new {
        let changed = before
            .get(&(k.kind, k.id.as_str()))
            .is_none_or(|was| was.mark != k.mark);
        if changed {
            changes.push(json!({ "kind": k.kind, "id": k.id, "data": k.data }));
        }
    }
    for k in old {
        if !after.contains_key(&(k.kind, k.id.as_str())) {
            changes.push(json!({ "kind": k.kind, "id": k.id }));
        }
    }
    let (was, now) = (by_kind(old), by_kind(new));
    let order = (now.iter())
        .filter(|(kind, list)| was.get(*kind) != Some(*list))
        .map(|(kind, list)| {
            (
                kind.to_string(),
                list.iter().map(|id| id.to_string()).collect(),
            )
        })
        .chain(
            (was.keys())
                .filter(|kind| !now.contains_key(*kind))
                .map(|kind| (kind.to_string(), Vec::new())),
        )
        .collect();
    (changes, order)
}

/// 各种对象的编号，按顺序。
fn by_kind(list: &[Kept]) -> BTreeMap<&str, Vec<&str>> {
    let mut ids: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for k in list {
        ids.entry(k.kind).or_default().push(k.id.as_str());
    }
    ids
}

/// 一路推送：主题加对象。全局的主题对象为空；`repo` 的对象是仓库的路径。
type Line = (Topic, String);

/// 一个订阅：哪个客户端的哪个请求，订了哪几路。
struct Sub {
    conn: u64,
    id: u64,
    lines: Vec<Line>,
    out: Outbox,
    /// 它不认得的程序（见 [`hide_new_agents`]）
    hidden: Vec<&'static str>,
}

struct State {
    /// 启动时刻（微秒）：全局主题的修订号从这里起
    start: u64,
    feeds: HashMap<Line, Feed>,
    subs: Vec<Sub>,
    /// 不认得某些程序的旧客户端的连接（[`Events::set_hidden`]）
    hidden: HashMap<u64, Vec<&'static str>>,
}

/// 现在（微秒）。
fn micros() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_micros() as u64)
}

impl Default for State {
    fn default() -> State {
        // 修订号从启动时刻（微秒）起算：kuaid 重启以后，客户端带来的上次的修订号对不上留着的改动，
        // 改推快照（不会误补）
        State {
            start: micros(),
            feeds: HashMap::new(),
            subs: Vec::new(),
            hidden: HashMap::new(),
        }
    }
}

impl State {
    /// 这一路的推送，没有就新建。对象的从新建的时刻起算：同一个对象去掉又重建，修订号也不重。
    fn feed<'a>(feeds: &'a mut HashMap<Line, Feed>, start: u64, line: &Line) -> &'a mut Feed {
        feeds.entry(line.clone()).or_insert_with(|| Feed {
            rev: match line.1.is_empty() {
                true => start,
                false => micros(),
            },
            ..Feed::default()
        })
    }

    /// 这一路现在是 `now`：有改动就推给订阅了它的。
    fn advance(&mut self, line: &Line, now: Now) {
        let State {
            start, feeds, subs, ..
        } = self;
        let feed = State::feed(feeds, *start, line);
        let Some(change) = feed.advance(now) else {
            return;
        };
        subs.retain(|sub| !sub.out.is_closed());
        if !subs.iter().any(|sub| sub.lines.contains(line)) {
            return;
        }
        let topic = line.0;
        let feed = &*feed;
        let pushed = event(topic, feed.rev, &change).unwrap_or_else(|| feed.snapshot(topic));
        for sub in subs.iter().filter(|sub| sub.lines.contains(line)) {
            let (id, hidden) = (sub.id, &sub.hidden);
            sub.out
                .push_change(key(id, topic), &frame_for(id, &pushed, hidden), || {
                    frame_for(id, &feed.snapshot(topic), hidden)
                });
        }
    }
}

#[derive(Default)]
pub struct Events(Mutex<State>);

/// 订阅 `id` 的主题 `topic` 在队列里的键：同一个订阅的同一个主题只留一条没发的。一个订阅里对象
/// 主题只有一个对象，键不会撞。
fn key(id: u64, topic: Topic) -> Key {
    let index = match topic {
        Topic::State => 0,
        Topic::Tasks => 1,
        Topic::Archives => 2,
        Topic::Sessions => 3,
        Topic::Repo => 4,
        Topic::Glance => 5,
    };
    (id, index)
}

/// 旧的 Kuai 不认识后加的程序（2.4 以前的不认识 Antigravity，握手时没报认得哪些的不认识通用的
/// ACP 程序）：
/// 会话、归档里有一条 `agent: "agy"`，整份列表就读不了。给它们的不带这几条（顺序里留着的编号它找不到
/// 对象，跳过）。`hidden`：它不认得的（[`fr_core::agent::Agent::hidden_for`]）。
fn hide_new_agents(event: &Event, hidden: &[&str]) -> Event {
    let mut event = event.clone();
    // 会话的在 `agent.agent`，归档的在 `agent`
    let known = |item: &Value| {
        let new = |path| {
            (item.pointer(path).and_then(Value::as_str))
                .is_some_and(|agent| hidden.contains(&agent))
        };
        !new("/data/agent") && !new("/data/agent/agent")
    };
    for list in [&mut event.snapshot, &mut event.changes]
        .into_iter()
        .flatten()
    {
        if let Value::Array(items) = list {
            items.retain(known);
        }
    }
    event
}

/// 给订阅 `id` 的一条；`hidden`：它不认得的程序。
fn frame_for(id: u64, event: &Event, hidden: &[&str]) -> Response {
    match !hidden.is_empty()
        && matches!(
            event.topic,
            Topic::Sessions | Topic::Glance | Topic::Archives
        ) {
        true => frame(id, &hide_new_agents(event, hidden)),
        false => frame(id, event),
    }
}

fn frame(id: u64, event: &Event) -> Response {
    Response {
        id,
        chunk: true,
        result: serde_json::to_value(event).ok(),
        ..Default::default()
    }
}

fn event(topic: Topic, rev: u64, change: &Change) -> Option<Event> {
    match change {
        Change::Delta { changes, order } => Some(Event {
            topic,
            rev,
            snapshot: None,
            changes: Some(changes.clone()),
            order: order.clone(),
        }),
        Change::Reset => None,
    }
}

impl Events {
    /// 主题 `topic` 现在是 `now`：比出改动推给订阅的。模块持着自己的锁调用。
    pub fn publish(&self, topic: Topic, now: Now) {
        self.publish_at(topic, "", now);
    }

    /// 对象主题：`object` 这一路现在是 `now`。
    pub fn publish_at(&self, topic: Topic, object: &str, now: Now) {
        let line = (topic, object.to_string());
        self.0.locked().advance(&line, now);
    }

    /// 客户端 `conn` 的请求 `id` 订阅主题 `topic`，`now` 是现在的样子：推快照，或者补发 `since`
    /// 以后的改动。模块持着自己的锁调用。
    pub fn join(
        &self,
        conn: u64,
        id: u64,
        out: &Outbox,
        topic: Topic,
        now: Now,
        since: Option<u64>,
    ) {
        self.join_at(conn, id, out, (topic, ""), now, since);
    }

    /// 同 [`Events::join`]，订的是对象主题的一路（`(主题, 对象)`）。
    pub fn join_at(
        &self,
        conn: u64,
        id: u64,
        out: &Outbox,
        (topic, object): (Topic, &str),
        now: Now,
        since: Option<u64>,
    ) {
        let line = (topic, object.to_string());
        let mut state = self.0.locked();
        // 先照现在的算一次：没人订阅时不一定跟着（会话列表没人订阅就不盯），上一份可能旧了。已经
        // 订阅的收到这次改动，新来的从这里接上
        state.advance(&line, now);
        let hidden = state.hidden.get(&conn).cloned().unwrap_or_default();
        let State {
            start, feeds, subs, ..
        } = &mut *state;
        let feed = &*State::feed(feeds, *start, &line);
        match since.and_then(|since| feed.since(since)) {
            Some(missed) => {
                let count = missed.len();
                for (n, (rev, change)) in missed.iter().enumerate() {
                    let Some(event) = event(topic, *rev, change) else {
                        continue;
                    };
                    // 只有最后一条带键：之后的改动来时它被换成快照，前面的照常发
                    match n + 1 == count {
                        true => {
                            out.push_change(key(id, topic), &frame_for(id, &event, &hidden), || {
                                frame_for(id, &feed.snapshot(topic), &hidden)
                            })
                        }
                        false => out.push(&frame_for(id, &event, &hidden), &[]),
                    }
                }
            }
            None => {
                let snapshot = feed.snapshot(topic);
                out.push_change(key(id, topic), &frame_for(id, &snapshot, &hidden), || {
                    frame_for(id, &feed.snapshot(topic), &hidden)
                });
            }
        }
        match subs.iter_mut().find(|sub| sub.conn == conn && sub.id == id) {
            Some(sub) if !sub.lines.contains(&line) => sub.lines.push(line),
            Some(_) => {}
            None => subs.push(Sub {
                conn,
                id,
                lines: vec![line],
                out: out.clone(),
                hidden,
            }),
        }
    }

    /// 客户端 `conn` 不认得的程序（见 [`hide_new_agents`]）：握手时设。
    pub fn set_hidden(&self, conn: u64, hidden: Vec<&'static str>) {
        let mut state = self.0.locked();
        match hidden.is_empty() {
            true => state.hidden.remove(&conn),
            false => state.hidden.insert(conn, hidden),
        };
    }

    /// 客户端 `conn` 不认得的程序（会话、归档的整份列表也不给它这几条）。
    pub fn hidden(&self, conn: u64) -> Vec<&'static str> {
        self.0
            .locked()
            .hidden
            .get(&conn)
            .cloned()
            .unwrap_or_default()
    }

    /// 不订阅了：`id` 为 None 是这个客户端的全部（断开了）。
    pub fn leave(&self, conn: u64, id: Option<u64>) {
        let mut state = self.0.locked();
        state
            .subs
            .retain(|sub| !(sub.conn == conn && id.is_none_or(|id| id == sub.id)));
        if id.is_none() {
            state.hidden.remove(&conn);
        }
    }

    /// 有人订阅这个主题（会话列表没人订阅就不盯）。
    pub fn wanted(&self, topic: Topic) -> bool {
        let mut state = self.0.locked();
        state.subs.retain(|sub| !sub.out.is_closed());
        (state.subs.iter()).any(|sub| sub.lines.iter().any(|line| line.0 == topic))
    }

    /// 有人订阅对象主题的这一路。
    pub fn wanted_at(&self, topic: Topic, object: &str) -> bool {
        let mut state = self.0.locked();
        state.subs.retain(|sub| !sub.out.is_closed());
        (state.subs.iter())
            .any(|sub| (sub.lines.iter()).any(|line| line.0 == topic && line.1 == object))
    }

    /// 对象没了（仓库不再盯）：去掉这一路记着的东西。再订阅时从新的修订号起。
    pub fn forget(&self, topic: Topic, object: &str) {
        let line = (topic, object.to_string());
        self.0.locked().feeds.remove(&line);
    }

    /// 对象自己没了（仓库目录删了、换了）：订阅它的各回 `error` 结束，去掉记着的东西。对象主题的
    /// 订阅只订一路，整个订阅结束。
    pub fn close_at(&self, topic: Topic, object: &str, error: &ApiError) {
        let line = (topic, object.to_string());
        let mut state = self.0.locked();
        state.feeds.remove(&line);
        state.subs.retain(|sub| {
            if !sub.lines.contains(&line) {
                return true;
            }
            let ended = Response {
                id: sub.id,
                error: Some(error.clone()),
                ..Default::default()
            };
            sub.out.push(&ended, &[]);
            false
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, PipeReader};
    use std::time::Duration;

    use fr_core::protocol;

    fn item(kind: &'static str, id: &str, n: i64) -> Item {
        Item {
            kind,
            id: id.into(),
            data: json!({ "n": n }),
            mark: None,
        }
    }

    /// 一个客户端：推来的按顺序读。
    struct Client {
        out: Outbox,
        reader: BufReader<PipeReader>,
    }

    fn client() -> Client {
        let (reader, writer) = std::io::pipe().unwrap();
        Client {
            out: Outbox::new(writer),
            reader: BufReader::new(reader),
        }
    }

    impl Client {
        /// 下一条（关了以后是 None）。读到了，它就不在队列里了：之后的改动不会把它换成快照。
        fn next(&mut self) -> Option<Event> {
            let (response, _) = protocol::read_message::<_, Response>(&mut self.reader).unwrap()?;
            assert!(response.chunk);
            Some(serde_json::from_value(response.result.unwrap()).unwrap())
        }

        /// 关掉，确认没有别的了。
        fn finish(mut self) {
            self.out.drain(Duration::from_secs(5));
            self.out.close();
            assert_eq!(self.next(), None);
        }
    }

    #[test]
    fn 旧版客户端收不到_antigravity_的会话和归档() {
        let session = |id: &str, agent: &str| Item {
            kind: "session",
            id: id.into(),
            data: json!({ "agent": { "agent": agent, "status": "idle" } }),
            mark: None,
        };
        let archive = |id: &str, agent: &str| Item {
            kind: "archive",
            id: id.into(),
            data: json!({ "agent": agent }),
            mark: None,
        };
        let ids = |list: Option<Value>| -> Vec<String> {
            (list.unwrap().as_array().unwrap().iter())
                .map(|item| item["id"].as_str().unwrap().to_string())
                .collect()
        };
        let events = Events::default();
        let (mut old, mut new) = (client(), client());
        events.set_hidden(1, fr_core::agent::Agent::unknown_to("kuai/2.3.0"));
        let now = || Now::Items(vec![session("s1", "claude"), session("s2", "agy")]);
        events.join(1, 7, &old.out, Topic::Sessions, now(), None);
        events.join(2, 7, &new.out, Topic::Sessions, now(), None);
        assert_eq!(ids(old.next().unwrap().snapshot), ["s1"]);
        assert_eq!(ids(new.next().unwrap().snapshot), ["s1", "s2"]);
        // 改动里的也不带
        events.publish(
            Topic::Sessions,
            Now::Items(vec![session("s1", "codex"), session("s3", "agy")]),
        );
        assert_eq!(ids(old.next().unwrap().changes), ["s1", "s2"]);
        assert_eq!(ids(new.next().unwrap().changes), ["s1", "s3", "s2"]);
        // 归档的也一样
        let now = || Now::Items(vec![archive("a1", "agy"), archive("a2", "claude")]);
        events.join(1, 8, &old.out, Topic::Archives, now(), None);
        assert_eq!(ids(old.next().unwrap().snapshot), ["a2"]);
        // 断开以后同一个编号的新连接不再当旧版
        events.leave(1, None);
        events.join(1, 9, &new.out, Topic::Archives, now(), None);
        assert_eq!(ids(new.next().unwrap().snapshot), ["a1", "a2"]);
        old.finish();
        new.finish();
    }

    #[test]
    fn 没报认得哪些程序的客户端收不到通用_acp_程序的会话和归档() {
        let session = |id: &str, agent: &str| Item {
            kind: "session",
            id: id.into(),
            data: json!({ "agent": { "agent": agent, "status": "idle" } }),
            mark: None,
        };
        let archive = |id: &str, agent: &str| Item {
            kind: "archive",
            id: id.into(),
            data: json!({ "agent": agent }),
            mark: None,
        };
        let ids = |list: Option<Value>| -> Vec<String> {
            (list.unwrap().as_array().unwrap().iter())
                .map(|item| item["id"].as_str().unwrap().to_string())
                .collect()
        };
        let events = Events::default();
        let (mut old, mut new) = (client(), client());
        // 已经发布的 2.12.0 也不认得：不照版本号，照它握手时报没报
        events.set_hidden(1, fr_core::agent::Agent::unknown_to("kuai/2.12.0"));
        let known = fr_core::protocol::known_agents();
        events.set_hidden(2, fr_core::agent::Agent::hidden_for("kuai/2.12.0", &known));
        let now = || Now::Items(vec![session("s1", "agy"), session("s2", "acp")]);
        events.join(1, 7, &old.out, Topic::Sessions, now(), None);
        events.join(2, 7, &new.out, Topic::Sessions, now(), None);
        assert_eq!(ids(old.next().unwrap().snapshot), ["s1"]);
        assert_eq!(ids(new.next().unwrap().snapshot), ["s1", "s2"]);
        events.publish(
            Topic::Sessions,
            Now::Items(vec![session("s1", "codex"), session("s3", "acp")]),
        );
        // s2 去掉了：去掉的那条不带程序，照常发（它找不到，跳过）
        assert_eq!(ids(old.next().unwrap().changes), ["s1", "s2"]);
        assert_eq!(ids(new.next().unwrap().changes), ["s1", "s3", "s2"]);
        let now = || Now::Items(vec![archive("a1", "acp"), archive("a2", "agy")]);
        events.join(1, 8, &old.out, Topic::Archives, now(), None);
        assert_eq!(ids(old.next().unwrap().snapshot), ["a2"]);
        old.finish();
        new.finish();
    }
    #[test]
    fn 先推快照_之后只推变了的() {
        let events = Events::default();
        let mut client = client();
        let now = Now::Items(vec![item("run", "r1", 1), item("run", "r2", 2)]);
        events.join(1, 7, &client.out, Topic::Tasks, now, None);
        let first = client.next().unwrap();
        assert_eq!(first.snapshot.unwrap().as_array().unwrap().len(), 2);

        // r1 变了、r2 没变、多了 r3（排在前面）
        let now = || {
            vec![
                item("run", "r3", 3),
                item("run", "r1", 10),
                item("run", "r2", 2),
            ]
        };
        events.publish(Topic::Tasks, Now::Items(now()));
        let change = client.next().unwrap();
        assert_eq!(change.rev, first.rev + 1);
        let ids: Vec<String> = (change.changes.unwrap().as_array().unwrap().iter())
            .map(|c| c["id"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(ids, ["r3", "r1"]);
        assert_eq!(change.order["run"], ["r3", "r1", "r2"]);

        // 一样的不推；删掉 r2：只有删除，顺序另给
        events.publish(Topic::Tasks, Now::Items(now()));
        events.publish(
            Topic::Tasks,
            Now::Items(vec![item("run", "r3", 3), item("run", "r1", 10)]),
        );
        let gone = client.next().unwrap();
        assert_eq!(gone.rev, first.rev + 2);
        assert_eq!(
            gone.changes.unwrap(),
            json!([{ "kind": "run", "id": "r2" }])
        );
        assert_eq!(gone.order["run"], ["r3", "r1"]);

        // 不订阅了：之后的不推
        events.leave(1, Some(7));
        assert!(!events.wanted(Topic::Tasks));
        events.publish(Topic::Tasks, Now::Items(vec![]));
        client.finish();
    }

    #[test]
    fn 带上次的修订号重连_补发留着的_对不上的给快照() {
        let events = Events::default();
        let mut first = client();
        events.join(1, 1, &first.out, Topic::Archives, Now::Items(vec![]), None);
        let base = first.next().unwrap().rev;
        let archives = |n: i64| {
            Now::Items(
                (1..=n)
                    .map(|i| item("archive", &format!("a{i}"), i))
                    .collect(),
            )
        };
        for n in 1..=3 {
            events.publish(Topic::Archives, archives(n));
            assert_eq!(first.next().unwrap().rev, base + n as u64);
        }
        // 收到第 1 次以后断了：补发 2、3
        let mut back = client();
        events.join(
            2,
            1,
            &back.out,
            Topic::Archives,
            archives(3),
            Some(base + 1),
        );
        for rev in [base + 2, base + 3] {
            let missed = back.next().unwrap();
            assert_eq!((missed.rev, missed.changes.is_some()), (rev, true));
        }
        back.finish();
        // kuaid 重启过：带来的比留着的旧，或者（钟往回拨过）比现在的新，都给快照
        for since in [base - 5, base + 99] {
            let mut fresh = client();
            events.join(3, 1, &fresh.out, Topic::Archives, archives(3), Some(since));
            let got = fresh.next().unwrap();
            assert_eq!((got.rev, got.snapshot.is_some()), (base + 3, true));
            fresh.finish();
        }
        first.finish();
    }

    #[test]
    fn 主机状态_照手上的改推改动_不然推快照() {
        let events = Events::default();
        let mut first = client();
        let store = |n: u64| json!({ "version": n });
        let now = Now::State {
            store: store(1),
            via: None,
        };
        events.join(1, 1, &first.out, Topic::State, now, None);
        assert_eq!(first.next().unwrap().snapshot, Some(store(1)));
        let ops = json!([{ "op": "add_repo", "path": "/srv/demo" }]);
        let changed = Now::State {
            store: store(2),
            via: Some((store(1), ops.clone())),
        };
        events.publish(Topic::State, changed);
        let delta = first.next().unwrap();
        assert_eq!(delta.changes, Some(json!({ "ops": ops })));
        // 改之前的不是手上的那份（文件被别处改过）
        let elsewhere = Now::State {
            store: store(6),
            via: Some((store(5), ops.clone())),
        };
        events.publish(Topic::State, elsewhere);
        let reset = first.next().unwrap();
        assert_eq!((reset.rev, reset.snapshot), (delta.rev + 1, Some(store(6))));
        // 没变的不推
        let same = Now::State {
            store: store(6),
            via: None,
        };
        events.publish(Topic::State, same);
        first.finish();
        // 停在改动那一次的重连：中间有只能给快照的，给快照
        let mut back = client();
        let now = Now::State {
            store: store(6),
            via: None,
        };
        events.join(2, 1, &back.out, Topic::State, now, Some(delta.rev));
        assert_eq!(back.next().unwrap().snapshot, Some(store(6)));
        back.finish();
    }

    #[test]
    fn 没人订阅时变了_重连的补上_订阅着的也收到() {
        let session = |id: &str, title: &str, idle: u64| Item {
            kind: "session",
            id: id.into(),
            data: json!({ "title": title, "idle_ms": idle }),
            mark: Some(title.into()),
        };
        let events = Events::default();
        let mut a = client();
        let now = Now::Items(vec![session("s1", "a", 5)]);
        events.join(1, 1, &a.out, Topic::Sessions, now, None);
        let seen = a.next().unwrap().rev;
        events.leave(1, None);
        a.finish();

        // 没人订阅时不盯，多了 s2 没推过：带着修订号重连时补上
        let mut b = client();
        let now = Now::Items(vec![session("s1", "a", 5), session("s2", "b", 5)]);
        events.join(2, 1, &b.out, Topic::Sessions, now, Some(seen));
        let missed = b.next().unwrap();
        assert_eq!(missed.rev, seen + 1);
        let added =
            json!([{ "kind": "session", "id": "s2", "data": { "title": "b", "idle_ms": 5 } }]);
        assert_eq!(missed.changes.unwrap(), added);

        // 又来一个、列表又变了：订阅着的收到改动，新来的收到同一个修订号的快照
        let mut c = client();
        events.join(
            3,
            1,
            &c.out,
            Topic::Sessions,
            Now::Items(vec![session("s2", "b", 5)]),
            None,
        );
        let gone = b.next().unwrap();
        assert_eq!(gone.rev, seen + 2);
        assert_eq!(
            gone.changes.unwrap(),
            json!([{ "kind": "session", "id": "s1" }])
        );
        let snapshot = c.next().unwrap();
        assert_eq!(snapshot.rev, seen + 2);
        assert_eq!(snapshot.snapshot.unwrap().as_array().unwrap().len(), 1);

        // 只有 `mark` 不看的变了：不推，快照里是新的
        events.publish(Topic::Sessions, Now::Items(vec![session("s2", "b", 900)]));
        b.finish();
        c.finish();
        let mut d = client();
        events.join(
            4,
            1,
            &d.out,
            Topic::Sessions,
            Now::Items(vec![session("s2", "b", 900)]),
            None,
        );
        let latest = d.next().unwrap();
        assert_eq!(latest.rev, seen + 2);
        assert_eq!(latest.snapshot.unwrap()[0]["data"]["idle_ms"], 900);
        d.finish();
    }
}
