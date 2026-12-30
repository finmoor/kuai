//! 会话之间互发消息（写法见 [`fr_core::mail`]）：收、发、排队，对方答完自动送回来。几台主机的会话可以互相发。
//!
//! - **发**（[`send`]）：照会话号找到是哪台主机的哪个会话，放进发件箱（[`Kept::out`]）。
//! - **怎么过去**：连接只有一个方向（名单里有它的那台拨过去），消息两个方向都走这一条。
//!   - 名单里有收的那台：接通它，`mail.deliver`。
//!   - 它的名单里有这台：它连着时一直来取（`mail.pull`，没有的等 [`LINGER`]），消息放着等它拿。
//!   - 两边都连不到：交给连得到的别的主机转（[`Letter::path`] 记着经过了哪几台）。
//! - **收**（[`deliver`]）：放进收件箱，交给会话里的程序。它正等人确认、键盘被占着的，隔一会儿再交；休眠的恢复它。
//! - **回**：要回复的（[`Kind::Ask`]）记在 [`Kept::owed`]，对方这一轮答完（[`crate::native::Native::answered`]），最后
//!   一段回复送回去。会话结束了、被人停下的送回原因。
//! - **等着回复的**（[`Kept::awaits`]）：给对话页画在输入框上方；这期间到那台主机的连接留着，断了再连。
//! - 发件箱这几样存在 `mail.json` 里，常驻进程重启、升级后接着办。
//!
//! 谁都不用先问：连得上的主机彼此信得过。两个会话来回 [`fr_core::mail::ROUNDS`] 次、中间没有人说话的，不再往下发。

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::mail::{self, Await, Find, Found, Kind, Letter, Party, Pull, Pulled, Send, Sent};
use fr_core::plugins::MentionItem;
use fr_core::protocol::{ApiError, ErrorCode, TermInfo, is_session_dir, method as m};
use fr_core::session_no;
use fr_core::store::{Server, Store, now_ms, same_path};
use fr_core::tf;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::conn::Shared;
use crate::dial::Local;
use crate::dial::link::Link;
use crate::native::Answered;
use crate::sync::{CondvarExt as _, LockExt as _};

/// 多久看一遍
const TICK: Duration = Duration::from_secs(1);
/// 来取的没有消息时等这么久再回（比链路上请求的时限短）
const LINGER: Duration = Duration::from_secs(20);
/// 这么久以内来取过的，算连着这台
const PULLING: Duration = Duration::from_secs(60);
/// 直接送不到的，等这么久没人来取就请别的主机转
const DETOUR: Duration = Duration::from_secs(3);
/// 交不进去（程序在等人确认）、送不过去的，隔多久再试
const RETRY: [Duration; 4] = [
    Duration::from_secs(3),
    Duration::from_secs(15),
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
];
/// 这么久还没送到就算了（毫秒）
const GIVE_UP: u64 = 24 * 60 * 60 * 1000;
/// `mail.send` 等送到最多这么久，没送到的回「在等」
const SEND_WAIT: Duration = Duration::from_secs(10);
/// 交给了会话，这么久还没在对话里看到的不等了（毫秒）
const LOST: u64 = 10 * 60 * 1000;
/// `@` 候选里最多列这么多个会话
const LISTED: usize = 50;
/// 收过的记这么多条，重复送来的不再交
const SEEN: usize = 500;

/// 手上的一条。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Out {
    letter: Letter,
    /// 放进来的时刻，照这台的钟（毫秒）
    since: u64,
}

/// 存盘的。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    /// 要送去别的主机的
    out: Vec<Out>,
    /// 收到了、还没交给会话的
    inbox: Vec<Letter>,
    /// 交给了会话，等它答完送回去的；`since` 是交的时刻
    owed: Vec<Out>,
    /// 这台的会话在等的回复：`from` 是等着的会话
    awaits: Vec<Letter>,
    /// 收过的编号
    seen: VecDeque<String>,
    /// 归档以后「继续」了的会话：原来的编号 → 新会话的。写给旧会话号的交给新的
    moved: VecDeque<(String, String)>,
}

#[derive(Default)]
struct State {
    kept: Kept,
    /// 来取消息的主机：上次来的时刻、主机编号
    pulls: HashMap<String, (Instant, Vec<String>)>,
    /// 连着的各台上能收消息的会话，按机器标识
    others: HashMap<String, (Instant, Vec<Party>)>,
    /// 正在取、正在送的主机（名单里的编号）
    pulling: HashSet<String>,
    sending: HashSet<String>,
    /// 正在往里交的会话
    handing: HashSet<String>,
    /// 失败过的（主机、会话）：几次、什么时候再试
    later: HashMap<String, (usize, Instant)>,
    /// [`send`] 正等着的几条；送不到的原因放在这里给它
    asking: HashMap<String, Option<String>>,
}

impl State {
    fn due(&self, key: &str) -> bool {
        (self.later.get(key)).is_none_or(|(_, at)| Instant::now() >= *at)
    }

    fn put_off(&mut self, key: &str) {
        let (times, at) = self.later.entry(key.into()).or_insert((0, Instant::now()));
        *at = Instant::now() + RETRY[(*times).min(RETRY.len() - 1)];
        *times += 1;
    }

    fn seen(&self, id: &str) -> bool {
        self.kept.seen.iter().any(|seen| seen == id)
    }

    /// 会话 `term` 现在的编号（见 [`Kept::moved`]）。继续了几次的一次次往后找，新的都记在后面。
    fn now(&self, term: &str) -> String {
        let mut now = term;
        for (old, new) in &self.kept.moved {
            if old == now {
                now = new;
            }
        }
        now.to_string()
    }
}

#[derive(Default)]
pub struct Mail {
    state: Mutex<State>,
    /// 有新的要送、要取，或者送到了
    wake: Condvar,
    file: Mutex<Option<PathBuf>>,
}

impl Mail {
    /// 改 [`Kept`]，存盘，叫醒等着的。
    fn change<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let mut state = self.state.locked();
        let out = change(&mut state);
        while state.kept.seen.len() > SEEN {
            state.kept.seen.pop_front();
        }
        while state.kept.moved.len() > SEEN {
            state.kept.moved.pop_front();
        }
        if let Some(file) = self.file.locked().as_ref()
            && let Err(err) = crate::private::save(file, Some(&state.kept))
        {
            crate::daemon::log(&format!("Could not save messages: {err:#}"));
        }
        self.wake.notify_all();
        out
    }

    /// 归档的会话 `old` 「继续」成了 `new`。
    pub fn moved(&self, old: &str, new: &str) {
        if !old.is_empty() && old != new {
            self.change(|state| state.kept.moved.push_back((old.into(), new.into())));
        }
    }

    /// 会话 `term` 在等的回复。
    fn awaits(&self, term: &str) -> Vec<Await> {
        let state = self.state.locked();
        let queued = |id: &str| state.kept.out.iter().any(|out| out.letter.id == id);
        (state.kept.awaits.iter())
            .filter(|letter| letter.from.term == term)
            .map(|letter| Await {
                id: letter.id.clone(),
                number: letter.to.number.clone(),
                name: letter.to.name.clone(),
                host: letter.to.host.clone(),
                queued: queued(&letter.id),
                since: letter.at / 1000,
            })
            .collect()
    }

    /// 会话 `term` 在等回复，或者欠着别人的回复：先不休眠。
    pub fn busy(&self, term: &str) -> bool {
        let state = self.state.locked();
        state.kept.awaits.iter().any(|one| one.from.term == term)
            || state.kept.owed.iter().any(|one| one.letter.to.term == term)
            || state.kept.inbox.iter().any(|one| one.to.term == term)
    }
}

/// 读回存着的，起干活的线程（常驻进程启动时）。
pub fn start(shared: &Arc<Shared>) {
    let file = shared.workspaces.path().with_file_name("mail.json");
    shared.mail.state.locked().kept = crate::private::load(&file);
    *shared.mail.file.locked() = Some(file);
    let weak = Arc::downgrade(shared);
    let _ = std::thread::Builder::new()
        .name("kuaid-mail".into())
        .spawn(move || run(weak));
}

fn run(weak: Weak<Shared>) {
    while let Some(shared) = weak.upgrade() {
        step(&shared);
        let state = shared.mail.state.locked();
        let _ = shared.mail.wake.wait_timeout_locked(state, TICK);
    }
}

/// 看一遍：收件箱的交给会话，答完的送回去，发件箱的送出去，该来取的去取。
pub(crate) fn step(shared: &Arc<Shared>) {
    hand_all(shared);
    settle(shared);
    expire(shared);
    route(shared);
    fetch(shared);
    for session in shared.terms.all() {
        (shared.native).awaits(&session.id, shared.mail.awaits(&session.id));
    }
}

// ---------- 发 ----------

/// `mail.send`。
pub fn send(shared: &Arc<Shared>, ask: Send) -> Result<Sent> {
    anyhow::ensure!(!ask.text.trim().is_empty(), tr("消息为空"));
    anyhow::ensure!(ask.text.len() <= mail::MAX, tr("消息过长"));
    let from = party(shared, &ask.from)?;
    let said = shared.native.said(&ask.from);
    if mail::since_user(said.iter().map(String::as_str)) >= mail::ROUNDS {
        anyhow::bail!(ApiError::new(
            ErrorCode::Conflict,
            tf!(
                "已连续收到 {n} 条其他会话的消息，请先由用户确认是否继续",
                n = mail::ROUNDS
            )
        ));
    }
    let Some((code, term)) = session_no::split(&ask.to) else {
        anyhow::bail!(ApiError::new(
            ErrorCode::BadRequest,
            tf!("会话号格式错误：{number}", number = ask.to)
        ));
    };
    let me = shared.workspaces.machine().to_string();
    let found = find(
        shared,
        &Find {
            code: code.clone(),
            path: Vec::new(),
        },
    );
    if found.machine.is_empty() {
        let message = tf!("未找到编号为 {code} 的主机", code = code);
        return Err(ApiError::not_found(message));
    }
    if found.machine == me && term == ask.from {
        anyhow::bail!(ApiError::new(
            ErrorCode::BadRequest,
            tr("不能发送给当前会话")
        ));
    }
    let to = Party {
        number: format!("{code}-{}", session_no::padded(&term)),
        term,
        host: found.host,
        machine: found.machine,
        ..Party::default()
    };
    let letter = Letter {
        id: fr_core::store::new_machine_id()[..10].to_string(),
        kind: if ask.reply { Kind::Ask } else { Kind::Note },
        from,
        to,
        text: ask.text,
        at: now_ms(),
        ..Letter::default()
    };
    let (id, to) = (letter.id.clone(), letter.to.number.clone());
    if letter.to.machine == me {
        deliver(shared, letter.clone())?;
        await_reply(shared, letter);
        return Ok(Sent {
            id,
            to,
            delivered: true,
        });
    }
    await_reply(shared, letter.clone());
    shared.mail.state.locked().asking.insert(id.clone(), None);
    post(shared, letter);
    let until = Instant::now() + SEND_WAIT;
    let mut state = shared.mail.state.locked();
    while state.kept.out.iter().any(|out| out.letter.id == id) {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            state.asking.remove(&id);
            return Ok(Sent {
                id,
                to,
                delivered: false,
            });
        }
        state = shared.mail.wake.wait_timeout_locked(state, left).0;
    }
    let refused = state.asking.remove(&id).flatten();
    drop(state);
    if let Some(why) = refused {
        (shared.mail).change(|state| state.kept.awaits.retain(|one| one.id != id));
        return Err(ApiError::new(ErrorCode::Failed, why).into());
    }
    Ok(Sent {
        id,
        to,
        delivered: true,
    })
}

fn await_reply(shared: &Shared, letter: Letter) {
    if letter.kind == Kind::Ask {
        shared.mail.change(|state| state.kept.awaits.push(letter));
    }
}

/// 放进发件箱。
fn post(shared: &Shared, letter: Letter) {
    let since = now_ms();
    (shared.mail).change(|state| state.kept.out.push(Out { letter, since }));
}

/// 送一条去它该去的地方：这台的放收件箱，别的主机的放发件箱。
fn dispatch(shared: &Shared, letter: Letter) {
    match letter.to.machine == shared.workspaces.machine() {
        true => shared.mail.change(|state| state.kept.inbox.push(letter)),
        false => post(shared, letter),
    }
}

/// 告诉写 `letter` 的会话没送到、没答成。只有等回复的才说。
fn fail(shared: &Shared, letter: &Letter, why: String) {
    if letter.kind != Kind::Ask {
        return;
    }
    dispatch(
        shared,
        Letter {
            id: format!("{}-f", letter.id),
            kind: Kind::Failed,
            from: letter.to.clone(),
            to: letter.from.clone(),
            text: why,
            about: letter.id.clone(),
            at: now_ms(),
            path: Vec::new(),
        },
    );
}

/// 会话 `term` 作为收发的一方。
fn party(shared: &Shared, term: &str) -> Result<Party> {
    let info = info(shared, term).ok_or_else(gone)?;
    let codes = shared.workspaces.codes();
    Ok(Party {
        machine: shared.workspaces.machine().to_string(),
        number: session_no::full(&codes, term).unwrap_or_else(|| term.to_string()),
        term: term.to_string(),
        name: fr_core::session_name::shown(&info),
        host: shared.workspaces.called(),
        program: (info.talk.as_ref()).map_or_else(String::new, |talk| talk.agent.label().into()),
        ..Party::default()
    })
}

/// 这台上能收消息的会话：休眠的在后，各按最近动过的在前。
fn sessions(shared: &Shared) -> Vec<Party> {
    parties(shared, "")
}

/// 同 [`sessions`]，开在 `dir` 的排在最前。
fn parties(shared: &Shared, dir: &str) -> Vec<Party> {
    let codes = shared.workspaces.codes();
    let (machine, store) = (shared.workspaces.machine(), shared.workspaces.get());
    let mut all = shared.terms.sessions();
    all.retain(talks);
    all.sort_by_key(|info| rank(info, dir));
    (all.iter())
        .map(|info| Party {
            machine: machine.to_string(),
            number: session_no::full(&codes, &info.term).unwrap_or_default(),
            term: info.term.clone(),
            name: fr_core::session_name::shown(info),
            host: store.called.clone(),
            project: project(&store, info, cfg!(windows)),
            ..Party::default()
        })
        .collect()
}

/// 排在哪儿，小的在前。
fn rank(info: &TermInfo, dir: &str) -> (bool, bool, Reverse<Option<u64>>) {
    let here = !dir.is_empty() && same_path(dir_of(info), dir, cfg!(windows));
    (
        !here,
        info.slept.is_some(),
        Reverse(info.work_at.or(info.idle_at)),
    )
}

/// 会话在哪个项目里，和会话列表的分组写得一样；临时会话是空的。Windows 上键里的路径是小写的，照仓库列表、
/// 工作目录里的写法。
fn project(store: &Store, info: &TermInfo, windows: bool) -> String {
    let dir = dir_of(info);
    if is_session_dir(dir) {
        return String::new();
    }
    let written = (store.listed(dir, windows))
        .or_else(|| same_path(&info.cwd, dir, windows).then_some(info.cwd.as_str()));
    store.shown_name(written.unwrap_or(dir), windows)
}

/// 会话开在哪个仓库：工作树里的是主仓库，和会话列表的分组一样。
fn dir_of(info: &TermInfo) -> &str {
    fr_core::session_name::split_key(&info.key).0
}

fn talks(info: &TermInfo) -> bool {
    info.talk.is_some() || info.slept.is_some()
}

/// 主机写这台名单里给它起的名字；名单里没有的照它自己说的。
fn call(store: &Store, party: &mut Party) {
    if let Some(name) = store.machine_name(&party.machine) {
        party.host = name;
    }
}

/// `@` 候选里的会话：会话号、名称、项目里有 `query` 的，除了 `current` 自己。先是同一个项目的（还没有会话的
/// 照 `cwd`），再是本机别的、别的主机的。
pub fn mentions(shared: &Shared, query: &str, current: &str, cwd: &str) -> Vec<MentionItem> {
    let query = query.to_lowercase();
    let mine = info(shared, current);
    let mut all = parties(shared, mine.as_ref().map_or(cwd, dir_of));
    all.retain(|one| one.term != current);
    let store = shared.workspaces.get();
    let others = shared.mail.state.locked();
    let mut near: Vec<&(Instant, Vec<Party>)> = others.others.values().collect();
    near.retain(|(at, _)| at.elapsed() < PULLING);
    near.sort_by(|a, b| {
        a.1.first()
            .map(|one| &one.host)
            .cmp(&b.1.first().map(|one| &one.host))
    });
    all.extend(near.into_iter().flat_map(|(_, list)| list.iter().cloned()));
    all.iter_mut().for_each(|one| call(&store, one));
    // 补零、不补零的写法都认
    let wanted = session_no::split(&query)
        .map(|(code, term)| format!("{code}-{}", session_no::padded(&term)));
    (all.into_iter())
        .filter(|one| !one.number.is_empty())
        .filter(|one| {
            one.number.contains(&query)
                || one.name.to_lowercase().contains(&query)
                || one.project.to_lowercase().contains(&query)
                || wanted.as_ref().is_some_and(|number| one.number == *number)
        })
        .take(LISTED)
        .map(|one| {
            // 本机的不写主机
            let host = match one.machine == shared.workspaces.machine() {
                true => String::new(),
                false => one.host,
            };
            let mut detail = vec![one.project, one.name, host];
            detail.retain(|part| !part.is_empty());
            MentionItem {
                text: format!("@{}", one.number),
                label: one.number,
                detail: detail.join(" · "),
                mention: mail::MENTION.into(),
            }
        })
        .collect()
}

fn info(shared: &Shared, term: &str) -> Option<TermInfo> {
    (shared.terms.sessions().into_iter()).find(|info| info.term == term)
}

fn gone() -> anyhow::Error {
    ApiError::not_found(tr("会话已结束"))
}

// ---------- 找主机、转发 ----------

/// 编号是 `ask.code` 的主机：自己、名单里的、来取过消息的，再问连着的各台。
pub fn find(shared: &Shared, ask: &Find) -> Found {
    let me = shared.workspaces.machine();
    let store = shared.workspaces.get();
    match store.by_code(&ask.code) {
        Some(None) => {
            return Found {
                machine: me.to_string(),
                host: store.called,
            };
        }
        Some(Some(id)) => {
            if let Some(server) = store.server(id)
                && let Some(machine) = &server.machine
            {
                return Found {
                    machine: machine.clone(),
                    host: server.name.clone(),
                };
            }
        }
        None => {}
    }
    let pulls = shared.mail.state.locked();
    let near = (pulls.pulls.iter())
        .find(|(_, (_, codes))| codes.contains(&ask.code))
        .map(|(machine, _)| machine.clone());
    drop(pulls);
    if let Some(machine) = near {
        let host = store.machine_name(&machine).unwrap_or_default();
        return Found { machine, host };
    }
    let mut path = ask.path.clone();
    path.push(me.to_string());
    let live = shared.hosts.live();
    for server in reachable(shared) {
        let known = server.machine.as_ref();
        if !live.contains(&server.id) || known.is_some_and(|machine| path.contains(machine)) {
            continue;
        }
        let next = Find {
            code: ask.code.clone(),
            path: path.clone(),
        };
        let found = link_to(shared, &server)
            .and_then(|(link, _hold)| link.call(m::MAIL_FIND, serde_json::to_value(&next)?))
            .and_then(|value| Ok(serde_json::from_value::<Found>(value)?));
        match found {
            Ok(found) if !found.machine.is_empty() => return found,
            _ => path.extend(known.cloned()),
        }
    }
    Found::default()
}

/// 名单里能互发消息的主机：启用的、认得会话号的，不是这台自己。
fn reachable(shared: &Shared) -> Vec<Server> {
    let me = shared.workspaces.machine();
    let store = shared.workspaces.get();
    (store.servers.into_iter())
        .filter(|server| !server.disabled && !server.codes.is_empty())
        .filter(|server| {
            server
                .machine
                .as_deref()
                .is_some_and(|machine| machine != me)
        })
        .collect()
}

fn link_to(shared: &Shared, server: &Server) -> Result<(Arc<Link>, crate::dial::link::Hold)> {
    let local = Local {
        store: shared.workspaces.get(),
        build: shared.build.clone(),
        exe: crate::exe()?,
    };
    shared.hosts.quiet_link(&server.id, &local)
}

/// 太久没送到的不送了。
fn expire(shared: &Shared) {
    let now = now_ms();
    let old = |out: &Out| now.saturating_sub(out.since) > GIVE_UP;
    if !shared.mail.state.locked().kept.out.iter().any(old) {
        return;
    }
    let dropped: Vec<Out> = shared.mail.change(|state| {
        let (dropped, kept) = std::mem::take(&mut state.kept.out)
            .into_iter()
            .partition(old);
        state.kept.out = kept;
        dropped
    });
    for out in dropped {
        fail(shared, &out.letter, tr("未送达：主机一直未连接").into());
    }
}

/// 发件箱里的送出去：名单里有那台的直接送，来取的等它取，都没有的请别的主机转。
fn route(shared: &Arc<Shared>) {
    let outs = shared.mail.state.locked().kept.out.clone();
    if outs.is_empty() {
        return;
    }
    let servers = reachable(shared);
    let live = shared.hosts.live();
    let mut plans: HashMap<String, (Server, Vec<Letter>)> = HashMap::new();
    for Out { letter, since } in outs {
        let at = |machine: &str| {
            (servers.iter()).find(|server| server.machine.as_deref() == Some(machine))
        };
        let direct = at(&letter.to.machine);
        let pulled = (shared.mail.state.locked().pulls.get(&letter.to.machine))
            .is_some_and(|(seen, _)| seen.elapsed() < PULLING);
        let waited = now_ms().saturating_sub(since) >= DETOUR.as_millis() as u64;
        let server = match direct {
            Some(server) => Some(server),
            None if pulled || !waited => None,
            None => (servers.iter())
                .filter(|server| live.contains(&server.id))
                .find(|server| {
                    let machine = server.machine.clone().unwrap_or_default();
                    !letter.path.contains(&machine)
                }),
        };
        if let Some(server) = server {
            let plan = plans.entry(server.id.clone());
            let (_, letters) = plan.or_insert_with(|| (server.clone(), Vec::new()));
            letters.push(letter);
        }
    }
    for (id, (server, letters)) in plans {
        {
            let mut state = shared.mail.state.locked();
            if !state.due(&id) || !state.sending.insert(id.clone()) {
                continue;
            }
        }
        let shared = shared.clone();
        std::thread::spawn(move || {
            push(&shared, &server, letters);
            shared.mail.state.locked().sending.remove(&id);
        });
    }
}

/// 把几条交给名单里的 `server`（收的那台，或者替着转的）。
fn push(shared: &Arc<Shared>, server: &Server, letters: Vec<Letter>) {
    let (link, _hold) = match link_to(shared, server) {
        Ok(linked) => linked,
        Err(err) => {
            crate::daemon::log(&format!("Could not deliver messages to a host: {err:#}"));
            return shared.mail.state.locked().put_off(&server.id);
        }
    };
    for letter in letters {
        let direct = Some(letter.to.machine.as_str()) == server.machine.as_deref();
        let sent = serde_json::to_value(through(shared, &letter))
            .map_err(anyhow::Error::from)
            .and_then(|value| link.call(m::MAIL_DELIVER, value));
        match sent {
            Ok(value) => {
                let name = value["name"].as_str().unwrap_or_default();
                delivered(shared, &letter.id, name);
                shared.mail.state.locked().later.remove(&server.id);
            }
            // 那台说不行：直接送的就是没送到；替着转的换一台试
            Err(err) => match err.downcast_ref::<ApiError>() {
                Some(refused) if direct => refuse(shared, &letter, refused.message.clone()),
                Some(_) => skip(shared, &letter.id, server.machine.as_deref()),
                None => shared.mail.state.locked().put_off(&server.id),
            },
        }
    }
}

/// 经这台出去的，记上这台。
fn through(shared: &Shared, letter: &Letter) -> Letter {
    let mut letter = letter.clone();
    let me = shared.workspaces.machine();
    if letter.from.machine != me && !letter.path.iter().any(|machine| machine == me) {
        letter.path.push(me.to_string());
    }
    letter
}

/// 送到了：从发件箱去掉，等着回复的记下对方叫什么（来取的那台没说，是空的）。
fn delivered(shared: &Shared, id: &str, name: &str) {
    shared.mail.change(|state| {
        state.kept.out.retain(|out| out.letter.id != id);
        let letter = state.kept.awaits.iter_mut().find(|one| one.id == id);
        if let Some(letter) = letter.filter(|_| !name.is_empty()) {
            letter.to.name = name.to_string();
        }
    });
}

/// 送不到：不再送，告诉写的那个会话。
fn refuse(shared: &Shared, letter: &Letter, why: String) {
    let why = tf!("未送达：{why}", why = why);
    let told = shared.mail.change(|state| {
        state.kept.out.retain(|out| out.letter.id != letter.id);
        // [`send`] 还等着的由它说
        (state.asking.get_mut(&letter.id)).map(|slot| *slot = Some(why.clone()))
    });
    if told.is_none() {
        fail(shared, letter, why);
    }
}

/// `machine` 转不了这一条：不再请它转。
fn skip(shared: &Shared, id: &str, machine: Option<&str>) {
    let Some(machine) = machine else {
        return;
    };
    shared.mail.change(|state| {
        if let Some(out) = state.kept.out.iter_mut().find(|out| out.letter.id == id) {
            out.letter.path.push(machine.to_string());
        }
    });
}

// ---------- 取 ----------

/// 名单里连着的、在等它回复的，一直去取。
fn fetch(shared: &Arc<Shared>) {
    let live = shared.hosts.live();
    for server in reachable(shared) {
        let waiting = awaiting(shared, server.machine.as_deref());
        let up = live.contains(&server.id);
        {
            let mut state = shared.mail.state.locked();
            let wanted = (up || waiting) && state.due(&format!("pull {}", server.id));
            if !wanted || !state.pulling.insert(server.id.clone()) {
                continue;
            }
        }
        let shared = shared.clone();
        std::thread::spawn(move || {
            let key = format!("pull {}", server.id);
            let result = pull_from(&shared, &server);
            let mut state = shared.mail.state.locked();
            state.pulling.remove(&server.id);
            match result {
                Ok(()) => drop(state.later.remove(&key)),
                Err(_) => state.put_off(&key),
            }
        });
    }
}

/// 在等 `machine` 上的会话回复。经别的主机转的，也算在等那台。
fn awaiting(shared: &Shared, machine: Option<&str>) -> bool {
    let state = shared.mail.state.locked();
    (state.kept.awaits.iter()).any(|letter| Some(letter.to.machine.as_str()) == machine)
}

/// 接着取，直到链路断了、没人用收掉了。
fn pull_from(shared: &Arc<Shared>, server: &Server) -> Result<()> {
    let (link, hold) = link_to(shared, server)?;
    drop(hold);
    let mut got = Vec::new();
    while !link.is_down() {
        // 等着它回复的，链路留着
        let _hold = awaiting(shared, server.machine.as_deref())
            .then(|| link.hold())
            .flatten();
        let ask = Pull {
            machine: shared.workspaces.machine().to_string(),
            codes: shared.workspaces.codes(),
            got: std::mem::take(&mut got),
            sessions: sessions(shared),
        };
        let value = match link.call(m::MAIL_PULL, serde_json::to_value(&ask)?) {
            Ok(value) => value,
            // 没人用了收掉的不算失败
            Err(_) if link.is_down() => return Ok(()),
            Err(err) => return Err(err),
        };
        let pulled: Pulled = serde_json::from_value(value)?;
        if let Some(known) = shared.workspaces.get().server(&server.id) {
            shared
                .workspaces
                .seen(known, &link.machine, &pulled.codes)?;
        }
        (shared.mail.state.locked().others)
            .insert(link.machine.clone(), (Instant::now(), pulled.sessions));
        for letter in pulled.letters {
            let id = letter.id.clone();
            let back = letter.clone();
            // 收不了的（会话已结束）告诉写的那个会话，也算取走了
            if let Err(err) = deliver(shared, letter) {
                fail(
                    shared,
                    &back,
                    tf!("未送达：{why}", why = format!("{err:#}")),
                );
            }
            got.push(id);
        }
    }
    Ok(())
}

/// `mail.pull`：`ask.machine` 来取给它的，和只有它转得到的。
pub fn pull(shared: &Shared, ask: Pull) -> Pulled {
    for id in &ask.got {
        delivered(shared, id, "");
    }
    let until = Instant::now() + LINGER;
    let direct: HashSet<String> = (reachable(shared).into_iter())
        .filter_map(|server| server.machine)
        .collect();
    let codes = shared.workspaces.codes();
    let sessions = sessions(shared);
    let mut state = shared.mail.state.locked();
    (state.others).insert(ask.machine.clone(), (Instant::now(), ask.sessions));
    loop {
        (state.pulls).insert(ask.machine.clone(), (Instant::now(), ask.codes.clone()));
        let now = now_ms();
        let near = |machine: &String| {
            direct.contains(machine)
                || (state.pulls.get(machine)).is_some_and(|(seen, _)| seen.elapsed() < PULLING)
        };
        let letters: Vec<Letter> = (state.kept.out.iter())
            .filter(|out| {
                let letter = &out.letter;
                letter.to.machine == ask.machine
                    || !near(&letter.to.machine)
                        && !letter.path.contains(&ask.machine)
                        && now.saturating_sub(out.since) >= DETOUR.as_millis() as u64
            })
            .map(|out| through(shared, &out.letter))
            .collect();
        let left = until.saturating_duration_since(Instant::now());
        if !letters.is_empty() || left.is_zero() {
            return Pulled {
                letters,
                codes,
                sessions,
            };
        }
        // 到了该绕路的时候没人来叫醒，隔一会儿自己看
        let nap = match state.kept.out.is_empty() {
            true => left,
            false => left.min(DETOUR),
        };
        state = shared.mail.wake.wait_timeout_locked(state, nap).0;
    }
}

// ---------- 收 ----------

/// 收下一条，回收的会话叫什么。给别的主机的替着转；会话不在了、不是 AI 对话的是 Err。
pub fn deliver(shared: &Shared, mut letter: Letter) -> Result<String> {
    let me = shared.workspaces.machine();
    if letter.to.machine != me {
        let known = find(
            shared,
            &Find {
                code: (session_no::split(&letter.to.number).map(|(code, _)| code))
                    .unwrap_or_default(),
                path: letter.path.clone(),
            },
        );
        if known.machine != letter.to.machine {
            return Err(ApiError::not_found(tr("主机未连接")));
        }
        let twice = shared.mail.state.locked().seen(&letter.id);
        if !twice {
            shared.mail.change(|state| {
                state.kept.seen.push_back(letter.id.clone());
                state.kept.out.push(Out {
                    letter,
                    since: now_ms(),
                });
            });
        }
        return Ok(String::new());
    }
    let info = match info(shared, &letter.to.term) {
        Some(info) => info,
        None => {
            letter.to.term = shared.mail.state.locked().now(&letter.to.term);
            info(shared, &letter.to.term).ok_or_else(gone)?
        }
    };
    if !talks(&info) {
        anyhow::bail!(ApiError::new(
            ErrorCode::Unsupported,
            tr("仅可发送给 AI 对话会话")
        ));
    }
    call(&shared.workspaces.get(), &mut letter.from);
    shared.mail.change(|state| {
        if !state.seen(&letter.id) {
            state.kept.seen.push_back(letter.id.clone());
            state.kept.inbox.push(letter);
        }
    });
    Ok(fr_core::session_name::shown(&info))
}

/// 收件箱里的交给会话里的程序，一个会话一次一条。
fn hand_all(shared: &Arc<Shared>) {
    let ready: Vec<Letter> = {
        let mut state = shared.mail.state.locked();
        let mut taken = HashSet::new();
        let ready: Vec<Letter> = (state.kept.inbox.iter())
            .filter(|letter| {
                let term = &letter.to.term;
                !state.handing.contains(term) && state.due(term) && taken.insert(term.clone())
            })
            .cloned()
            .collect();
        state.handing.extend(taken);
        ready
    };
    for letter in ready {
        let shared = shared.clone();
        std::thread::spawn(move || {
            let term = letter.to.term.clone();
            let done = hand(&shared, &letter);
            shared.mail.change(|state| {
                state.handing.remove(&term);
                match &done {
                    Ok(()) => {
                        state.later.remove(&term);
                        state.kept.inbox.retain(|one| one.id != letter.id);
                        if !letter.about.is_empty() {
                            state.kept.awaits.retain(|one| one.id != letter.about);
                        }
                        if letter.kind == Kind::Ask {
                            state.kept.owed.push(Out {
                                letter: letter.clone(),
                                since: now_ms(),
                            });
                        }
                    }
                    Err(_) => state.put_off(&term),
                }
            });
            if let Err(err) = done {
                crate::daemon::log(&format!("Message for terminal {term} is waiting: {err:#}"));
            }
        });
    }
}

/// 交给程序。会话不在了的就算交了（等回复的由 [`settle`] 说明原因）。
fn hand(shared: &Shared, letter: &Letter) -> Result<()> {
    let Some(session) = shared.terms.get(&letter.to.term) else {
        return Ok(());
    };
    let text = letter.wrapped();
    // 休眠的收着这句话，恢复好了交给程序
    if session.asleep().is_some() {
        session.send(&text, true, true);
        return Ok(());
    }
    shared.native.ready(&session.id)?;
    let _writing = shared.terms.starts().writing();
    shared.native.send(&session.id, &text, &[])?;
    Ok(())
}

/// 答完了的送回去。
fn settle(shared: &Shared) {
    let owed = shared.mail.state.locked().kept.owed.clone();
    for Out { letter, since } in owed {
        let answer = match shared.terms.get(&letter.to.term) {
            None => Err(tr("会话已结束").to_string()),
            Some(session) if session.asleep().is_some() => continue,
            Some(_) => match shared.native.answered(&letter.to.term, &letter.id) {
                Answered::Done(answer) => answer,
                // 交进去的话一直没出现在对话里：被人删了、清空了对话
                Answered::Missing if now_ms().saturating_sub(since) > LOST => {
                    Err(tr("对方会话中没有这条消息").to_string())
                }
                Answered::Missing | Answered::Working => continue,
            },
        };
        (shared.mail).change(|state| state.kept.owed.retain(|one| one.letter.id != letter.id));
        match answer {
            Ok(text) => dispatch(
                shared,
                Letter {
                    id: format!("{}-r", letter.id),
                    kind: Kind::Reply,
                    // 这时叫什么、是哪家程序，照现在的写
                    from: party(shared, &letter.to.term).unwrap_or(letter.to.clone()),
                    to: letter.from.clone(),
                    text,
                    about: letter.id.clone(),
                    at: now_ms(),
                    path: Vec::new(),
                },
            ),
            Err(why) => fail(shared, &letter, why),
        }
    }
}

/// `mail.*`。
pub fn request(
    shared: &Arc<Shared>,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value> {
    fn of<T: serde::de::DeserializeOwned>(params: serde_json::Value) -> Result<T> {
        serde_json::from_value(params)
            .map_err(|err| ApiError::new(ErrorCode::BadRequest, err.to_string()).into())
    }
    Ok(match method {
        m::MAIL_SEND => serde_json::to_value(send(shared, of(params)?)?)?,
        m::MAIL_DELIVER => json!({ "name": deliver(shared, of(params)?)? }),
        m::MAIL_PULL => serde_json::to_value(pull(shared, of(params)?))?,
        m::MAIL_FIND => serde_json::to_value(find(shared, &of(params)?))?,
        _ => anyhow::bail!(ApiError::new(
            ErrorCode::UnknownMethod,
            tf!("未知方法：{method}", method = method)
        )),
    })
}

#[cfg(test)]
#[path = "mail_tests.rs"]
mod tests;
