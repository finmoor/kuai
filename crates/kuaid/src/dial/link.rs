//! 到一台主机的一条链路：这台电脑的 kuaid 是那头 kuaid 的客户端。
//!
//! 链路自己的连接（不带 `scope` 的消息）用来开、关虚拟连接；经它连那台主机的各个前端各占一个
//! `scope`，两头的消息原样来回转，这里不解析。读的线程不停：主机发给哪个前端的就放进哪个前端的队列
//! （[`Sink::frame`]），一个前端收得慢、积多了只断开它，不拖住别的。往主机写在锁下直接写，主机收得慢
//! 时发的那个前端跟着慢下来。
//!
//! 连那台主机名下的主机（`sa>sb`）也在链路自己的连接上：请它起 ssh 连过去（[`Link::relay`]），这个
//! ssh 的标准输入输出经这条链路来回转，在上面照常装、启动、握手，成了另一条链路。转发名下那台的端口
//! 也是：请它转到它那边（[`Link::stream`]）。

use crate::sync::{CondvarExt as _, LockExt as _};
use std::collections::HashMap;
use std::io::{BufReader, BufWriter, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use fr_core::i18n::tr;
use fr_core::protocol::{
    self, ApiError, Ask, RawFrame, Request, Response, Scope, ScopeOpen, method as m,
};
use fr_core::tf;
use serde_json::{Value, json};

use super::pipes::{Ctl, Pipes};
use super::start::{Ready, StderrLog};
use super::window::{self, Taken, Window};

/// 链路自己的连接上的请求最多等这么久
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// 那头关了以后等 ssh 自己退出（它最后说的话要等它说完）最多这么久，再不退出就结束它
const EXIT_GRACE: Duration = Duration::from_secs(2);
/// 要一条转接结束以后，那头这么久还不回话就不等了
const RELAY_REAP: Duration = Duration::from_secs(5);

/// 那台主机替转接、转发的 ssh 问的话（密码、口令、主机密钥）问谁：返回回答，None 是不答。要等人，
/// 在自己的线程里调
pub type Asker = Arc<dyn Fn(Ask) -> Option<String> + Send + Sync>;

/// 虚拟连接这一头接着的前端。
pub trait Sink: Send + Sync {
    /// 主机发来的一条消息（不带 `scope` 的一行 JSON、负载），原样给它。返回 false：它不收了
    /// （断开了，或者积得太多）。不能等：读主机的线程在调
    fn frame(&self, line: &str, payload: &[u8]) -> bool;
    /// 这条虚拟连接到头了：链路断了（`down` 是原因），或者它自己不收了（None）。告诉它一声、挂断它
    fn down(&self, down: Option<&Down>);
}

/// 链路为什么断了。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Down {
    /// 那头关了、ssh 结束了；里面是 ssh 最后说的话（可能是空的）
    Closed(String),
    /// 主机发来的消息读不了
    Broken(String),
    /// 这台电脑的 kuaid 自己收的：没人用了，或者要退出、升级
    Retired,
    /// 名单里它的地址、登录方式、跳板机改了，或者它停用、删掉了：照旧设置连着的不算数了
    Changed,
    /// 那台主机报的原因（已经是给人看的话）：经它转发它名下主机的端口，它那边停了
    Far(String),
}

impl Down {
    /// 给人看的原因（照当前线程的语言）。
    pub fn message(&self) -> String {
        match self {
            Down::Closed(said) if said.is_empty() => tr("主机连接已断开").to_string(),
            Down::Closed(said) => tf!("主机连接已断开（ssh：{said}）", said),
            Down::Broken(err) => tf!("主机连接出错：{err}", err),
            Down::Retired => tr("主机连接已关闭").to_string(),
            Down::Changed => tr("主机设置已更改，已断开").to_string(),
            Down::Far(said) => said.clone(),
        }
    }
}

pub struct Link {
    /// 那一头是哪台电脑
    pub machine: String,
    /// 它的主机编号，接通那时的
    pub codes: Vec<String>,
    writer: Mutex<Option<BufWriter<Box<dyn Write + Send>>>>,
    ctl: Arc<dyn Ctl>,
    stderr: Arc<StderrLog>,
    /// 不是 ssh 接通的：断开的原因照原话说
    reach: bool,
    /// 主机上有会话时，没人用也不收（见 [`fr_plugin::proto::ReachCommand::keep`]）
    keep: bool,
    /// 正在问主机上有没有会话
    asking: AtomicBool,
    state: Mutex<State>,
    /// 链路自己的连接上的请求编号
    next_id: AtomicU64,
    next_scope: AtomicU64,
}

struct State {
    /// 断了（原因）
    down: Option<Down>,
    scopes: HashMap<Scope, Arc<dyn Sink>>,
    /// 链路自己的连接上还没回来的请求
    calls: HashMap<u64, mpsc::Sender<Result<Value, ApiError>>>,
    /// 开着的转接，按 `relay.open` 的请求编号
    relays: HashMap<u64, RelayEnd>,
    /// 开着的流式请求，按请求编号
    streams: HashMap<u64, StreamEnd>,
    /// 用着它的：开着的虚拟连接，加上正在开的，加上开着的转接、流式请求
    users: usize,
    /// 从什么时候起没人用了
    idle_since: Option<Instant>,
}

impl State {
    /// 少了一个用着它的。
    fn release(&mut self) {
        self.users = self.users.saturating_sub(1);
        if self.users == 0 {
            self.idle_since = Some(Instant::now());
        }
    }
}

/// 一条转接这一头：那台主机起的 ssh 的输出照请求的编号一块块发回来。
struct RelayEnd {
    stdout: mpsc::Sender<Vec<u8>>,
    stderr: mpsc::Sender<Vec<u8>>,
    exit: Arc<RelayExit>,
    ask: Asker,
    /// 写过去的流量控制（`net.open` 才有）
    window: Option<Arc<Window>>,
}

impl RelayEnd {
    /// 只记头一次的退出码。
    fn finish(&self, code: Option<i32>) {
        if let Some(window) = &self.window {
            window.close();
        }
        self.exit.finish(code);
    }
}

/// 一个流式请求这一头：一块块的结果、最后的结果送到哪，那台主机替它问的话问谁。
struct StreamEnd {
    tx: mpsc::Sender<Streamed>,
    ask: Asker,
    /// 算用着这条链路；旁观的不算（见 [`Link::observe`]）
    uses: bool,
}

/// 流式请求那头来的。
#[derive(Debug)]
pub enum Streamed {
    /// 一块结果
    Chunk(Value),
    /// 到头了：结果，或者出的错
    End(Result<Value, ApiError>),
}

/// 转接的 ssh 结束了没有。
#[derive(Default)]
struct RelayExit {
    /// 结束了：退出码（被结束的、起不来的、链路断了的是 None）
    code: Mutex<Option<Option<i32>>>,
    /// 转接的那台说：它用知道的私钥口令只试了公钥认证，被拒绝了（见 [`Link::relay`]）
    keyed: Arc<AtomicBool>,
    done: Condvar,
    /// 这一头要它结束的时刻
    killed: Mutex<Option<Instant>>,
}

impl RelayExit {
    /// 只记头一次。
    fn finish(&self, code: Option<i32>) {
        self.code.locked().get_or_insert(code);
        self.done.notify_all();
    }
}

impl Link {
    /// 握手完的链路：开始读。
    pub fn start(ready: Ready) -> Arc<Link> {
        let Ready {
            reader,
            writer,
            stderr,
            ctl,
            reach,
            keep,
            machine,
            codes,
            ..
        } = ready;
        let link = Arc::new(Link {
            machine,
            codes,
            writer: Mutex::new(Some(BufWriter::with_capacity(1 << 16, writer))),
            ctl,
            stderr,
            reach,
            keep,
            asking: AtomicBool::new(false),
            state: Mutex::new(State {
                down: None,
                scopes: HashMap::new(),
                calls: HashMap::new(),
                relays: HashMap::new(),
                streams: HashMap::new(),
                users: 0,
                idle_since: Some(Instant::now()),
            }),
            next_id: AtomicU64::new(1),
            next_scope: AtomicU64::new(1),
        });
        let for_thread = link.clone();
        let spawned = std::thread::Builder::new()
            .name("kuaid-link".into())
            .spawn(move || for_thread.read_loop(reader));
        if let Err(err) = spawned {
            link.fail(Down::Broken(err.to_string()));
            link.ctl.kill();
        }
        link
    }

    fn read_loop(self: &Arc<Self>, mut reader: BufReader<Box<dyn Read + Send>>) {
        let broken = loop {
            match protocol::read_frame(&mut reader) {
                Ok(Some(frame)) => self.dispatch(frame),
                Ok(None) => break None,
                Err(err) => break Some(format!("{err:#}")),
            }
        };
        drop(reader);
        // 等 ssh 退出、回收它；它最后说的话（为什么断的）这时才齐
        let exited = Arc::new(AtomicBool::new(false));
        if broken.is_some() {
            self.ctl.kill();
        } else {
            let (ctl, exited) = (self.ctl.clone(), exited.clone());
            std::thread::spawn(move || {
                std::thread::sleep(EXIT_GRACE);
                if !exited.load(Ordering::Acquire) {
                    ctl.kill();
                }
            });
        }
        let _ = self.ctl.wait();
        exited.store(true, Ordering::Release);
        self.fail(match broken {
            Some(err) => Down::Broken(err),
            None => {
                self.stderr.settle();
                let said = self.stderr.tail();
                match self.reach && !said.is_empty() {
                    true => Down::Far(tf!("主机连接已断开：{said}", said)),
                    false => Down::Closed(said),
                }
            }
        });
    }

    fn dispatch(self: &Arc<Self>, frame: RawFrame) {
        if frame.scope != protocol::ROOT {
            let sink = (self.state.locked().scopes).get(&frame.scope).cloned();
            if let Some(sink) = sink
                && !sink.frame(&frame.line, &frame.payload)
            {
                // 它不收了：关掉这条虚拟连接。读的线程自己不往主机写（那头可能正等着我们读），另起线程
                let link = self.clone();
                std::thread::spawn(move || {
                    link.close_scope(frame.scope);
                    sink.down(None);
                });
            }
            return;
        }
        // 链路自己的连接：请求的结果；开着转接时还有它的输出、那台主机替它的 ssh 问的话
        let Ok(mut response) = serde_json::from_str::<Response>(&frame.line) else {
            return;
        };
        if let Some(ask) = response.ask.take() {
            return self.relay_ask(ask);
        }
        if response.chunk {
            let state = self.state.locked();
            if let Some(end) = state.relays.get(&response.id) {
                // 写过去的那头收下了多少
                let ack = response.result.as_ref().and_then(|said| said.get("ack"));
                if let (Some(window), Some(count)) = (&end.window, ack.and_then(Value::as_u64)) {
                    return window.give(count);
                }
                let pipe = match response.err {
                    true => &end.stderr,
                    false => &end.stdout,
                };
                let _ = pipe.send(frame.payload);
            } else if let Some(end) = state.streams.get(&response.id) {
                let chunk = response.result.take().unwrap_or_default();
                let _ = end.tx.send(Streamed::Chunk(chunk));
            }
            return;
        }
        let (call, relay, stream) = {
            let mut state = self.state.locked();
            let relay = state.relays.remove(&response.id);
            let stream = state.streams.remove(&response.id);
            if relay.is_some() || stream.as_ref().is_some_and(|end| end.uses) {
                state.release();
            }
            (state.calls.remove(&response.id), relay, stream)
        };
        if let Some(end) = stream {
            let _ = end.tx.send(Streamed::End(match response.error.clone() {
                Some(err) => Err(err),
                None => Ok(response.result.clone().unwrap_or_default()),
            }));
        }
        if let Some(end) = relay {
            let code = match &response.error {
                // 没起来（名单里没有这台、那台电脑上没有 ssh）：原因当作 ssh 说的话
                Some(err) => {
                    let _ = end.stderr.send(format!("{}\n", err.message).into_bytes());
                    None
                }
                None => {
                    let result = response.result.as_ref();
                    let keyed = result.and_then(|result| result.get("keyed"));
                    if keyed.and_then(Value::as_bool) == Some(true) {
                        end.exit.keyed.store(true, Ordering::Release);
                    }
                    (result.and_then(|result| result.get("code")))
                        .and_then(Value::as_i64)
                        .and_then(|code| i32::try_from(code).ok())
                }
            };
            end.finish(code);
        }
        if let Some(call) = call {
            let _ = call.send(match response.error {
                Some(err) => Err(err),
                None => Ok(response.result.unwrap_or_default()),
            });
        }
    }

    /// 那台主机替转接、转发的 ssh 问的话：问开这条转接、发这个请求的一方（要等人回答，另起线程），
    /// 回答发回去。
    fn relay_ask(self: &Arc<Self>, ask: Ask) {
        let asker = {
            let state = self.state.locked();
            (state.relays.get(&ask.request).map(|end| end.ask.clone()))
                .or_else(|| state.streams.get(&ask.request).map(|end| end.ask.clone()))
        };
        let link = self.clone();
        std::thread::spawn(move || {
            let id = ask.id;
            let answer = asker.and_then(|asker| asker(ask));
            let _ = link.notify(m::ANSWER, json!({ "id": id, "answer": answer }), &[]);
        });
    }

    /// 链路断了：记下原因，上面的虚拟连接、转接、等着的请求都到头了。只做一次。
    fn fail(&self, down: Down) {
        let (scopes, relays) = {
            let mut state = self.state.locked();
            if state.down.is_some() {
                return;
            }
            state.down = Some(down.clone());
            state.users = 0;
            state.idle_since = None;
            // 丢掉等结果的那一头：等着的马上返回
            state.calls.clear();
            state.streams.clear();
            (
                std::mem::take(&mut state.scopes),
                std::mem::take(&mut state.relays),
            )
        };
        for end in relays.into_values() {
            end.finish(None);
        }
        for sink in scopes.into_values() {
            sink.down(Some(&down));
        }
    }

    /// 不要这条链路了（`down` 是原因）：告诉上面的虚拟连接，结束 ssh。
    pub fn retire(&self, down: Down) {
        self.fail(down);
        self.ctl.kill();
    }

    /// 没人用满了 `idle` 就收掉。返回这条链路是不是已经到头了（刚收的、早就断了的）。
    /// 主机上有会话就不收的（[`Self::keep`]）先问一声，没有了才收。
    pub fn retire_if_idle(self: &Arc<Self>, idle: Duration) -> bool {
        if self.keep {
            let state = self.state.locked();
            let since = state.idle_since.filter(|_| state.users == 0);
            if state.down.is_none() && since.is_some_and(|since| since.elapsed() >= idle) {
                drop(state);
                self.ask_then_retire(idle);
                return false;
            }
        }
        self.retire_unused(idle)
    }

    /// 另起线程问主机上还有没有会话：有就过 `idle` 再问，没有（或者问不出来）就收掉。
    fn ask_then_retire(self: &Arc<Self>, idle: Duration) {
        if self.asking.swap(true, Ordering::AcqRel) {
            return;
        }
        let link = self.clone();
        std::thread::spawn(move || {
            let listed = link.call(m::SESSION_LIST, json!({}));
            let busy = (listed.as_ref().ok())
                .and_then(|listed| listed.get("items")?.as_array())
                .is_some_and(|items| !items.is_empty());
            if busy {
                let mut state = link.state.locked();
                if state.idle_since.is_some() {
                    state.idle_since = Some(Instant::now());
                }
            } else {
                link.retire_unused(idle);
            }
            link.asking.store(false, Ordering::Release);
        });
    }

    fn retire_unused(&self, idle: Duration) -> bool {
        {
            let mut state = self.state.locked();
            if state.down.is_some() {
                return true;
            }
            let unused = state.users == 0
                && state
                    .idle_since
                    .is_some_and(|since| since.elapsed() >= idle);
            if !unused {
                return false;
            }
            // 在锁里就标成断了：这以后来开虚拟连接的都拿到「断了」，去重新拨
            state.down = Some(Down::Retired);
            state.idle_since = None;
            state.calls.clear();
        }
        self.ctl.kill();
        true
    }

    pub fn is_down(&self) -> bool {
        self.down().is_some()
    }

    /// 断了的原因；连着的是 None。
    pub fn down(&self) -> Option<Down> {
        self.state.locked().down.clone()
    }

    /// 往主机写一条消息：`scope` 是哪条虚拟连接的，`line` 是不带 `scope` 的那一行 JSON。主机收得慢
    /// 时会等。写不进去（链路断了）返回错误，之后不再写。
    pub fn write(&self, scope: Scope, line: &str, payload: &[u8]) -> std::io::Result<()> {
        let mut slot = self.writer.locked();
        let Some(writer) = slot.as_mut() else {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        };
        let written = protocol::write_frame(writer, scope, line, payload);
        if written.is_err() {
            *slot = None;
            drop(slot);
            // 写了一半的消息那头读不成了：结束 ssh，读的线程跟着收尾、告诉各个前端
            self.ctl.kill();
        }
        written
    }

    fn request(&self, method: &str, params: Value) -> (u64, String) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let request = Request {
            id,
            method: method.into(),
            params,
            bytes: 0,
        };
        // 这几样都能写成 JSON
        (id, serde_json::to_string(&request).unwrap_or_default())
    }

    /// 占着这条链路：正经它连它名下的主机，这期间不算没人用。已经断了、正在收的是 None。
    pub fn hold(self: &Arc<Self>) -> Option<Hold> {
        let mut state = self.state.locked();
        if state.down.is_some() {
            return None;
        }
        state.users += 1;
        state.idle_since = None;
        Some(Hold(self.clone()))
    }

    /// 在链路自己的连接上发一条不等结果的（取消、回答、转接的输入）。
    fn notify(&self, method: &str, params: Value, payload: &[u8]) -> std::io::Result<()> {
        let request = Request {
            id: 0,
            method: method.into(),
            params,
            bytes: payload.len() as u64,
        };
        let line = serde_json::to_string(&request).unwrap_or_default();
        self.write(protocol::ROOT, &line, payload)
    }

    /// 请那台主机起 ssh 连它名单里的 `server`、在上面执行 `command`（它的 `relay.open`），交回这个
    /// ssh 的三根管子。怎么登录照它的名单、先用它知道的密码；它替 ssh 问的话交给 `ask`，`quiet` 时
    /// 不许问；`plain`：用密钥登录的那几台不用它知道的口令（同直连的重拨）。另交回一个标记：结束时
    /// 它说用知道的口令只试了公钥认证、被拒绝了，就置上。开着的时候这条链路算有人用。
    pub fn relay(
        self: &Arc<Self>,
        (server, command): (&str, &str),
        (quiet, plain): (bool, bool),
        ask: Asker,
    ) -> Result<(Pipes, Arc<AtomicBool>)> {
        let params =
            json!({ "server": server, "command": command, "quiet": quiet, "plain": plain });
        self.open_relay(m::RELAY_OPEN, params, ask, None)
    }

    /// 请那台主机连 `host:port`、最多等 `wait` 毫秒（它的 `net.open`），交回这条 TCP 连接的管子：标准
    /// 输入写过去，标准输出是它收到的；没连上时原因在标准错误里，结束时没有退出码。
    ///
    /// `flow`：带流量控制。里面走的是 ssh 的不用，它自己有。
    pub fn net(
        self: &Arc<Self>,
        (host, port): (&str, u16),
        wait: u64,
        flow: bool,
    ) -> Result<Pipes> {
        let window = if flow { window::SIZE } else { 0 };
        let ask = fr_core::protocol::NetOpen {
            host: host.to_string(),
            port,
            wait,
            window,
            ..Default::default()
        };
        let params = serde_json::to_value(ask)?;
        let window = flow.then_some(window);
        let (pipes, _) = self.open_relay(m::NET_OPEN, params, Arc::new(|_| None), window)?;
        Ok(pipes)
    }

    /// 发一个结果是转接的请求（`relay.open`、`net.open`），交回它的管子。
    fn open_relay(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        ask: Asker,
        window: Option<u64>,
    ) -> Result<(Pipes, Arc<AtomicBool>)> {
        let (id, line) = self.request(method, params);
        let (stdout, out) = mpsc::channel();
        let (stderr, err) = mpsc::channel();
        let exit = Arc::new(RelayExit::default());
        let keyed = exit.keyed.clone();
        let flow = window.map(|size| Arc::new(Window::new(size)));
        {
            let mut state = self.state.locked();
            if let Some(down) = &state.down {
                bail!("{}", down.message());
            }
            let end = RelayEnd {
                stdout,
                stderr,
                exit: exit.clone(),
                ask,
                window: flow.clone(),
            };
            state.relays.insert(id, end);
            state.users += 1;
            state.idle_since = None;
        }
        // 写不进去的不在这里返回：ssh 已经被结束，读的线程收尾时这条转接跟着到头（见 [`Self::fail`]）
        let _ = self.write(protocol::ROOT, &line, &[]);
        let link = self.clone();
        let pipes = Pipes {
            stdin: Box::new(RelayIn {
                link: link.clone(),
                id,
                window: flow,
            }),
            stdout: Box::new(RelayOut {
                taken: window.map(|size| (Taken::new(size), link.clone(), id)),
                ..RelayOut::new(out)
            }),
            stderr: Box::new(RelayOut::new(err)),
            ctl: Arc::new(RelayCtl { link, id, exit }),
        };
        Ok((pipes, keyed))
    }

    /// 往转接的 ssh 的标准输入写；`eof`：写完关掉它。转接已经结束了是错误。
    fn relay_input(&self, relay: u64, bytes: &[u8], eof: bool) -> std::io::Result<()> {
        if !self.state.locked().relays.contains_key(&relay) {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        }
        self.notify(m::RELAY_INPUT, json!({ "relay": relay, "eof": eof }), bytes)
    }

    /// 一条转接这一头先收掉（要它结束，那头一直不回话）。
    fn drop_relay(&self, relay: u64) {
        let end = {
            let mut state = self.state.locked();
            let end = state.relays.remove(&relay);
            if end.is_some() {
                state.release();
            }
            end
        };
        if let Some(end) = end {
            end.finish(None);
        }
    }

    /// 在链路自己的连接上发一个结果一块块来的请求（经那台主机转发它名下主机的端口）。那台主机替它问
    /// 的话交给 `ask`。开着的时候这条链路算有人用。
    pub fn stream(self: &Arc<Self>, method: &str, params: Value, ask: Asker) -> Result<Stream> {
        self.open_stream(method, params, ask, true)
    }

    /// 同 [`Self::stream`]，但只是旁观：开着也不算有人用，链路没有别人用了照常收掉。不替它问人。
    pub fn observe(self: &Arc<Self>, method: &str, params: Value) -> Result<Stream> {
        self.open_stream(method, params, Arc::new(|_| None), false)
    }

    fn open_stream(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        ask: Asker,
        uses: bool,
    ) -> Result<Stream> {
        let (id, line) = self.request(method, params);
        let (tx, rx) = mpsc::channel();
        {
            let mut state = self.state.locked();
            if let Some(down) = &state.down {
                bail!("{}", down.message());
            }
            state.streams.insert(id, StreamEnd { tx, ask, uses });
            if uses {
                state.users += 1;
                state.idle_since = None;
            }
        }
        // 写不进去的不在这里返回：链路跟着断，等着的看到到头了（见 [`Self::fail`]）
        let _ = self.write(protocol::ROOT, &line, &[]);
        Ok(Stream {
            link: self.clone(),
            id,
            rx: Mutex::new(rx),
            closed: AtomicBool::new(false),
        })
    }

    /// 一个流式请求这一头先收掉（再来的不收），请那头停下。已经到头了的不管。
    fn drop_stream(&self, id: u64) {
        let open = {
            let mut state = self.state.locked();
            let end = state.streams.remove(&id);
            if end.as_ref().is_some_and(|end| end.uses) {
                state.release();
            }
            end.is_some()
        };
        if open {
            let _ = self.notify(m::CANCEL, json!({ "id": id }), &[]);
        }
    }

    /// 在链路自己的连接上发一个请求，等结果。
    pub(crate) fn call(&self, method: &str, params: Value) -> Result<Value> {
        self.call_in(method, params, CALL_TIMEOUT)
    }

    /// 同 [`Self::call`]，最多等 `most`：那台要读很多东西才答得出的。
    pub(crate) fn call_in(&self, method: &str, params: Value, most: Duration) -> Result<Value> {
        let (id, line) = self.request(method, params);
        let (tx, rx) = mpsc::channel();
        {
            let mut state = self.state.locked();
            if let Some(down) = &state.down {
                bail!("{}", down.message());
            }
            state.calls.insert(id, tx);
        }
        // 写不进去的不在这里返回：那时 ssh 已经被结束（见 [`Self::write`]），等读的线程收尾、把链路
        // 标成断了再走。不然调用的一方看到的还是一条「没断」的链路，不会去重新拨
        let _ = self.write(protocol::ROOT, &line, &[]);
        match rx.recv_timeout(most) {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(err)) => Err(err.into()),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.state.locked().calls.remove(&id);
                bail!("{}", tr("主机未响应"))
            }
            // 链路断了（[`Self::fail`] 丢掉了等结果的那一头）
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let down = self.state.locked().down.clone();
                bail!("{}", down.unwrap_or(Down::Closed(String::new())).message())
            }
        }
    }

    /// 开一条虚拟连接：握手照 `ask`（`scope` 由这里编），主机发给它的消息都交给 `sink`。
    /// 返回编号和主机的握手结果。链路已经断了、正在收时失败（[`Self::is_down`] 为真，可以重新拨）。
    pub fn open_scope(&self, ask: &ScopeOpen, sink: Arc<dyn Sink>) -> Result<(Scope, Value)> {
        {
            let mut state = self.state.locked();
            if let Some(down) = &state.down {
                bail!("{}", down.message());
            }
            // 先占着：从这时起不算没人用
            state.users += 1;
            state.idle_since = None;
        }
        let scope = self.next_scope.fetch_add(1, Ordering::Relaxed);
        let ask = ScopeOpen {
            scope,
            ..ask.clone()
        };
        let opened = self.call(m::SCOPE_OPEN, json!(ask));
        let mut state = self.state.locked();
        match (opened, state.down.clone()) {
            // 结果回来以前主机不会往这个号上发东西：这时登记来得及
            (Ok(hello), None) => {
                state.scopes.insert(scope, sink);
                Ok((scope, hello))
            }
            (Ok(_), Some(down)) => bail!("{}", down.message()),
            (Err(err), down) => {
                if down.is_none() {
                    state.release();
                    drop(state);
                    // 等超时了、其实开成了的：关掉，不留在主机上
                    let (_, line) = self.request(m::SCOPE_CLOSE, json!({ "scope": scope }));
                    let _ = self.write(protocol::ROOT, &line, &[]);
                }
                Err(err)
            }
        }
    }

    /// 虚拟连接的前端又收下了 `bytes` 字节的负载。
    pub fn ack(&self, scope: Scope, bytes: usize) {
        let _ = self.notify(m::SCOPE_ACK, json!({ "scope": scope, "bytes": bytes }), &[]);
    }

    /// 关掉一条虚拟连接（前端断开了，或者它不收了）。已经关了的不管。
    pub fn close_scope(&self, scope: Scope) {
        {
            let mut state = self.state.locked();
            if state.scopes.remove(&scope).is_none() {
                return;
            }
            state.release();
        }
        // 不等结果
        let (_, line) = self.request(m::SCOPE_CLOSE, json!({ "scope": scope }));
        let _ = self.write(protocol::ROOT, &line, &[]);
    }
}

/// 链路自己的连接上开着的一个流式请求（见 [`Link::stream`]）。丢掉就是不要了。
pub struct Stream {
    link: Arc<Link>,
    id: u64,
    rx: Mutex<mpsc::Receiver<Streamed>>,
    /// 这一头收掉了（[`Self::close`]）
    closed: AtomicBool,
}

impl Stream {
    /// 等下一块，最多等 `wait`：没等到是 `Timeout`，不会再有了（这一头收掉了、链路断了）是
    /// `Disconnected`。
    pub fn next(&self, wait: Duration) -> Result<Streamed, mpsc::RecvTimeoutError> {
        self.rx.locked().recv_timeout(wait)
    }

    /// 等到头：那头停了、出错了、链路断了的原因（结果正常也算那头停了）。这一头收掉的是 None。
    pub fn ended(&self) -> Option<Down> {
        let rx = self.rx.locked();
        let end = loop {
            match rx.recv() {
                Ok(Streamed::Chunk(_)) => {}
                Ok(Streamed::End(end)) => break Some(end),
                Err(_) => break None,
            }
        };
        if self.closed.load(Ordering::Acquire) {
            return None;
        }
        Some(match end {
            Some(Err(err)) => Down::Far(err.message),
            Some(Ok(_)) => Down::Closed(String::new()),
            None => (self.link.state.locked().down.clone()).unwrap_or(Down::Closed(String::new())),
        })
    }

    /// 链路为什么断了（还没断是空的那句）。
    pub fn down(&self) -> Down {
        (self.link.state.locked().down.clone()).unwrap_or(Down::Closed(String::new()))
    }

    /// 不要了：这一头收掉，请那头停下。
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.link.drop_stream(self.id);
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.close();
    }
}

/// 占着一条链路（见 [`Link::hold`]）：丢掉就放开。
pub struct Hold(Arc<Link>);

impl Drop for Hold {
    fn drop(&mut self) {
        self.0.state.locked().release();
    }
}

/// 转接的 ssh 的标准输入：写进去的经链路发给那台主机，由它写给 ssh；丢掉就是关掉。
struct RelayIn {
    link: Arc<Link>,
    id: u64,
    window: Option<Arc<Window>>,
}

impl Write for RelayIn {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        // 一条消息带这么多：那台主机也是照这个大小一块块转的
        let count = buf.len().min(fr_core::exec::CHUNK_SIZE);
        if (self.window.as_ref()).is_some_and(|window| !window.take(count)) {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        }
        self.link.relay_input(self.id, &buf[..count], false)?;
        Ok(count)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for RelayIn {
    fn drop(&mut self) {
        let _ = self.link.relay_input(self.id, &[], true);
    }
}

/// 转接的 ssh 的标准输出、标准错误：读的线程收到一块放进来一块，转接结束就到头。
struct RelayOut {
    chunks: mpsc::Receiver<Vec<u8>>,
    chunk: Vec<u8>,
    at: usize,
    /// 带流量控制的：收下多少告诉那台主机
    taken: Option<(Taken, Arc<Link>, u64)>,
}

impl RelayOut {
    fn new(chunks: mpsc::Receiver<Vec<u8>>) -> RelayOut {
        RelayOut {
            chunks,
            chunk: Vec::new(),
            at: 0,
            taken: None,
        }
    }
}

impl Read for RelayOut {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while self.at == self.chunk.len() {
            match self.chunks.recv() {
                Ok(chunk) => (self.chunk, self.at) = (chunk, 0),
                Err(_) => return Ok(0),
            }
        }
        let count = (self.chunk.len() - self.at).min(buf.len());
        buf[..count].copy_from_slice(&self.chunk[self.at..self.at + count]);
        self.at += count;
        if let Some((taken, link, id)) = &mut self.taken
            && let Some(count) = taken.add(count)
        {
            let _ = link.notify(m::RELAY_INPUT, json!({ "relay": *id, "ack": count }), &[]);
        }
        Ok(count)
    }
}

/// 转接的那个 ssh：结束它是取消 `relay.open` 这个请求，它结束时那台主机回退出码。
struct RelayCtl {
    link: Arc<Link>,
    id: u64,
    exit: Arc<RelayExit>,
}

impl Ctl for RelayCtl {
    fn kill(&self) {
        if self.exit.code.locked().is_some() {
            return;
        }
        (self.exit.killed.locked()).get_or_insert_with(Instant::now);
        let _ = (self.link).notify(m::CANCEL, json!({ "id": self.id }), &[]);
    }

    fn wait(&self) -> Option<i32> {
        let mut code = self.exit.code.locked();
        loop {
            if let Some(code) = *code {
                return code;
            }
            let killed = *self.exit.killed.locked();
            if killed.is_some_and(|at| at.elapsed() >= RELAY_REAP) {
                drop(code);
                self.link.drop_relay(self.id);
                return None;
            }
            code = (self.exit.done)
                .wait_timeout_locked(code, Duration::from_millis(200))
                .0;
        }
    }
}
