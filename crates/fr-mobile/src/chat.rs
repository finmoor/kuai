//! 手机上打开的一个对话会话：订阅 kuaid 推来的事件，交给共用的 [`ChatState`]（和网页端同一套，
//! `fr-front`）排成一行行（[`ChatRow`]），只推变了的尾部（[`ChatListener::rows_changed`]）：逐字输出时
//! 只有最后几行在变。回复里的 Markdown 给原文，界面显示时用 [`crate::md::parse_markdown`] 排成块。
//!
//! 进行中那一行（「正在处理 · 12 秒」「等待确认 · …」）和要回答的事（确认、提问、计划）放在
//! [`ChatInfo`] 里，干活时每秒重算一次。
//!
//! 会话里换模型、思考深度、速度、模式（[`ChatHandle::set`]），撤回排着的话，读更早的对话，照电脑版
//! 对话页（`fr-chat`）。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use fr_channel::{Channel, Connection, UploadItem, UploadSource};
use fr_core::agent::{self, Answer, Caps, Event, HistoryAsk, Set, Status};
use fr_core::i18n::tr;
use fr_core::program::Program;
use fr_core::protocol::ApiError;
use fr_core::talk_search::{FindAsk, ReadAsk, Word};
use fr_core::tf;
pub use fr_front::chat::*;
use fr_front::find::{self, FindLook, FindSpot, TalkFind};
use fr_front::pick::AiSource;
use futures::future::BoxFuture;
use futures::{Stream, StreamExt as _};

use crate::app::CoreError;
use crate::board::now_ms;
use crate::send::{self, SendFile, SendStop};
use crate::ssh::runtime;
use crate::term::TermPhase;

/// 画面变了以后最多攒这么久再交给界面
const FRAME: Duration = Duration::from_millis(50);

/// 为了查找停的那一处往前读时，一次读几条
const REACH: usize = 500;

#[uniffi::export(with_foreign)]
pub trait ChatListener: Send + Sync {
    /// 从第 `from` 行起换成 `rows`（前面的不变）
    fn rows_changed(&self, from: u32, rows: Vec<ChatRow>);
    fn info_changed(&self, info: ChatInfo);
    fn phase_changed(&self, phase: TermPhase);
    /// 发送、回答没成功：一句话。`swap`：换个提供方可能就行，给「更换提供方」
    fn failed(&self, message: String, swap: bool);
    /// 第 `turn` 次交出去的（[`ChatHandle::send`]、[`ChatHandle::answer`]）主机收下了
    fn taken(&self, turn: u32);
    /// 第 `turn` 次交出去的带着文件，正在传：第 `index` 个（从 0 起）传了多少字节、一共多少。`index` 等于个数
    /// 时都传完了，不能再取消
    fn uploading(&self, turn: u32, index: u32, sent: u64, total: u64);
    /// 第 `turn` 次交出去的没成：文字、图片、文件退回输入框。`message`、`swap` 同 [`Self::failed`]，取消的没有
    /// `message`。会话页已经关掉的也会来
    fn unsent(&self, turn: u32, text: String, message: String, swap: bool);
    /// 「在此对话中搜索」变了：查找栏上画的，有命中的各条（在它们里面标）。行先推到，再推这个
    fn find_changed(&self, look: FindLook, items: Vec<String>);
}

/// 一个打开着的对话会话（界面拿着 [`ChatHandle`]，关掉时 `close()` 放下；核心记着弱引用：重连时找得到它）。
pub(crate) struct Shared {
    pub(crate) id: String,
    /// 看的是它派出去的哪个子会话，空着是它自己
    pub(crate) sub: String,
    listener: Arc<dyn ChatListener>,
    state: Mutex<Open>,
    /// 算好、交给界面在这把锁里一起做：两次推送交到的先后和算的先后一致（行是按上次的接着改的）
    out: Mutex<()>,
    /// 照着终端画面按了、还没写进去的键，和有没有在写
    touches: Mutex<(VecDeque<Answer>, bool)>,
}

/// 打开着的对话：共用的状态（[`ChatState`]：排行、链接）加上这边的连接、订阅、推送。
struct Open {
    /// 不看了时内容留在哪个名下（[`Shared::recall`]）
    recent: Option<String>,
    core: ChatState,
    conn: Option<Arc<Connection>>,
    pump: Option<tokio::task::JoinHandle<()>>,
    /// 每秒重算最下面那一行
    ticker: Option<tokio::task::JoinHandle<()>>,
    attached: u64,
    loaded: bool,
    /// 在后台：有连接、先不接，回到前台（[`Shared::resume`]）再接
    paused: bool,
    phase: TermPhase,
    scheduled: bool,
    rows: Vec<ChatRow>,
    info: Option<ChatInfo>,
    /// 只看的对话问主机用的连接（[`Shared::link_as`]）：更早的也经它再取
    transcript: Option<Arc<Connection>>,
    /// 只看的对话（[`Shared::want`]）怎么读
    still: Option<Still>,
    /// 「在此对话中搜索」开着
    find: Option<Finding>,
}

/// 只看的对话：哪家的，怎么指它。
#[derive(Clone)]
pub(crate) struct Still {
    pub agent: Program,
    /// 外部对话：指它的那个（[`fr_front::talks::Outside::reference`]），别的没有
    pub reference: Option<serde_json::Value>,
}

/// 「在此对话中搜索」：一共几处、停在哪一处在 [`TalkFind`]；这里管问主机、往前读到停的那一处。
struct Finding {
    find: TalkFind,
    /// 开始找时视野里的头一条：从它起往后停
    from: String,
    /// 往前读没读成的是第几次停：不再试，再停一次才试
    stuck: Option<u32>,
}

impl Finding {
    /// 查找栏上画的：在往前读的也算忙。
    fn look(&self) -> FindLook {
        let look = self.find.look();
        let reaching = look.reach && self.stuck != Some(look.turn);
        FindLook {
            busy: look.busy || reaching,
            ..look
        }
    }
}

impl Open {
    /// 问主机用的连接：连着的，没有用读对话记录的那条。
    fn asker(&self) -> Option<Arc<Connection>> {
        self.conn.clone().or_else(|| self.transcript.clone())
    }

    fn reference(&self) -> Option<serde_json::Value> {
        self.still.as_ref()?.reference.clone()
    }

    /// 对话里的一张图向谁要：连接，外部对话另带指它的那个。
    fn shot(&self) -> Option<(Arc<Connection>, Option<serde_json::Value>)> {
        Some((self.asker()?, self.reference()))
    }

    /// 只看的对话还没读到：要读的那一份。
    fn unread(&self) -> Option<Still> {
        self.still.clone().filter(|_| !self.loaded)
    }

    /// 重新连上了：查找里更早的没查成、没读成的再试。
    fn again(&mut self) {
        if let Some(finding) = &mut self.find {
            finding.find.again();
            finding.stuck = None;
        }
    }
}

impl Shared {
    /// 只看的归档：kuaid 推一份存下的整的就结束；不在干活，没有排着的话、要回答的事。
    pub(crate) fn archived(
        id: &str,
        sub: &str,
        cwd: &str,
        listener: Arc<dyn ChatListener>,
    ) -> Arc<Shared> {
        let shared = Shared::new(id, sub, cwd, listener);
        shared.state.lock().unwrap().core.archived = true;
        shared
    }

    /// 只看的对话里也认路径、插件加的链接：在主机 `conn` 上。
    pub(crate) fn link_as(self: &Arc<Self>, conn: Arc<Connection>) {
        {
            let mut state = self.state.lock().unwrap();
            state.core.links.home = conn.hello.home.clone();
            state.core.links.host = conn.hello.machine.clone();
            state.transcript = Some(conn);
        }
        self.ask_web();
    }

    /// 只看的对话：读的是哪一份。没连着的连上以后照它读（[`Self::relink`]）。
    pub(crate) fn want(&self, still: Still) {
        self.state.lock().unwrap().still = Some(still);
    }

    /// 只看的对话：读最后一页（见 [`page_of`]），更早的往回翻时经 `conn` 再取。读不出的推「连接中断」写原因。
    pub(crate) fn read(self: &Arc<Self>, still: Still, conn: Arc<Connection>) {
        let Still { agent, reference } = still;
        let page = page_of(&conn, reference, (&self.id, &self.sub), 0, HISTORY_PAGE);
        let (weak, id) = (Arc::downgrade(self), self.id.clone());
        runtime().spawn(async move {
            let page = page.await.map_err(|err| format!("{err:#}"));
            match &page {
                Ok(page) => log::info!(
                    "{id}: loaded {} saved chat entries, {} older entries remain",
                    page.items.len(),
                    page.first
                ),
                Err(err) => log::warn!("{id}: could not load saved chat: {err}"),
            }
            if let Some(shared) = weak.upgrade() {
                shared.fill_page(agent, conn, page);
            }
        });
    }

    /// 只看的对话：主机重新连上了。没读到的重新读，读到了的往后经 `conn` 问；更早的没查成的再查。
    pub(crate) fn relink(self: &Arc<Self>, conn: Arc<Connection>) {
        let unread = {
            let mut state = self.state.lock().unwrap();
            let unread = state.unread();
            if unread.is_none() {
                state.transcript = Some(conn.clone());
                state.again();
            }
            unread
        };
        match unread {
            Some(still) => self.read(still, conn),
            None => self.schedule(),
        }
    }

    fn fill_page(
        self: &Arc<Self>,
        agent: Program,
        conn: Arc<Connection>,
        page: Result<agent::History, String>,
    ) {
        let page = match page {
            Ok(page) => page,
            Err(reason) => return self.set_phase(TermPhase::Lost { reason }),
        };
        self.link_as(conn);
        let cwd = self.state.lock().unwrap().core.cwd.clone();
        let snapshot = agent::Snapshot {
            info: agent::Info {
                agent,
                status: Status::Idle,
                cwd,
                ..Default::default()
            },
            items: page.items,
            first: page.first,
            ..Default::default()
        };
        self.apply(vec![Event::Snapshot(Box::new(snapshot))]);
    }

    /// `sub`：看的是它派出去的哪个子会话，空着是它自己。
    pub(crate) fn new(
        id: &str,
        sub: &str,
        cwd: &str,
        listener: Arc<dyn ChatListener>,
    ) -> Arc<Shared> {
        let mut core = ChatState::new(cwd);
        core.side = !sub.is_empty();
        Arc::new(Shared {
            id: id.to_string(),
            sub: sub.to_string(),
            listener,
            state: Mutex::new(Open {
                core,
                conn: None,
                pump: None,
                ticker: None,
                attached: 0,
                loaded: false,
                paused: false,
                phase: TermPhase::Connecting,
                scheduled: false,
                rows: Vec::new(),
                info: None,
                transcript: None,
                still: None,
                find: None,
                recent: None,
            }),
            out: Mutex::new(()),
            touches: Default::default(),
        })
    }

    /// 会话的仓库根（临时会话的目录）：回复里的相对路径从这里、从程序的工作目录算。
    pub(crate) fn set_root(&self, root: &str) {
        self.state.lock().unwrap().core.links.root = root.to_string();
    }

    /// 在哪种运行环境里（[`fr_front::runner::RunnerMark::name`]）；在主机上的是空的。
    pub(crate) fn set_inside(&self, inside: &str) {
        self.state.lock().unwrap().core.inside = inside.to_string();
    }

    /// 问主机回复里记下的路径在不在（[`ChatState::link_asks`]）：依次试，第一个在的就是，主机说读不了的算
    /// 不在；问到了重排。没连着先不交出去、断了线没问成的不算，等连上了排行时再问。
    fn ask_links(self: &Arc<Self>, state: &mut Open) {
        let Some(conn) = state.asker() else {
            return;
        };
        let asks = state.core.link_asks();
        if asks.is_empty() {
            return;
        }
        let weak = Arc::downgrade(self);
        runtime().spawn(async move {
            let channel = Channel::Remote(conn);
            let found = futures::future::join_all(asks.into_iter().map(|ask| {
                let channel = &channel;
                async move {
                    for (at, one) in ask.tries.iter().enumerate() {
                        let stat = match one.confine {
                            true => channel.fs_stat_confined(&one.repo, &one.path).await,
                            false => channel.fs_stat(&one.repo, &one.path).await,
                        };
                        match stat {
                            Ok(stat) if stat.exists => return (ask, Some((Some(at), stat.dir))),
                            Err(err) if ApiError::code_of(&err).is_none() => return (ask, None),
                            _ => {}
                        }
                    }
                    (ask, Some((None, false)))
                }
            }))
            .await;
            let Some(shared) = weak.upgrade() else {
                return;
            };
            {
                let links = &mut shared.state.lock().unwrap().core.links;
                for (ask, found) in &found {
                    match *found {
                        Some((at, dir)) => links.found(&ask.path, ask.moved, at, dir),
                        None => links.missed(&ask.path, ask.moved),
                    }
                }
            }
            // 一个也没问成的不重排：排了又问
            if found.iter().any(|(_, found)| found.is_some()) {
                shared.schedule();
            }
        });
    }

    /// 主机上的插件变了：它们加的链接重新认。
    pub(crate) fn offers_changed(self: &Arc<Self>) {
        self.ask_web();
        self.schedule();
    }

    /// 插件加的链接里用得到仓库的网页首页的，问主机；问到了重排。
    fn ask_web(self: &Arc<Self>) {
        let (conn, repo) = {
            let state = self.state.lock().unwrap();
            let Some(conn) = state.asker() else {
                return;
            };
            (conn, state.core.links.root.clone())
        };
        let (weak, session) = (Arc::downgrade(self), self.id.clone());
        runtime().spawn(async move {
            let web = crate::offers::link_web(conn, session, repo).await;
            let Some(shared) = weak.upgrade() else {
                return;
            };
            {
                let mut state = shared.state.lock().unwrap();
                if state.core.links.web == web {
                    return;
                }
                state.core.links.web = web;
            }
            shared.schedule();
        });
    }

    /// 程序现在的工作目录：切了工作树的是那个（[`fr_core::agent::Info::work`]），没报的用会话列表里的。
    pub(crate) fn cwd_now(&self) -> String {
        let state = self.state.lock().unwrap();
        match state.core.chat.info.work.is_empty() {
            true => cwd_of(&state.core).to_string(),
            false => state.core.chat.info.work.clone(),
        }
    }

    pub(crate) fn set_phase(&self, phase: TermPhase) {
        let _out = self.out.lock().unwrap();
        {
            let mut state = self.state.lock().unwrap();
            if state.phase == phase {
                return;
            }
            state.phase = phase.clone();
        }
        self.listener.phase_changed(phase);
    }

    /// 接上（打开时、重连以后）：kuaid 先给整份，给到了是「已连接」。在后台先不接（不白收输出），回到
    /// 前台再接。
    pub(crate) fn attach(self: &Arc<Self>, conn: Arc<Connection>) {
        let stream = {
            let mut state = self.state.lock().unwrap();
            if let Some(pump) = state.pump.take() {
                pump.abort();
            }
            state.core.links.home = conn.hello.home.clone();
            state.core.links.host = conn.hello.machine.clone();
            state.conn = Some(conn.clone());
            state.attached += 1;
            state.loaded = false;
            state.paused = !crate::term::foreground();
            state.again();
            match state.paused {
                true => None,
                false => Some((conn.agent_watch(&self.id, &self.sub), state.attached)),
            }
        };
        self.set_phase(TermPhase::Connecting);
        self.ask_web();
        let Some((stream, round)) = stream else {
            return;
        };
        let pump = runtime().spawn(pump(Arc::downgrade(self), conn, stream, round));
        let mut state = self.state.lock().unwrap();
        if state.attached == round {
            state.pump = Some(pump);
        }
    }

    /// 切到后台：不再收（留着现在的样子），回到前台（[`Self::resume`]）再接。
    pub(crate) fn pause(&self) {
        let mut state = self.state.lock().unwrap();
        if let Some(pump) = state.pump.take() {
            pump.abort();
            state.attached += 1;
            state.paused = true;
        }
        if let Some(ticker) = state.ticker.take() {
            ticker.abort();
        }
    }

    /// 回到前台：在后台停下的接上。
    pub(crate) fn resume(self: &Arc<Self>) {
        let conn = {
            let mut state = self.state.lock().unwrap();
            match std::mem::take(&mut state.paused) {
                true => state.conn.clone(),
                false => None,
            }
        };
        if let Some(conn) = conn {
            self.attach(conn);
        }
    }

    /// 主机断开了：留着现在的样子，等重连后再接。
    pub(crate) fn detach(&self) {
        {
            let mut state = self.state.lock().unwrap();
            if let Some(pump) = state.pump.take() {
                pump.abort();
            }
            state.conn = None;
            state.paused = false;
            state.attached += 1;
        }
        self.set_phase(TermPhase::Connecting);
    }

    fn current(&self, round: u64) -> bool {
        self.state.lock().unwrap().attached == round
    }

    fn apply(self: &Arc<Self>, events: Vec<Event>) {
        let first = {
            let mut state = self.state.lock().unwrap();
            let first = !state.loaded;
            for event in events {
                if let Event::Snapshot(snapshot) = &event {
                    if snapshot.now > 0 {
                        state.core.skew = snapshot.now as i64 - now_ms() as i64;
                    }
                    state.loaded = true;
                }
                state.core.chat.apply(event);
            }
            first && state.loaded
        };
        if first {
            self.set_phase(TermPhase::Live);
        }
        self.schedule();
    }

    /// 内容留在 [`fr_front::recent`] 里的 `key` 下；上次看到的先画着。
    pub(crate) fn recall(self: &Arc<Self>, key: String) {
        let last = RECENT.lock().unwrap().get(&key);
        let known = last.is_some();
        {
            let mut state = self.state.lock().unwrap();
            state.recent = Some(key);
            if let Some(last) = last {
                state.core.chat = last;
            }
        }
        if known {
            self.draw_early();
        }
    }

    /// 刚开的，主机的那份还没到：在启动 `agent`，写的第一句话是 `text`。
    pub(crate) fn opened(self: &Arc<Self>, agent: Program, text: &str) {
        let first = agent::Snapshot::opening(agent, text, 0);
        let first = Event::Snapshot(Box::new(first));
        self.state.lock().unwrap().core.chat.apply(first);
        self.draw_early();
    }

    /// 主机的那份还没到，先把手上的交给界面。
    fn draw_early(&self) {
        let (rows, info) = {
            let mut state = self.state.lock().unwrap();
            (state.core.rows(), state.core.info())
        };
        self.listener.rows_changed(0, rows);
        self.listener.info_changed(info);
    }

    /// 变了：攒 [`FRAME`] 再交给界面。
    pub(crate) fn schedule(self: &Arc<Self>) {
        {
            let mut state = self.state.lock().unwrap();
            if state.scheduled {
                return;
            }
            state.scheduled = true;
        }
        let weak = Arc::downgrade(self);
        runtime().spawn(async move {
            tokio::time::sleep(FRAME).await;
            if let Some(shared) = weak.upgrade() {
                shared.push();
            }
        });
    }

    fn push(self: &Arc<Self>) {
        let out = self.out.lock().unwrap();
        let (from, rows, info, ticks) = {
            let mut state = self.state.lock().unwrap();
            state.scheduled = false;
            if !state.loaded {
                return;
            }
            state.core.settle_pending();
            let rows = state.core.rows();
            self.ask_links(&mut state);
            let info = state.core.info();
            let from = state
                .rows
                .iter()
                .zip(&rows)
                .position(|(old, new)| old != new)
                .unwrap_or(state.rows.len().min(rows.len()));
            let changed_rows = from < rows.len() || rows.len() != state.rows.len();
            let tail = rows[from..].to_vec();
            state.rows = rows;
            let info_changed = state.info.as_ref() != Some(&info);
            state.info = Some(info.clone());
            let ticks = ticks(&info);
            (
                changed_rows.then_some(from),
                tail,
                info_changed.then_some(info),
                ticks,
            )
        };
        if let Some(from) = from {
            self.listener.rows_changed(from as u32, rows);
        }
        if let Some(info) = info {
            self.listener.info_changed(info);
        }
        drop(out);
        self.tick(ticks);
        self.search();
    }

    /// 重新数一遍推给界面；更早的还没查完接着问主机，停的那一处还没读到就往前读。
    fn search(self: &Arc<Self>) {
        let out = self.out.lock().unwrap();
        let (look, items, ask, reach) = {
            let mut state = self.state.lock().unwrap();
            let Open {
                core,
                conn,
                transcript,
                still,
                find: Some(finding),
                loaded: true,
                ..
            } = &mut *state
            else {
                return;
            };
            finding.find.sync(&core.chat, &finding.from);
            let conn = conn.clone().or_else(|| transcript.clone());
            let ask = conn.and_then(|conn| {
                let next = finding.find.next()?;
                let ask = FindAsk {
                    id: self.id.clone(),
                    reference: still.as_ref().and_then(|still| still.reference.clone()),
                    sub: self.sub.clone(),
                    query: next.query,
                    before: next.before,
                };
                Some((next.turn, conn.chat_find(&ask)))
            });
            let look = finding.look();
            let reach = look.reach && finding.stuck != Some(look.turn) && !core.older;
            (look, finding.find.items(), ask, reach)
        };
        let turn = look.turn;
        self.listener.find_changed(look, items);
        drop(out);
        if let Some((turn, call)) = ask {
            let weak = Arc::downgrade(self);
            runtime().spawn(async move {
                let found = call.await;
                let Some(shared) = weak.upgrade() else {
                    return;
                };
                if let Some(finding) = &mut shared.state.lock().unwrap().find {
                    match found {
                        Ok(found) => finding.find.came(turn, found),
                        Err(err) => finding.find.broke(turn, &format!("{err:#}")),
                    }
                }
                shared.search();
            });
        }
        if reach {
            self.older(REACH, move |shared, read| {
                // 没读成、没读到更早的：不再试
                if !read && let Some(finding) = &mut shared.state.lock().unwrap().find {
                    finding.stuck = Some(turn);
                }
            });
        }
    }

    /// 读更早的 `limit` 条接在前面，读完调 `then`（读到了没有）再重排。没读成的告诉界面。
    fn older(
        self: &Arc<Self>,
        limit: usize,
        then: impl FnOnce(&Shared, bool) + std::marker::Send + 'static,
    ) {
        let (call, before) = {
            let mut state = self.state.lock().unwrap();
            if state.core.older || state.core.chat.first == 0 {
                return;
            }
            let before = state.core.chat.first;
            let call = match (&state.transcript, &state.conn) {
                (Some(conn), _) => page_of(
                    conn,
                    state.reference(),
                    (&self.id, &self.sub),
                    before,
                    limit,
                ),
                (None, Some(conn)) => conn.agent_history(&HistoryAsk {
                    id: self.id.clone(),
                    sub: self.sub.clone(),
                    before,
                    limit,
                }),
                (None, None) => return,
            };
            state.core.older = true;
            (call, before)
        };
        self.schedule();
        let weak = Arc::downgrade(self);
        runtime().spawn(async move {
            let result = call.await;
            let Some(shared) = weak.upgrade() else {
                return;
            };
            let (read, failed) = {
                let mut state = shared.state.lock().unwrap();
                state.core.older = false;
                match result {
                    // 这期间整份重推过（重连）：对不上就不接
                    Ok(history) if state.core.chat.first == before => {
                        let read = history.first < before;
                        let mut items = history.items;
                        items.append(&mut state.core.chat.items);
                        state.core.chat.items = items;
                        state.core.chat.first = history.first;
                        (read, None)
                    }
                    Ok(_) => (true, None),
                    Err(err) => (
                        false,
                        Some(tf!("无法读取更早的对话：{err}", err = format!("{err:#}"))),
                    ),
                }
            };
            if let Some(message) = failed {
                log::warn!("Chat: {message}");
                shared.listener.failed(message, false);
            }
            then(&shared, read);
            shared.schedule();
        });
    }

    /// 干活、等代理时每秒重算一次（「正在处理 · 12 秒」）；闲下来就停。
    fn tick(self: &Arc<Self>, on: bool) {
        let mut state = self.state.lock().unwrap();
        match (on, state.ticker.is_some()) {
            (true, false) => {
                let weak = Arc::downgrade(self);
                state.ticker = Some(runtime().spawn(async move {
                    loop {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        let Some(shared) = weak.upgrade() else {
                            return;
                        };
                        shared.schedule();
                    }
                }));
            }
            (false, true) => {
                if let Some(ticker) = state.ticker.take() {
                    ticker.abort();
                }
            }
            _ => {}
        }
    }

    fn conn(&self) -> Option<Arc<Connection>> {
        self.state.lock().unwrap().conn.clone()
    }

    /// 发出一个请求，没成功时告诉界面。
    fn call<F>(self: &Arc<Self>, call: F)
    where
        F: std::future::Future<Output = anyhow::Result<()>> + std::marker::Send + 'static,
    {
        self.call_as(call, |err| err)
    }

    /// 同 [`Self::call`]，`say` 把错误写成给人看的那句。会话页关掉以后才有结果的也告诉界面。
    fn call_as<F>(self: &Arc<Self>, call: F, say: fn(String) -> String)
    where
        F: std::future::Future<Output = anyhow::Result<()>> + std::marker::Send + 'static,
    {
        let listener = self.listener.clone();
        runtime().spawn(async move {
            if let Err(err) = call.await {
                log::warn!("Chat: {err:#}");
                listener.failed(say(format!("{err:#}")), agent::swappable(&err));
            }
        });
    }
}

/// 第 `turn` 次交出去的 `text` 带着 `files`：逐个传到主机，传完了把路径接在话后面交出去（`post`）。点了取消、
/// 有一个没传上去的不发，话退回去。
async fn upload<S, T>(
    shared: Weak<Shared>,
    listener: Arc<dyn ChatListener>,
    (turn, text): (u32, String),
    (files, stop): (send::Opened, Arc<SendStop>),
    put: impl Fn(&str, UploadSource) -> S,
    post: impl FnOnce(String) -> BoxFuture<'static, anyhow::Result<T>>,
) where
    S: Stream<Item = anyhow::Result<UploadItem>> + Unpin,
{
    let count = files.len() as u32;
    let put = send::put(files, put, |index, sent, total| {
        listener.uploading(turn, index, sent, total);
    });
    // 换掉正在发的那一条上写的
    let show = |text: Option<&str>| {
        if let Some(shared) = shared.upgrade() {
            shared.state.lock().unwrap().core.pending = text.map(|text| Pending::new(text.into()));
            shared.schedule();
        }
    };
    let paths = match stop.unless(put).await {
        Some((paths, None)) => paths,
        gone => {
            show(None);
            let failed = gone.and_then(|(_, failed)| failed).unwrap_or_default();
            log::warn!("Chat: file upload failed: {failed}");
            return listener.unsent(turn, text, failed, false);
        }
    };
    listener.uploading(turn, count, 0, 0);
    // 对话里认得出发出去的这一条
    let said = agent::with_paths(&text, &paths);
    show(Some(&said));
    let call = post(said.clone());
    deliver(shared.clone(), listener, turn, text, said, call).await;
}

/// 等第 `turn` 次交出去的 `said` 的结果，告诉界面；没成的退回 `text`（没接文件路径的）。会话页关掉了（`shared`
/// 没了）照样告诉：不然这句话就没了。
async fn deliver<T>(
    shared: Weak<Shared>,
    listener: Arc<dyn ChatListener>,
    turn: u32,
    text: String,
    said: String,
    call: impl std::future::Future<Output = anyhow::Result<T>>,
) {
    let sent = call.await;
    if let Some(shared) = shared.upgrade() {
        {
            let pending = &mut shared.state.lock().unwrap().core.pending;
            match &sent {
                Ok(_) => {
                    if let Some(one) = pending.as_mut().filter(|one| one.text == said) {
                        one.taken = Some(Instant::now());
                    }
                }
                // 不再显示成正在发
                Err(_) => drop(pending.take_if(|one| one.text == said)),
            }
        }
        shared.schedule();
    }
    settled(&*listener, turn, text, sent, |err| {
        tf!("发送失败：{err}", err)
    });
}

/// 第 `turn` 次交出去的 `text` 成没成，告诉界面；`say` 把错误写成给人看的那句。
fn settled<T>(
    listener: &dyn ChatListener,
    turn: u32,
    text: String,
    sent: anyhow::Result<T>,
    say: impl Fn(String) -> String,
) {
    match sent {
        Ok(_) => listener.taken(turn),
        Err(err) => {
            log::warn!("Chat: delivery failed: {err:#}");
            let swap = agent::swappable(&err);
            // 键盘被终端里的框占着：那张卡片已经说明了
            let why = match agent::held(&err) {
                true => tr("消息未发送").to_string(),
                false => say(format!("{err:#}")),
            };
            listener.unsent(turn, text, why, swap);
        }
    }
}

fn unlinked() -> anyhow::Error {
    anyhow::anyhow!(tr("主机未连接"))
}

/// 最下面那一行里的时间在走：在干活、在启动（等代理写着等了多久）。没起来的不走。
fn ticks(info: &ChatInfo) -> bool {
    let busy = (info.activity.as_ref()).is_some_and(|line| line.kind != ActivityKind::Fail);
    busy || !info.subs.is_empty()
}

impl Shared {
    /// 查找栏开着时改一下它，重新推给界面。
    fn finding(self: &Arc<Self>, change: impl FnOnce(&mut Finding)) {
        if let Some(finding) = &mut self.state.lock().unwrap().find {
            change(finding);
        }
        self.search();
    }
}

/// 最近看过的对话的内容：再打开时先画着
static RECENT: std::sync::LazyLock<Mutex<fr_front::recent::Recent<String>>> =
    std::sync::LazyLock::new(Default::default);

impl Drop for Shared {
    fn drop(&mut self) {
        let state = self.state.get_mut().unwrap();
        if let Some(key) = state.recent.take() {
            let last = std::mem::take(&mut state.core.chat);
            RECENT.lock().unwrap().put(key, last);
        }
        for task in [state.pump.take(), state.ticker.take()]
            .into_iter()
            .flatten()
        {
            task.abort();
        }
    }
}

/// 收事件。断了、会话结束了、换了一轮接法就停。
async fn pump(
    weak: Weak<Shared>,
    conn: Arc<Connection>,
    mut stream: fr_channel::AgentStream,
    round: u64,
) {
    while let Some(item) = stream.next().await {
        let Some(shared) = weak.upgrade() else {
            return;
        };
        if !shared.current(round) {
            return;
        }
        match item {
            Ok(events) => shared.apply(events),
            Err(err) => {
                let phase = match conn.is_alive() {
                    true => TermPhase::Lost {
                        reason: format!("{err:#}"),
                    },
                    false => TermPhase::Connecting,
                };
                shared.set_phase(phase);
                return;
            }
        }
    }
    // 流正常结束：会话结束了（归档的推完整份就结束，不算；子会话看着的照旧）
    if let Some(shared) = weak.upgrade()
        && shared.current(round)
        && shared.sub.is_empty()
        && !shared.state.lock().unwrap().core.archived
    {
        shared.set_phase(TermPhase::exited());
    }
}

#[derive(uniffi::Object)]
pub struct ChatHandle {
    pub(crate) shared: Arc<Shared>,
}

impl ChatHandle {
    fn reply(&self, turn: u32, answer: Answer, typed: String) {
        let listener = self.shared.listener.clone();
        let Some(conn) = self.shared.conn() else {
            let sent = Err::<(), _>(unlinked());
            return settled(&*listener, turn, typed, sent, |err| err);
        };
        let call = conn.agent_answer(&answer);
        runtime().spawn(async move { settled(&*listener, turn, typed, call.await, |err| err) });
    }
}

/// 提问的答案：勾了的、自己写的合起来，还差什么写出来（[`fr_front::asked::said`]）。
#[uniffi::export]
pub fn ask_said(
    picks: Vec<fr_front::asked::AskPick>,
    typed: String,
    later: bool,
) -> fr_front::asked::AskSaid {
    fr_front::asked::said(&picks, &typed, later)
}

#[uniffi::export]
impl ChatHandle {
    /// 对话里的一张图（[`ImageRef::id`]）。
    pub fn image(&self, image: String) -> Result<Vec<u8>, CoreError> {
        let shot = self.shared.state.lock().unwrap().shot();
        let (conn, talk) = shot.ok_or_else(unlinked)?;
        let call = conn.agent_image(&self.shared.id, &self.shared.sub, &image, talk.as_ref());
        Ok(runtime().block_on(call)?.1)
    }

    /// 说一句话（干活时说的排队或插进这一轮；休眠了的先恢复）。图片随话发，`files` 先传到主机，路径接在话
    /// 后面；给回的用来取消上传。`turn`：界面数的第几次，结果带着它（[`ChatListener::taken`]、
    /// [`ChatListener::unsent`]）。
    pub fn send(
        &self,
        turn: u32,
        text: String,
        images: Vec<ImageInput>,
        files: Vec<SendFile>,
    ) -> Arc<SendStop> {
        let listener = self.shared.listener.clone();
        let stop = Arc::new(SendStop::default());
        let files = send::open(files);
        let Some(conn) = self.shared.conn() else {
            let sent = Err::<(), _>(unlinked());
            settled(&*listener, turn, text, sent, |err| {
                tf!("发送失败：{err}", err)
            });
            return stop;
        };
        let asked = match images.is_empty() && files.is_empty() && self.shared.sub.is_empty() {
            true => {
                let state = self.shared.state.lock().unwrap();
                fr_front::chat::aside_of(&state.core.chat, &text)
            }
            false => None,
        };
        // 旁问（`/btw …`）：不进对话，不淡显
        if let Some(asked) = asked {
            let call = conn.agent_aside(&agent::AsideAsk {
                id: self.shared.id.clone(),
                act: agent::AsideAct::Ask,
                text: asked,
            });
            runtime().spawn(async move {
                settled(&*listener, turn, text, call.await, |err| err);
            });
            return stop;
        }
        // 手机上没有对话的设置：照主机记着的
        let send = agent::Send {
            id: self.shared.id.clone(),
            sub: self.shared.sub.clone(),
            text: text.clone(),
            images: send::images(images),
        };
        // 只有文件的：传完之前先写文件名
        let shown = match text.is_empty() {
            true => (files.iter().map(|(name, _)| name.as_str()))
                .collect::<Vec<_>>()
                .join("\n"),
            false => text.clone(),
        };
        self.shared.state.lock().unwrap().core.pending = Some(Pending::new(shown));
        self.shared.schedule();
        let weak = Arc::downgrade(&self.shared);
        if files.is_empty() {
            let call = conn.agent_send(&send);
            runtime().spawn(deliver(weak, listener, turn, text.clone(), text, call));
            return stop;
        }
        let (words, files) = ((turn, text), (files, stop.clone()));
        runtime().spawn(async move {
            let put = |name: &str, source| conn.upload(name, source);
            let post = |text| conn.agent_send(&agent::Send { text, ..send });
            upload(weak, listener, words, files, put, post).await;
        });
        stop
    }

    /// 回答确认：选了 `choice`；`message` 是拒绝时附的话，没答成的退回输入框。`turn` 同 [`Self::send`]。
    pub fn answer(&self, turn: u32, ask: String, choice: String, message: String) {
        let answer = Answer {
            id: self.shared.id.clone(),
            ask,
            choice,
            message: message.clone(),
            ..Answer::default()
        };
        self.reply(turn, answer, message);
    }

    /// 回答提问：每个问题选的（或自己写的）；全空是跳过。`typed`：里面在输入框写的，没答成的退回去。
    pub fn answer_questions(
        &self,
        turn: u32,
        ask: String,
        answers: Vec<Vec<String>>,
        typed: String,
    ) {
        let answer = Answer {
            id: self.shared.id.clone(),
            ask,
            answers,
            ..Answer::default()
        };
        self.reply(turn, answer, typed);
    }

    /// 照着终端画面按键、输入文字：一下一下照先后写。没写成的说一声。
    pub fn touch(&self, ask: String, keys: Vec<String>, text: String) {
        let answer = Answer {
            id: self.shared.id.clone(),
            ask,
            keys,
            text,
            ..Answer::default()
        };
        {
            let mut touches = self.shared.touches.lock().unwrap();
            touches.0.push_back(answer);
            if std::mem::replace(&mut touches.1, true) {
                return;
            }
        }
        let shared = self.shared.clone();
        runtime().spawn(async move {
            loop {
                let next = {
                    let mut touches = shared.touches.lock().unwrap();
                    let next = touches.0.pop_front();
                    touches.1 = next.is_some();
                    next
                };
                let Some(answer) = next else { return };
                let done = match shared.conn() {
                    Some(conn) => conn.agent_answer(&answer).await.map(|_| ()),
                    None => Err(unlinked()),
                };
                if let Err(err) = done {
                    shared.touches.lock().unwrap().0.clear();
                    let why = tf!("回答失败：{err}", err = format!("{err:#}"));
                    (shared.listener).failed(why, agent::swappable(&err));
                }
            }
        });
    }

    /// 编号是 `item` 的那条消息、回复、计划的原文；没有的是空的。
    pub fn said(&self, item: String) -> String {
        let state = self.shared.state.lock().unwrap();
        state.core.said(&item).unwrap_or_default().to_string()
    }

    /// 停下这一轮。
    pub fn stop(&self) {
        if let Some(conn) = self.shared.conn() {
            let stop = agent::Stop {
                id: self.shared.id.clone(),
                sub: self.shared.sub.clone(),
            };
            self.shared.call(conn.agent_stop(&stop));
        }
    }

    /// 排着队的话马上交给程序。
    pub fn push(&self) {
        if let Some(conn) = self.shared.conn() {
            let call = conn.agent_push(&self.shared.id);
            (self.shared).call_as(call, |err| tf!("发送失败：{err}", err));
        }
    }

    /// 旁问的卡片：收起，或者把最新的一条交给子任务（`fork`）。
    pub fn aside_done(&self, fork: bool) {
        if let Some(conn) = self.shared.conn() {
            let act = match fork {
                true => agent::AsideAct::Fork,
                false => agent::AsideAct::Close,
            };
            let call = conn.agent_aside(&agent::AsideAsk {
                id: self.shared.id.clone(),
                act,
                text: String::new(),
            });
            (self.shared).call_as(call, |err| err);
        }
    }

    /// 「重置后继续」。
    pub fn go_on(&self, on: bool) {
        if let Some(conn) = self.shared.conn() {
            let call = conn.agent_go_on(&self.shared.id, on);
            (self.shared).call_as(call, |err| tf!("设置失败：{err}", err));
        }
    }

    /// 没起来的再来一次。
    pub fn restart(&self) {
        if let Some(conn) = self.shared.conn() {
            self.shared.call(conn.agent_restart(&self.shared.id));
        }
    }

    /// 新建的对话在等代理：不等了，算没起来。
    pub fn cancel_launch(&self) {
        if let Some(conn) = self.shared.conn() {
            let call = conn.cancel_launch(&self.shared.id);
            let call = async move { call.await.map(|_| ()) };
            (self.shared).call_as(call, |err| tf!("取消失败：{err}", err));
        }
    }

    /// 换模型、思考深度、速度、模式时列的。
    pub fn settings(&self) -> ChatSettings {
        self.shared.state.lock().unwrap().core.settings()
    }

    /// 选模型的部件从哪读（交给 [`crate::pick::ai_look`]）：会话自己报的。命令、模式不带上，那里用不着。
    pub fn models(&self) -> String {
        let state = self.shared.state.lock().unwrap();
        let caps = &state.core.chat.caps;
        crate::pick::text(&AiSource::Caps {
            caps: Box::new(Caps {
                models: caps.models.clone(),
                tier: caps.tier.clone(),
                ..Caps::default()
            }),
            live: true,
        })
    }

    /// 换一样（干活时下一次请求起生效）。会话报回来以后输入框上方跟着变。
    pub fn set(&self, change: ChatChange) {
        let Some(conn) = self.shared.conn() else {
            return;
        };
        let mut set = Set {
            id: self.shared.id.clone(),
            ..Set::default()
        };
        match change {
            ChatChange::Model { id } => set.model = Some(id),
            ChatChange::Effort { level } => set.effort = Some(level),
            ChatChange::Tier { id } => set.tier = Some(id),
            ChatChange::Mode { id } => set.mode = Some(id),
        }
        log::info!(
            "Chat: switching to {:?} {:?} {:?} {:?}",
            set.model,
            set.effort,
            set.tier,
            set.mode
        );
        (self.shared).call_as(conn.agent_set(&set), |err| tf!("更换失败：{err}", err));
    }

    /// 读更早的一段对话，接在前面（[`ChatInfo::older`] 时才有）。没读到告诉界面。
    pub fn load_older(&self) {
        self.shared.older(HISTORY_PAGE, |_, _| {});
    }

    /// 「在此对话中搜索」：打开、改了字。`item`：从搜索结果来的，停在这一条；`from`：视野里的头一条，从它起往
    /// 后停。结果推给 [`ChatListener::find_changed`]。
    pub fn find(&self, query: String, item: String, from: String) {
        {
            let mut state = self.shared.state.lock().unwrap();
            match &mut state.find {
                Some(finding) => {
                    finding.find.set(&query);
                    finding.from = from;
                }
                None => {
                    state.find = Some(Finding {
                        find: TalkFind::at(&query, &item),
                        from,
                        stuck: None,
                    });
                }
            }
        }
        self.shared.search();
    }

    /// 下一处（1）、上一处（-1）。
    pub fn find_step(&self, by: i32) {
        self.shared.finding(|finding| finding.find.step(by));
    }

    /// 更早的没查成：重试。
    pub fn find_again(&self) {
        self.shared.finding(|finding| {
            finding.find.again();
            finding.stuck = None;
        });
    }

    /// 关掉查找栏。
    pub fn find_end(&self) {
        self.shared.state.lock().unwrap().find = None;
    }
}

/// 只看的对话的一页：外部对话照 `reference` 读，别的（休眠的、归档的、任务的一次运行）照编号 `id`；`sub`：它派出去的
/// 那个子会话的，空着是它自己的。
fn page_of(
    conn: &Connection,
    reference: Option<serde_json::Value>,
    (id, sub): (&str, &str),
    before: usize,
    limit: usize,
) -> BoxFuture<'static, anyhow::Result<agent::History>> {
    match reference {
        Some(reference) => conn.chat_read(&ReadAsk {
            reference,
            sub: sub.to_string(),
            before,
            limit,
        }),
        None => conn.term_transcript(&HistoryAsk {
            id: id.to_string(),
            sub: sub.to_string(),
            before,
            limit,
        }),
    }
}

/// 画出来的一段字 `text` 里 `query` 的各处：从第几个 UTF-16 单位到第几个，一对一对排。
#[uniffi::export]
pub fn find_marks(query: String, text: String) -> Vec<u32> {
    let marks = Word::new(&query).map(|word| word.marks(&text).collect::<Vec<_>>());
    find::utf16(&text, marks.unwrap_or_default())
}

/// 停着的那一处画在哪（[`find::drawn`]）：`texts` 是那一条画出来的各段字。
#[uniffi::export]
pub fn find_spot(look: FindLook, texts: Vec<String>) -> Option<FindSpot> {
    find::drawn(&look, &texts)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Quiet;

    impl ChatListener for Quiet {
        fn rows_changed(&self, _from: u32, _rows: Vec<ChatRow>) {}
        fn info_changed(&self, _info: ChatInfo) {}
        fn phase_changed(&self, _phase: TermPhase) {}
        fn failed(&self, _message: String, _swap: bool) {}
        fn taken(&self, _turn: u32) {}
        fn uploading(&self, _turn: u32, _index: u32, _sent: u64, _total: u64) {}
        fn unsent(&self, _turn: u32, _text: String, _message: String, _swap: bool) {}
        fn find_changed(&self, _look: FindLook, _items: Vec<String>) {}
    }

    /// 记下交出去的有什么结果
    #[derive(Default)]
    struct Sends(Mutex<Vec<String>>);

    impl ChatListener for Sends {
        fn rows_changed(&self, _from: u32, _rows: Vec<ChatRow>) {}
        fn info_changed(&self, _info: ChatInfo) {}
        fn phase_changed(&self, _phase: TermPhase) {}
        fn failed(&self, message: String, _swap: bool) {
            self.0.lock().unwrap().push(message);
        }
        fn taken(&self, turn: u32) {
            self.0.lock().unwrap().push(format!("{turn} 收下了"));
        }
        fn uploading(&self, turn: u32, index: u32, sent: u64, total: u64) {
            let line = format!("{turn} 传第 {index} 个：{sent}/{total}");
            self.0.lock().unwrap().push(line);
        }
        fn unsent(&self, turn: u32, text: String, message: String, _swap: bool) {
            let line = format!("{turn} 退回「{text}」：{message}");
            self.0.lock().unwrap().push(line);
        }
        fn find_changed(&self, _look: FindLook, _items: Vec<String>) {}
    }

    #[test]
    fn 会话页关掉以后才没发成的_字照样退回() {
        let heard = Arc::new(Sends::default());
        let shared = Shared::new("c1", "", "/w", heard.clone());
        let send = |turn: u32, sent: anyhow::Result<()>| {
            let call = std::future::ready(sent);
            deliver(
                Arc::downgrade(&shared),
                heard.clone(),
                turn,
                "改一下".into(),
                "改一下".into(),
                call,
            )
        };
        let (taken, broken) = (send(1, Ok(())), send(2, Err(anyhow::anyhow!("已断开"))));
        drop(shared);
        runtime().block_on(taken);
        runtime().block_on(broken);
        assert_eq!(
            *heard.0.lock().unwrap(),
            ["1 收下了", "2 退回「改一下」：发送失败：已断开"]
        );
    }

    #[test]
    fn 没连着时打开的外部对话_记着连上以后读() {
        let board = Arc::new(crate::app::tests::Seen::default());
        let core = crate::app::Core::new(String::new(), "zh".into(), board);
        let talk = fr_front::talks::Outside {
            reference: serde_json::json!({"file": "a.jsonl"}),
            program: Program::CLAUDE.id.into(),
            cwd: "/w".into(),
            ..Default::default()
        };
        let talk = serde_json::to_string(&talk).unwrap();
        let handle = core.open_outside_chat("nas".into(), talk, String::new(), Arc::new(Quiet));
        let unread = handle.shared.state.lock().unwrap().unread().unwrap();
        assert_eq!(unread.agent, Program::CLAUDE);
        assert_eq!(unread.reference.unwrap()["file"], "a.jsonl");
        // 认不出是哪个程序的：连上也读不了
        let handle =
            core.open_outside_chat("nas".into(), "{}".into(), String::new(), Arc::new(Quiet));
        assert!(handle.shared.state.lock().unwrap().unread().is_none());
    }

    #[test]
    fn 没连着时发的退回_不悄悄丢() {
        let heard = Arc::new(Sends::default());
        let shared = Shared::new("c1", "", "/w", heard.clone());
        let handle = ChatHandle { shared };
        handle.send(7, "改一下".into(), Vec::new(), Vec::new());
        assert_eq!(
            *heard.0.lock().unwrap(),
            ["7 退回「改一下」：发送失败：主机未连接"]
        );
        // 拒绝时写的说明、提问里自己写的同样
        handle.answer(8, "a1".into(), "deny".into(), "别动它".into());
        handle.answer_questions(9, "a2".into(), vec![vec!["蓝".into()]], "蓝".into());
        assert_eq!(
            heard.0.lock().unwrap()[1..],
            ["8 退回「别动它」：主机未连接", "9 退回「蓝」：主机未连接"]
        );
    }

    #[test]
    fn 带文件的_传完把路径接在话后面发_没成的退回原话() {
        let heard = Arc::new(Sends::default());
        let shared = Shared::new("c1", "", "/w", heard.clone());
        let pending = || {
            let state = shared.state.lock().unwrap();
            state.core.pending.as_ref().map(|one| one.text.clone())
        };
        let stop = Arc::new(SendStop::default());
        // 发 `names`，主机收下、没收下（`sent`）；给回发出去的话、那时对话里正在发的那一条
        let go = |turn: u32, text: &str, names: &[&str], sent: Result<(), &'static str>| {
            let files = (names.iter())
                .map(|name| (name.to_string(), Ok(UploadSource::Bytes(vec![0; 3]))))
                .collect();
            let put = |name: &str, _| {
                futures::stream::iter(match name {
                    "坏.log" => vec![Err(anyhow::anyhow!("磁盘已满"))],
                    _ => vec![
                        Ok(UploadItem::Progress { sent: 3, total: 3 }),
                        Ok(UploadItem::Done(format!("/drop/{name}"))),
                    ],
                })
            };
            let mut said = None;
            let post = |text: String| {
                said = Some((text, pending()));
                let sent = sent.map_err(|err| anyhow::anyhow!(err));
                Box::pin(std::future::ready(sent)) as BoxFuture<_>
            };
            let (words, files) = ((turn, text.to_string()), (files, stop.clone()));
            let weak = Arc::downgrade(&shared);
            runtime().block_on(upload(weak, heard.clone(), words, files, put, post));
            said
        };
        let take = || std::mem::take(&mut *heard.0.lock().unwrap());
        let both = |text: &str| Some((text.to_string(), Some(text.to_string())));

        let said = go(1, "看看", &["a.txt", "b.pdf"], Ok(()));
        assert_eq!(said, both("看看\n\n/drop/a.txt\n/drop/b.pdf"));
        assert_eq!(
            take(),
            [
                "1 传第 0 个：3/3",
                "1 传第 1 个：3/3",
                "1 传第 2 个：0/0",
                "1 收下了"
            ]
        );
        assert!(pending().is_some(), "收下了，等对话里出现这一条");
        // 只有文件、没写字
        assert_eq!(go(2, "", &["a.txt"], Ok(())), both("/drop/a.txt"));
        take();
        // 主机没收下：退回的是原话，不带路径
        let said = go(3, "看看", &["a.txt"], Err("已断开"));
        assert_eq!(said, both("看看\n\n/drop/a.txt"));
        assert_eq!(take().last().unwrap(), "3 退回「看看」：发送失败：已断开");
        assert_eq!(pending(), None);
        // 有一个没传上去：不发
        assert_eq!(go(4, "看看", &["a.txt", "坏.log"], Ok(())), None);
        assert_eq!(
            take().last().unwrap(),
            "4 退回「看看」：坏.log 上传失败：磁盘已满"
        );
        assert_eq!(pending(), None);
        // 点了取消：退回，没有原因
        stop.stop();
        assert_eq!(go(5, "看看", &["a.txt"], Ok(())), None);
        assert_eq!(take(), ["5 退回「看看」："]);
    }

    /// 记下推来的行、状态
    #[derive(Default)]
    struct Shows(Mutex<(Vec<ChatRow>, Option<ChatInfo>)>);

    impl ChatListener for Shows {
        fn rows_changed(&self, from: u32, rows: Vec<ChatRow>) {
            let shown = &mut self.0.lock().unwrap().0;
            shown.truncate(from as usize);
            shown.extend(rows);
        }
        fn info_changed(&self, info: ChatInfo) {
            self.0.lock().unwrap().1 = Some(info);
        }
        fn phase_changed(&self, _phase: TermPhase) {}
        fn failed(&self, _message: String, _swap: bool) {}
        fn taken(&self, _turn: u32) {}
        fn uploading(&self, _turn: u32, _index: u32, _sent: u64, _total: u64) {}
        fn unsent(&self, _turn: u32, _text: String, _message: String, _swap: bool) {}
        fn find_changed(&self, _look: FindLook, _items: Vec<String>) {}
    }

    #[test]
    fn 子任务的对话_排着的照画_能发话能停_做完了只看() {
        let shown = Arc::new(Shows::default());
        let shared = Shared::new("c1", "s1", "/w", shown.clone());
        let info = agent::Info {
            agent: Program::CLAUDE,
            status: Status::Running,
            side: Some(agent::SideCan {
                say: true,
                stop: true,
                why: String::new(),
            }),
            queued: vec![agent::Queued {
                id: "q1".into(),
                text: "看看 b.txt".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let snapshot = agent::Snapshot {
            info: info.clone(),
            ..Default::default()
        };
        shared.apply(vec![Event::Snapshot(Box::new(snapshot))]);
        shared.push();
        let now = || {
            let (rows, info) = &*shown.0.lock().unwrap();
            let info = info.clone().unwrap();
            let queued = (rows.iter())
                .filter(|row| matches!(row, ChatRow::Queued { .. }))
                .count();
            let stop = info.activity.is_some_and(|now| now.stop);
            (queued, info.busy, info.say, info.stop, stop)
        };
        assert_eq!(now(), (1, true, true, true, true));
        let over = agent::Info {
            status: Status::Idle,
            side: None,
            queued: Vec::new(),
            ..info
        };
        shared.apply(vec![Event::Info(Box::new(over))]);
        shared.push();
        assert_eq!(now(), (0, false, false, false, false));
    }

    /// 记下查找栏推了什么
    #[derive(Default)]
    struct Finds(Mutex<Vec<(FindLook, Vec<String>)>>);

    impl ChatListener for Finds {
        fn rows_changed(&self, _from: u32, _rows: Vec<ChatRow>) {}
        fn info_changed(&self, _info: ChatInfo) {}
        fn phase_changed(&self, _phase: TermPhase) {}
        fn failed(&self, _message: String, _swap: bool) {}
        fn taken(&self, _turn: u32) {}
        fn uploading(&self, _turn: u32, _index: u32, _sent: u64, _total: u64) {}
        fn unsent(&self, _turn: u32, _text: String, _message: String, _swap: bool) {}
        fn find_changed(&self, look: FindLook, items: Vec<String>) {
            self.0.lock().unwrap().push((look, items));
        }
    }

    #[test]
    fn 从搜索结果来的停在那一条_读到对话以后才数_改了字从视野里起() {
        let heard = Arc::new(Finds::default());
        let shared = Shared::new("c1", "", "/w", heard.clone());
        let handle = ChatHandle {
            shared: shared.clone(),
        };
        handle.find("重试".into(), "c".into(), String::new());
        assert!(heard.0.lock().unwrap().is_empty(), "还没读到对话");
        let item = |id: &str, text: &str| agent::Item {
            id: id.into(),
            body: agent::Body::Assistant { text: text.into() },
            ..Default::default()
        };
        let snapshot = agent::Snapshot {
            info: agent::Info {
                agent: Program::CLAUDE,
                status: Status::Idle,
                ..Default::default()
            },
            items: vec![
                item("a", "先重试一次"),
                item("b", "超时"),
                item("c", "重试，再重试"),
            ],
            ..Default::default()
        };
        shared.apply(vec![Event::Snapshot(Box::new(snapshot))]);
        shared.push();
        let last = || heard.0.lock().unwrap().last().cloned().unwrap();
        let (look, items) = last();
        assert_eq!((look.item.as_str(), look.count.as_str()), ("c", "2 / 3"));
        assert_eq!(items, ["a", "c"]);
        handle.find_step(1);
        assert_eq!((last().0.item.as_str(), last().0.nth), ("c", 1));
        handle.find_step(1);
        assert_eq!(last().0.item, "a", "到头接着另一头");
        handle.find("超时".into(), String::new(), "a".into());
        assert_eq!(last().0.item, "b");
        // 关掉以后不再推
        handle.find_end();
        let heard_so_far = heard.0.lock().unwrap().len();
        shared.push();
        assert_eq!(heard.0.lock().unwrap().len(), heard_so_far);
    }

    #[test]
    fn 往前没读成的不再试_再停一次才试() {
        let mut finding = Finding {
            find: TalkFind::at("重试", ""),
            from: String::new(),
            stuck: None,
        };
        // 手上的从第 50 条起，更早的第 10 条里有一处
        let state = agent::State {
            first: 50,
            items: vec![agent::Item {
                id: "z".into(),
                body: agent::Body::Assistant {
                    text: "重试".into(),
                },
                ..Default::default()
            }],
            ..Default::default()
        };
        finding.find.sync(&state, "");
        let next = finding.find.next().unwrap();
        let hits = vec![fr_core::talk_search::FindHit {
            item: "k".into(),
            count: 1,
        }];
        let found = fr_core::talk_search::Finds { hits, first: 0 };
        finding.find.came(next.turn, found);
        finding.find.step(-1);
        let look = finding.look();
        assert!(look.reach && look.busy);
        finding.stuck = Some(look.turn);
        assert!(!finding.look().busy, "没读成：不转圈了");
        finding.find.step(1);
        finding.find.step(1);
        assert!(finding.look().busy, "再停到它：再试");
    }

    #[test]
    fn 最下面一行的时间_干活_启动_等代理时在走_没起来_闲着的不走() {
        let shared = Shared::new("c1", "", "/w", Arc::new(Quiet));
        let ticking = |status: Status, wait: Option<fr_core::proxy::Wait>| {
            let snapshot = agent::Snapshot {
                info: agent::Info {
                    agent: Program::CLAUDE,
                    status,
                    wait,
                    ..Default::default()
                },
                ..Default::default()
            };
            shared.apply(vec![Event::Snapshot(Box::new(snapshot))]);
            shared.push();
            shared.state.lock().unwrap().ticker.is_some()
        };
        let wait = || Some(fr_core::proxy::Wait::default());
        assert!(ticking(Status::Running, None));
        assert!(!ticking(Status::Idle, None));
        assert!(ticking(Status::Starting, None));
        assert!(!ticking(Status::Failed, None));
        // 等代理时程序还没起来，写着等了多久
        assert!(ticking(Status::Starting, wait()));
        assert!(!ticking(Status::Failed, None));
    }
}
