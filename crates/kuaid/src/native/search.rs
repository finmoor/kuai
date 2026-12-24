//! 搜对话（`session.search`，形状见 [`fr_core::talk_search`]）：几家程序一起问，合起来新的在前。
//!
//! 各家自己从新往旧搜，一次搜一小段时间，说搜到了哪（`until`）。比各家搜到的地方都新的才给出去：不然后
//! 面的页会插到前面来。搜到了、还不能给的留着，下一页接着用。没赶上的那家不等它，它的晚一页给。
//!
//! 搜到哪了记在这里，`cursor` 只写着是哪一次、第几页、给到了哪个时刻。这边忘了的（久没人要、kuaid
//! 重起过）从那个时刻重新搜。

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::program::Program;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::talk_search::{Ask, Found, HITS, Role, Talk, Word};
use fr_plugin::manifest::{By, Group, Os};
use fr_plugin::proto::{Ctx, Matched, SearchAsk, Searched};
use fr_plugin::rpc::RpcError;

use super::{Native, caller, ctx_of};
use crate::sync::LockExt as _;

/// 一家一次搜这么久就先回
const SLICE: Duration = Duration::from_millis(900);
/// 一页最多等这么久
const WAIT: Duration = Duration::from_secs(2);
/// 一页几个对话：没说时、最多
const LIMIT: (usize, usize) = (20, 100);
/// 没人接着要，记这么久；最多记几次搜索
const KEEP: Duration = Duration::from_secs(300);
const KEPT: usize = 16;
/// 一家最多看几套配置
const CONFIGS: usize = 30;
const TITLE: usize = 200;

/// 记着的各次搜索。
#[derive(Default)]
pub struct Searches {
    going: Mutex<HashMap<u64, Arc<Going>>>,
    made: AtomicU64,
}

/// 一次搜索。
struct Going {
    query: String,
    programs: Vec<String>,
    /// 一次只翻一页
    turn: Mutex<Turn>,
    routes: Mutex<Vec<Route>>,
    came: Condvar,
}

struct Turn {
    /// 下一页是第几页
    page: u64,
    /// 刚给出去的一页：同一页再要一次的（断线重来）照给
    last: Option<Found>,
    used: Instant,
}

/// 一家程序搜到了哪。
struct Route {
    program: Program,
    ctxs: Vec<Ctx>,
    state: At,
    /// 比它旧的还没搜；None：还没开始
    before: Option<u64>,
    /// 搜到了、还没给出去的
    kept: Vec<Talk>,
}

#[derive(Debug, Clone, PartialEq)]
enum At {
    Idle,
    Asking,
    Done,
    Failed(String),
}

impl Route {
    fn over(&self) -> bool {
        matches!(self.state, At::Done | At::Failed(_))
    }
}

/// `cursor` 里写的。
#[derive(Debug, Clone, Copy, PartialEq)]
struct Cursor {
    search: u64,
    page: u64,
    /// 给到了哪个时刻；None：一条也没给
    given: Option<u64>,
}

impl Cursor {
    fn write(self) -> String {
        let given = self.given.map_or(String::new(), |at| at.to_string());
        format!("{:x}.{}.{given}", self.search, self.page)
    }

    fn read(text: &str) -> Option<Cursor> {
        let mut parts = text.splitn(3, '.');
        Some(Cursor {
            search: u64::from_str_radix(parts.next()?, 16).ok()?,
            page: parts.next()?.parse().ok()?,
            given: match parts.next()? {
                "" => None,
                at => Some(at.parse().ok()?),
            },
        })
    }
}

impl Native {
    /// `session.search`。`commands`：这家程序的各个预设怎么起（配置目录写在里面）；`fill` 给要发出去的
    /// 各个对话补上现在的样子。
    pub fn search(
        &self,
        ask: &Ask,
        commands: impl Fn(Program) -> Vec<String>,
        fill: impl Fn(&mut Vec<Talk>),
    ) -> Result<Found> {
        let word = Word::new(&ask.query)
            .ok_or_else(|| ApiError::new(ErrorCode::BadRequest, tr("请输入要搜索的内容")))?;
        let programs: Vec<Program> = Program::all()
            .filter(|program| self.searches(program.id))
            .collect();
        let cursor = match ask.cursor.as_deref() {
            Some(text) => Some(Cursor::read(text).ok_or_else(|| {
                ApiError::new(ErrorCode::BadRequest, tr("搜索已失效，请重新搜索"))
            })?),
            None => None,
        };
        let known = cursor.and_then(|cursor| {
            let going = self.0.searches.going.locked().get(&cursor.search)?.clone();
            let same = going.query == ask.query && going.programs == ask.programs;
            same.then_some((cursor.search, going))
        });
        let (id, going) = known.unwrap_or_else(|| {
            let wanted = |program: &&Program| {
                ask.programs.is_empty() || ask.programs.iter().any(|id| id == program.id)
            };
            let route = |program: &Program| Route {
                program: *program,
                ctxs: ctxs(*program, commands(*program)),
                state: At::Idle,
                before: cursor.and_then(|cursor| cursor.given),
                kept: Vec::new(),
            };
            let going = Going {
                query: ask.query.clone(),
                programs: ask.programs.clone(),
                turn: Mutex::new(Turn {
                    page: cursor.map_or(0, |cursor| cursor.page),
                    last: None,
                    used: Instant::now(),
                }),
                routes: Mutex::new(programs.iter().filter(wanted).map(route).collect()),
                came: Condvar::new(),
            };
            self.0.searches.add(going)
        });
        let mut turn = going.turn.locked();
        turn.used = Instant::now();
        let mut found = match (cursor, &turn.last) {
            (Some(cursor), Some(last)) if cursor.page + 1 == turn.page => last.clone(),
            (Some(cursor), _) if cursor.page != turn.page => {
                return Err(
                    ApiError::new(ErrorCode::BadRequest, tr("搜索已失效，请重新搜索")).into(),
                );
            }
            _ => {
                let limit = match ask.limit {
                    0 => LIMIT.0,
                    limit => limit.min(LIMIT.1),
                };
                let given = cursor.and_then(|cursor| cursor.given);
                let (mut found, given) = self.page_of(&going, &word, limit, given);
                turn.page += 1;
                found.cursor = given.map(|given| {
                    let page = turn.page;
                    let cursor = Cursor {
                        search: id,
                        page,
                        given,
                    };
                    cursor.write()
                });
                found.programs = programs.iter().map(|one| one.id.to_string()).collect();
                turn.last = Some(found.clone());
                found
            }
        };
        drop(turn);
        if found.cursor.is_none() {
            self.0.searches.going.locked().remove(&id);
        }
        fill(&mut found.talks);
        Ok(found)
    }

    /// 有没有插件搜得了 `program` 这家的对话。
    fn searches(&self, program: &str) -> bool {
        (self.0.plugins.pick(program, Group::Session, None)).is_some_and(|manifest| {
            manifest.does(Group::Session, "sessions.search", None, Os::here()) == By::Plugin
        })
    }

    /// 下一页，和给到了哪个时刻（搜完了、都给了的是 None）。
    fn page_of(
        &self,
        going: &Arc<Going>,
        word: &Word,
        limit: usize,
        given: Option<u64>,
    ) -> (Found, Option<Option<u64>>) {
        let until = Instant::now() + WAIT;
        let caller = caller::current();
        let mut routes = going.routes.locked();
        for (nth, route) in routes.iter_mut().enumerate() {
            // 手上的够一页的不用急
            if route.state != At::Idle || route.kept.len() >= limit {
                continue;
            }
            route.state = At::Asking;
            let ask = SearchAsk {
                ctxs: route.ctxs.clone(),
                query: going.query.clone(),
                limit,
                before: route.before,
                ms: SLICE.as_millis() as u64,
            };
            let (native, going, word) = (Native(self.0.clone()), going.clone(), word.clone());
            let (program, caller) = (route.program, caller.clone());
            let lang = fr_core::i18n::lang();
            std::thread::spawn(move || {
                let _lang = fr_core::i18n::scoped(Some(lang));
                let _caller = caller::scoped(caller);
                let searched = (native.session_plugin(program.id))
                    .map_err(|err| RpcError::other(format!("{err:#}")))
                    .and_then(|plugin| plugin.call("sessions.search", &ask));
                let mut routes = going.routes.locked();
                routes[nth].take(searched, &word, ask.before);
                drop(routes);
                going.came.notify_all();
            });
        }
        let stopped = || caller.as_ref().is_some_and(caller::Caller::stopped);
        while routes.iter().any(|route| route.state == At::Asking) && !stopped() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            // 隔一会儿看一次取消了没有
            let nap = left.min(Duration::from_millis(100));
            let woken = going.came.wait_timeout(routes, nap);
            routes = woken.unwrap_or_else(|e| e.into_inner()).0;
        }
        // 比它新的各家都搜过了。没赶上的不算；都没赶上的先给手上的
        let edge = (routes.iter())
            .filter(|route| route.state == At::Idle)
            .map(|route| route.before.unwrap_or(u64::MAX))
            .max()
            .unwrap_or(0);
        let mut talks: Vec<Talk> = Vec::new();
        for route in routes.iter_mut() {
            let (now, later) = (std::mem::take(&mut route.kept).into_iter())
                .partition(|talk: &Talk| talk.updated >= edge);
            talks.extend::<Vec<_>>(now);
            route.kept = later;
        }
        talks.sort_by(|a, b| (b.updated, &a.conversation).cmp(&(a.updated, &b.conversation)));
        for talk in talks.split_off(talks.len().min(limit)) {
            let mut of = routes.iter_mut();
            if let Some(route) = of.find(|route| route.program.id == talk.program) {
                route.kept.push(talk);
            }
        }
        let left = (routes.iter()).any(|route| !route.over() || !route.kept.is_empty());
        let given = (talks
            .last()
            .map(|talk| talk.updated)
            .into_iter()
            .chain(given))
        .min();
        let failed = (routes.iter())
            .filter_map(|route| match &route.state {
                At::Failed(why) => Some((route.program.id.to_string(), why.clone())),
                _ => None,
            })
            .collect();
        let found = Found {
            talks,
            failed,
            ..Found::default()
        };
        (found, left.then_some(given))
    }
}

impl Searches {
    fn add(&self, going: Going) -> (u64, Arc<Going>) {
        // 重起以后不和原来的撞上：从现在的时刻数起
        let now = || {
            let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
            since.map_or(1, |since| since.as_millis() as u64)
        };
        let _ = (self.made).compare_exchange(0, now(), Ordering::Relaxed, Ordering::Relaxed);
        let id = self.made.fetch_add(1, Ordering::Relaxed);
        let going = Arc::new(going);
        let mut kept = self.going.locked();
        let used = |going: &Going| {
            going
                .turn
                .try_lock()
                .map_or(Instant::now(), |turn| turn.used)
        };
        kept.retain(|_, going| used(going).elapsed() < KEEP);
        while kept.len() >= KEPT
            && let Some(oldest) =
                (kept.iter().min_by_key(|(_, going)| used(going))).map(|(id, _)| *id)
        {
            kept.remove(&oldest);
        }
        kept.insert(id, going.clone());
        (id, going)
    }
}

impl Route {
    /// 这家答了：搜到的收下。`asked` 是要的时候从哪个时刻往前。
    fn take(&mut self, searched: Result<Searched, RpcError>, word: &Word, asked: Option<u64>) {
        let searched = match searched {
            Ok(searched) => searched,
            // 这一页不要了：下回从原处接着
            Err(err) if err.is(RpcError::CANCELLED) => return self.state = At::Idle,
            Err(err) => return self.state = At::Failed(err.said()),
        };
        let fresh = |talk: &Matched| asked.is_none_or(|before| talk.updated < before);
        let program = self.program;
        (self.kept).extend(
            (searched.sessions.into_iter())
                .filter(fresh)
                .filter_map(|one| tidy(program, word, one)),
        );
        self.state = match searched.until {
            // 没往前走的当搜完了：不然转不完
            Some(until) if asked.is_none_or(|before| until < before) => {
                self.before = Some(until);
                At::Idle
            }
            _ => At::Done,
        };
    }
}

/// 插件给的收拾一遍：片段截成一行；一条真命中的也没有的不要。问的是哪家，对话就算哪家的：写成短名、别家的，
/// 点开时找不到人读。
fn tidy(program: Program, word: &Word, mut one: Matched) -> Option<Talk> {
    one.reference.program = program.id.to_string();
    let mut hits = one.hits;
    hits.retain(|hit| word.is_in(&hit.text));
    let more = one.more + hits.len().saturating_sub(HITS);
    hits.truncate(HITS);
    for hit in &mut hits {
        hit.text = match hit.role {
            Role::User => word.around(&hit.text),
            Role::Assistant => word.around(&word.plain(&hit.text)),
        };
    }
    let title = one.title.split_whitespace().collect::<Vec<_>>().join(" ");
    (!hits.is_empty()).then(|| Talk {
        program: program.id.to_string(),
        conversation: one.reference.conversation.clone(),
        cwd: one.reference.origin.cwd.clone(),
        title: title.chars().take(TITLE).collect(),
        updated: one.updated,
        hits,
        more,
        reference: serde_json::to_value(&one.reference).unwrap_or_default(),
        ..Talk::default()
    })
}

/// 常驻进程自己的环境里设了配置目录的，默认就是它（同 [`crate::homes::default_dir`]）。
pub(super) fn inherited(program: Program) -> BTreeMap<String, String> {
    (program.config_env.into_iter())
        .filter_map(|name| Some((name.to_string(), std::env::var(name).ok()?)))
        .collect()
}

/// 这家程序的几套配置：默认的，和各个预设的。
fn ctxs(program: Program, commands: Vec<String>) -> Vec<Ctx> {
    let home = fr_core::dir::home();
    let inherited = inherited(program);
    let mut ctxs = vec![Ctx {
        env: inherited.clone(),
        ..ctx_of(program.id, &home)
    }];
    for command in commands {
        let mut env = inherited.clone();
        env.extend(crate::launch_env::lift(&command));
        let ctx = Ctx {
            argv: fr_core::task::argv(&command),
            env,
            command,
            ..ctx_of(program.id, &home)
        };
        // 没指定配置目录的几个预设是一样的
        let same = |other: &Ctx| other.env == ctx.env && other.argv.get(1..) == ctx.argv.get(1..);
        if !ctxs.iter().any(same) && ctxs.len() < CONFIGS {
            ctxs.push(ctx);
        }
    }
    ctxs
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::talk_search::Hit;
    use fr_plugin::proto::Ref;

    #[test]
    fn 游标() {
        for given in [None, Some(1_797_757_200_123)] {
            let cursor = Cursor {
                search: 0x1a2b,
                page: 3,
                given,
            };
            assert_eq!(Cursor::read(&cursor.write()), Some(cursor));
        }
        assert_eq!(Cursor::read("x"), None);
        assert_eq!(Cursor::read("1.2.x"), None);
    }

    fn matched(id: &str, updated: u64, text: &str) -> Matched {
        Matched {
            reference: Ref {
                program: "aide".into(),
                conversation: id.into(),
                ..Ref::default()
            },
            title: "登录\n 重试 ".into(),
            updated,
            hits: vec![Hit {
                item: "u1".into(),
                role: Role::User,
                text: text.into(),
            }],
            more: 0,
        }
    }

    #[test]
    fn 收下一家答的() {
        let word = Word::new("重试").unwrap();
        let mut route = Route {
            program: Program::CLAUDE,
            ctxs: Vec::new(),
            state: At::Asking,
            before: None,
            kept: Vec::new(),
        };
        let answer = |sessions, until| Ok(Searched { sessions, until });
        let list = vec![matched("a", 90, "失败\n重试"), matched("b", 80, "没有")];
        route.take(answer(list, Some(80)), &word, None);
        assert_eq!((route.state.clone(), route.before), (At::Idle, Some(80)));
        assert_eq!(route.kept.len(), 1);
        assert_eq!(route.kept[0].title, "登录 重试");
        // 写成短名的（`aide`）换成问的那家：点开时照它找人读
        assert_eq!(route.kept[0].reference["program"], Program::CLAUDE.id);
        assert_eq!(route.kept[0].hits[0].text, "失败 重试");
        // 要过的又给了一遍的不收；没往前走的当搜完了
        route.take(
            answer(vec![matched("a", 90, "重试")], Some(80)),
            &word,
            Some(80),
        );
        assert_eq!((route.state.clone(), route.kept.len()), (At::Done, 1));
        route.take(Err(RpcError::cancelled()), &word, Some(80));
        assert_eq!(route.state, At::Idle);
        route.take(Err(RpcError::other("坏了")), &word, Some(80));
        assert_eq!(route.state, At::Failed("坏了".into()));
    }
}
