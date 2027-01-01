//! 派出去的子会话（[`Info::subs`]）自己的那个对话：边做边推（`chat.watch` 带着 `sub`）。记录由读主对话的那个插件读
//! （[`RecordsAsk::sub`]）；程序等着的提问是整个终端的，照主对话的推。

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use fr_core::agent::{
    Ask, Body, Event, History, Info, Item, ItemStatus, SNAPSHOT_ITEMS, SideCan, Snapshot, Status,
};
use fr_core::i18n::tr;
use fr_core::protocol::{ApiError, ErrorCode, Response};
use fr_plugin::manifest::Group;
use fr_plugin::proto::{ImageAsk, ImageData, ReadMode, RecInfo, Records, RecordsAsk, RecordsState};
use fr_plugin::rpc::RpcError;
use serde_json::json;

use super::super::images;
use super::{FAR, Talk, Watcher, events_chunk, listed_model, now_ms};
use crate::out::Outbox;

/// 隔这么久看一次有没有新的
const EVERY: Duration = Duration::from_millis(700);

/// 各个子会话往前翻的位置：这一代、第几条以前的从哪接着读。
pub(super) type Pages = HashMap<String, (String, Vec<(usize, String)>)>;

/// 一个看着的人看到哪了。
#[derive(Default)]
struct Side {
    r#gen: Option<String>,
    tail: String,
    revs: HashMap<String, u64>,
    rec: RecInfo,
    info: Info,
    /// 最近一次派话给它是什么时候
    since: Option<u64>,
    /// 给出去时还在做的几条
    going: Vec<Item>,
    /// 说给它的几句，认排着的话交没交出去
    said: Vec<Item>,
    /// 给出去的提问
    asks: Vec<Ask>,
}

impl Side {
    /// 会话停了：还在做的都停下。
    fn halt(&mut self) -> Vec<Event> {
        let mut events: Vec<Event> = (self.going.drain(..))
            .map(|mut item| {
                item.status = ItemStatus::Stopped;
                Event::Item(Box::new(item))
            })
            .collect();
        events.extend(
            self.asks
                .drain(..)
                .map(|ask| Event::Answered { id: ask.id }),
        );
        let over = Info {
            status: Status::Idle,
            turn: None,
            side: None,
            queued: Vec::new(),
            ..self.info.clone()
        };
        if over != self.info {
            self.info = over;
            events.push(Event::Info(Box::new(self.info.clone())));
        }
        events
    }
}

impl Talk {
    /// `chat.watch` 带着 `sub`：先推整份，之后推改动；这次运行结束时流结束。
    pub fn watch_side(self: &Arc<Self>, conn: u64, request: u64, sub: &str, out: &Outbox) {
        self.core().sides.push(Watcher {
            conn,
            request,
            out: out.clone(),
        });
        let (talk, sub, out) = (Arc::downgrade(self), sub.to_string(), out.clone());
        std::thread::spawn(move || {
            let mut side = Side::default();
            let end = |error: Option<RpcError>| {
                let error = error.map(|err| ApiError::new(ErrorCode::Failed, err.said()));
                let done = Response {
                    id: request,
                    result: error.is_none().then(|| json!({})),
                    error,
                    ..Default::default()
                };
                out.push(&done, &[]);
            };
            loop {
                let talk = talk.upgrade();
                let Some(talk) = talk.filter(|talk| !talk.stop.load(Ordering::Relaxed)) else {
                    let events = side.halt();
                    if !events.is_empty() {
                        out.push(&events_chunk(request, &events), &[]);
                    }
                    return end(None);
                };
                let watched = (talk.core().sides.iter())
                    .any(|one| one.conn == conn && one.request == request);
                if !watched || out.is_closed() {
                    return;
                }
                match talk.side_read(&sub, &mut side) {
                    Ok(events) if events.is_empty() => {}
                    Ok(events) => drop(out.push(&events_chunk(request, &events), &[])),
                    // 看着的时候读不出的，过一会儿再来
                    Err(err) if side.r#gen.is_none() => {
                        (talk.core().sides)
                            .retain(|one| one.conn != conn || one.request != request);
                        return end(Some(err));
                    }
                    Err(_) => {}
                }
                drop(talk);
                std::thread::sleep(EVERY);
            }
        });
    }

    /// 读一次，给变了的。
    fn side_read(&self, sub: &str, side: &mut Side) -> Result<Vec<Event>, RpcError> {
        let ask = RecordsAsk {
            at: Some(self.at(&self.core(), Group::Session)),
            sub: sub.to_string(),
            mode: match side.r#gen {
                Some(_) => ReadMode::Tail,
                None => ReadMode::Open,
            },
            r#gen: side.r#gen.clone(),
            tail: side.r#gen.as_ref().map(|_| side.tail.clone()),
            limit: SNAPSHOT_ITEMS,
            ..RecordsAsk::default()
        };
        let records: Records = self.reader()?.call("records.read", &ask)?;
        match records.state {
            RecordsState::Ok => {}
            RecordsState::Busy => return Ok(Vec::new()),
            RecordsState::Cursor => {
                *side = Side::default();
                return Ok(Vec::new());
            }
            RecordsState::Gone => return Err(gone()),
        }
        let opening = side.r#gen.is_none();
        // 换了一代：下一次整份重读
        if !opening && side.r#gen.as_deref() != Some(records.r#gen.as_str()) {
            *side = Side::default();
            return Ok(Vec::new());
        }
        side.r#gen = Some(records.r#gen.clone());
        side.tail = records.tail;
        if let Some(rec) = records.info {
            side.rec = rec;
        }
        let mut items = Vec::new();
        for mut rec in records.items {
            images::shown(&mut rec.item);
            if matches!(rec.item.body, Body::User { .. }) {
                side.since = Some(rec.item.at);
            }
            let known = side.revs.insert(rec.item.id.clone(), rec.rev);
            if known.is_none_or(|known| known < rec.rev) {
                if known.is_none() && matches!(rec.item.body, Body::User { .. }) {
                    side.said.push(rec.item.clone());
                }
                items.push(rec.item);
            }
        }
        let rec = side.rec.clone();
        let mut core = self.core();
        // 上次运行没做完就停了的，记录里也没写完
        let live = core.state.info.subs.iter().any(|one| one.id == sub);
        let running = records.open_turn && live;
        if opening && !running {
            for item in items.iter_mut().filter(|item| item.running()) {
                item.status = ItemStatus::Stopped;
            }
        }
        for item in &items {
            side.going.retain(|one| one.id != item.id);
            if item.running() {
                side.going.push(item.clone());
            }
        }
        let last = side.said.last().map(|item| item.id.clone());
        let queued = {
            let (queue, known) = core.side_said.entry(sub.to_string()).or_default();
            if let Some(last) = last {
                *known = last;
            }
            queue.now(running, &side.said, None, 0, Instant::now())
        };
        let say = self.does_for_subs(&core, "act.send");
        let can = live.then(|| SideCan {
            say,
            stop: running && self.does_for_subs(&core, "act.interrupt"),
            why: match say {
                true => String::new(),
                false => tr("子任务只接受主对话的指令").into(),
            },
        });
        let info = Info {
            queued,
            side: can,
            agent: self.program,
            status: match running {
                true => Status::Running,
                false => Status::Idle,
            },
            cwd: rec.cwd.unwrap_or_else(|| core.state.info.cwd.clone()),
            model: listed_model(&core.state.caps, &rec.model.unwrap_or_default()),
            effort: rec.effort.unwrap_or_default(),
            turn: side.since.filter(|_| running),
            ..Info::default()
        };
        let moved = info != side.info;
        side.info = info.clone();
        let asks = match live {
            // 问了没停下来等的是主对话的
            true => (core.state.asks.iter())
                .filter(|ask| !ask.later)
                .cloned()
                .collect(),
            false => Vec::new(),
        };
        let before = std::mem::replace(&mut side.asks, asks.clone());
        if opening {
            let first = if records.more_before { FAR } else { 0 };
            let pages = Vec::from_iter(records.more_before.then_some((FAR, records.head)));
            (core.side_pages).insert(sub.to_string(), (records.r#gen, pages));
            let snapshot = Snapshot {
                info,
                items,
                first,
                asks,
                now: now_ms(),
                ..Snapshot::default()
            };
            return Ok(vec![Event::Snapshot(Box::new(snapshot))]);
        }
        let mut events: Vec<Event> = (items.into_iter())
            .map(|item| Event::Item(Box::new(item)))
            .collect();
        events.extend(moved.then(|| Event::Info(Box::new(info))));
        let gone = |ask: &&Ask| !asks.iter().any(|one| one.id == ask.id);
        events
            .extend((before.iter().filter(gone)).map(|ask| Event::Answered { id: ask.id.clone() }));
        events.extend(
            (asks.iter().filter(|ask| !before.contains(ask)))
                .map(|ask| Event::Ask(Box::new(ask.clone()))),
        );
        Ok(events)
    }

    /// `chat.history` 带着 `sub`：更早的一页。
    pub fn side_history(
        &self,
        sub: &str,
        before: usize,
        limit: usize,
    ) -> Result<History, RpcError> {
        let (r#gen, head) = {
            let core = self.core();
            let page = (core.side_pages.get(sub)).and_then(|(r#gen, pages)| {
                let (_, head) = pages.iter().find(|(number, _)| *number == before)?;
                Some((r#gen.clone(), head.clone()))
            });
            page.ok_or_else(stale)?
        };
        let ask = RecordsAsk {
            at: Some(self.at(&self.core(), Group::Session)),
            sub: sub.to_string(),
            mode: ReadMode::Before,
            r#gen: Some(r#gen.clone()),
            head: Some(head),
            limit: limit.clamp(1, 500),
            ..RecordsAsk::default()
        };
        let records: Records = self.reader()?.call("records.read", &ask)?;
        if records.state != RecordsState::Ok || records.r#gen != r#gen {
            return Err(stale());
        }
        let mut items: Vec<Item> = records.items.into_iter().map(|rec| rec.item).collect();
        items.iter_mut().for_each(images::shown);
        let first = match records.more_before {
            true => before.saturating_sub(items.len().max(1)),
            false => 0,
        };
        let mut core = self.core();
        if let Some((_, pages)) = (core.side_pages.get_mut(sub))
            .filter(|(now, pages)| *now == r#gen && !pages.iter().any(|(at, _)| *at == first))
        {
            pages.push((first, records.head));
        }
        Ok(History { items, first })
    }

    /// 子会话里的一张图。
    pub fn side_image(&self, sub: &str, id: &str) -> Result<ImageData, RpcError> {
        let ask = ImageAsk {
            at: Some(self.at(&self.core(), Group::Session)),
            reference: None,
            sub: sub.to_string(),
            id: id.to_string(),
        };
        self.reader()?.call("records.image", &ask)
    }
}

fn gone() -> RpcError {
    RpcError::other("没有这个子会话的记录").en("This subagent has no record")
}

fn stale() -> RpcError {
    RpcError::stale("对话已经变了，请重新打开").en("The conversation has changed. Open it again")
}
