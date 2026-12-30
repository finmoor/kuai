//! 收发：一行一条 JSON（UTF-8），JSON-RPC 2.0，双向（两边都能发请求和通知）。kuaid 和插件用同一份。

use std::collections::HashMap;
use std::io::{BufRead, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// 出错：`message` 是给人看的一句话；`data.en` 是它的英文（可选），见 [`RpcError::said`]。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub data: Value,
}

impl RpcError {
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const OTHER: i64 = -32000;
    /// 这个版本不支持。这一次当不做，不改用默认
    pub const UNSUPPORTED: i64 = -32001;
    /// 画面不是预期的样子
    pub const UNEXPECTED: i64 = -32002;
    /// 没等到
    pub const TIMEOUT: i64 = -32003;
    /// 没登录
    pub const LOGIN: i64 = -32004;
    /// `at`、凭证、`expect` 过期了
    pub const STALE: i64 = -32005;
    /// 这个会话正有别的动作，或者人正在操作
    pub const BUSY: i64 = -32006;
    pub const CANCELLED: i64 = -32007;
    /// 凭证的用途不许这样写
    pub const BLOCKED: i64 = -32008;
    /// 文件坏了，或不是说的那种格式（`preview.open`）
    pub const BROKEN: i64 = -32009;
    /// 文件太大，不转（`preview.open`）
    pub const TOO_BIG: i64 = -32010;
    /// 文件加了密，打不开（`preview.open`）；密码库还锁着（`secret.get`）
    pub const LOCKED: i64 = -32011;
    /// 要的那一样不存在（`files.*`）
    pub const MISSING: i64 = -32012;
    /// 没有权限（`files.*`）
    pub const DENIED: i64 = -32013;
    /// 已经有了（`files.*`）
    pub const EXISTS: i64 = -32014;
    /// 到了用量上限（`oneshot`）
    pub const LIMIT: i64 = -32015;
    /// 对方没了（进程退出、管子断了）。不是协议里的码，只在本地用
    pub const CLOSED: i64 = -32099;

    pub fn new(code: i64, message: impl Into<String>) -> RpcError {
        RpcError {
            code,
            message: message.into(),
            data: Value::Null,
        }
    }

    pub fn other(message: impl Into<String>) -> RpcError {
        RpcError::new(Self::OTHER, message)
    }

    /// 限流了：等这么久再来。写在 `data.retry_ms` 里
    pub fn retry(&self) -> Option<std::time::Duration> {
        let wait = self.data.get("retry_ms")?.as_f64()?;
        (wait.is_finite() && wait >= 0.0).then(|| {
            // 对方乱写的也不等过一天
            std::time::Duration::from_millis((wait as u64).min(24 * 3600 * 1000))
        })
    }

    pub fn unsupported() -> RpcError {
        RpcError::new(Self::UNSUPPORTED, "不支持").en("Not supported")
    }

    fn closed() -> RpcError {
        RpcError::new(Self::CLOSED, "连接已断开").en("Disconnected")
    }

    pub fn timeout() -> RpcError {
        RpcError::new(Self::TIMEOUT, "没有等到回答").en("Timed out")
    }

    pub fn cancelled() -> RpcError {
        RpcError::new(Self::CANCELLED, "已取消").en("Canceled")
    }

    pub fn no_method(method: &str) -> RpcError {
        let error = RpcError::new(Self::METHOD_NOT_FOUND, format!("没有这个方法：{method}"));
        error.en(format!("No such method: {method}"))
    }

    pub fn stale(message: impl Into<String>) -> RpcError {
        RpcError::new(Self::STALE, message)
    }

    pub fn bad_params(err: impl std::fmt::Display) -> RpcError {
        let error = RpcError::new(Self::INVALID_PARAMS, format!("参数不对：{err}"));
        error.en(format!("Invalid parameters: {err}"))
    }

    /// 对方答的那一行不是 JSON（写了 `NaN` 这类）。
    fn broken_answer(err: impl std::fmt::Display) -> RpcError {
        let error = RpcError::other(format!("回答不是有效的 JSON：{err}"));
        error.en(format!("The answer is not valid JSON: {err}"))
    }

    /// 对方答了，但答的读不成要的样子。
    fn bad_answer(method: &str, err: impl std::fmt::Display) -> RpcError {
        let error = RpcError::other(format!("{method} 的回答格式错误：{err}"));
        error.en(format!("Malformed answer to {method}: {err}"))
    }

    /// 带上英文的说法。
    pub fn en(mut self, english: impl Into<String>) -> RpcError {
        self.data = json!({ "en": english.into() });
        self
    }

    /// 日志不跟随界面语言。外部程序只给了原文时照录。
    pub fn log_message(&self) -> &str {
        self.data["en"]
            .as_str()
            .filter(|text| !text.is_empty())
            .unwrap_or(&self.message)
    }

    /// 照现在的界面语言说。
    pub fn said(&self) -> String {
        if fr_core::i18n::lang().is_chinese() {
            self.message.clone()
        } else {
            self.log_message().to_owned()
        }
    }

    /// 插件没做这个方法。
    pub fn missing(&self) -> bool {
        self.is(Self::METHOD_NOT_FOUND) || self.is(Self::UNSUPPORTED)
    }

    pub fn is(&self, code: i64) -> bool {
        self.code == code
    }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}（{}）", self.message, self.code)
    }
}

impl std::error::Error for RpcError {}

/// 对方发来的。
pub enum Incoming {
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Notify {
        method: String,
        params: Value,
    },
}

/// kuaid 收的一行最多这么长（字节）。再长的不是消息，是对方写坏了：接着攒会把内存用完
pub const LINE: usize = 64 << 20;
/// 不等了的请求，对方过这么久还不答，就当它不会答了
pub const LATE: Duration = Duration::from_secs(10);

/// 发出去、对方还没答的一个请求。
enum Waiting {
    Answer(mpsc::Sender<Result<Value, RpcError>>, Option<Heard>),
    /// 不等了的：从什么时候起；给的东西等对方答了、断开了、过了 [`LATE`] 才丢掉；它答了再做什么（多晚都算）
    Late(Instant, Box<dyn Send>, Option<Answered>),
}

/// 读到回答的那一刻、读下一行之前要做的（见 [`Peer::call_heard`]）。
pub type Heard = Box<dyn FnOnce(&Value) + Send>;

/// 不等了的请求，对方后来还是答了，做成了没有（见 [`Peer::call_heard`]）。
pub type Answered = Box<dyn FnOnce(bool) + Send>;

/// 一条连接的这一头。
pub struct Peer {
    /// 要写出去的行，由写的那个线程照先后写；断开以后是 None
    out: Mutex<Option<mpsc::Sender<Vec<u8>>>>,
    /// 写的那个线程（见 [`Self::finish`]）
    writer: Mutex<Option<std::thread::JoinHandle<()>>>,
    waiting: Mutex<HashMap<u64, Waiting>>,
    next: AtomicU64,
    closed: AtomicBool,
}

impl Peer {
    /// 另起一个线程来写：对方卡住了、不读，管子写满，发的人不跟着卡住，照样按时限返回。
    pub fn new(mut out: impl Write + Send + 'static) -> Arc<Peer> {
        let (send, lines) = mpsc::channel::<Vec<u8>>();
        let peer = Arc::new(Peer {
            out: Mutex::new(Some(send)),
            writer: Mutex::default(),
            waiting: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
            closed: AtomicBool::new(false),
        });
        let broken = Arc::downgrade(&peer);
        let spawned = std::thread::Builder::new()
            .name("plugin-write".into())
            .spawn(move || {
                for line in lines {
                    if out.write_all(&line).and_then(|()| out.flush()).is_err() {
                        if let Some(peer) = broken.upgrade() {
                            peer.close();
                        }
                        return;
                    }
                }
            });
        match spawned {
            Ok(writer) => *peer.writer.lock().unwrap_or_else(|e| e.into_inner()) = Some(writer),
            Err(_) => peer.close(),
        }
        peer
    }

    fn write(&self, message: &Value) -> bool {
        let mut line = message.to_string().into_bytes();
        line.push(b'\n');
        let out = self.out.lock().unwrap_or_else(|e| e.into_inner());
        out.as_ref().is_some_and(|out| out.send(line).is_ok())
    }

    /// 发请求，等回答，最多等 `limit`；到了不等了，请对方停手（通知 `cancel`）。
    pub fn call(&self, method: &str, params: Value, limit: Duration) -> Result<Value, RpcError> {
        let end = Instant::now() + limit;
        let wait = || match end.saturating_duration_since(Instant::now()) {
            Duration::ZERO => Err(RpcError::timeout()),
            left => Ok(left),
        };
        self.call_while(method, params, wait, || Box::new(()))
    }

    /// 发请求，等回答。`wait` 说接着等多久再问它一次；它说不等了（`Err`）就照它的错回，请对方停手（通知
    /// `cancel`，带着请求的编号）。这时对方多半还在做：`late` 给的留到它答了、断开了、过了 [`LATE`] 才
    /// 丢掉。
    pub fn call_while(
        &self,
        method: &str,
        params: Value,
        wait: impl FnMut() -> Result<Duration, RpcError>,
        late: impl FnOnce() -> Box<dyn Send>,
    ) -> Result<Value, RpcError> {
        self.call_heard(method, params, None, wait, || (late(), None))
    }

    /// 同 [`Self::call_while`]。`heard` 在读的那个线程里当场做：回答和紧跟着它来的通知要分先后的，等醒过来
    /// 再做就晚了。`late` 另给一样：不等了以后对方还是答了，也在那个线程里当场做。
    pub fn call_heard(
        &self,
        method: &str,
        params: Value,
        heard: Option<Heard>,
        mut wait: impl FnMut() -> Result<Duration, RpcError>,
        late: impl FnOnce() -> (Box<dyn Send>, Option<Answered>),
    ) -> Result<Value, RpcError> {
        if self.is_closed() {
            return Err(RpcError::closed());
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (send, receive) = mpsc::channel();
        self.waiting().insert(id, Waiting::Answer(send, heard));
        let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        if !self.write(&message) {
            self.waiting().remove(&id);
            return Err(RpcError::closed());
        }
        loop {
            let left = match wait() {
                Ok(left) => left,
                Err(err) => {
                    self.leave(id, late());
                    self.notify("cancel", json!({ "id": id }));
                    return Err(err);
                }
            };
            match receive.recv_timeout(left) {
                Ok(result) => return result,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(RpcError::closed()),
            }
        }
    }

    fn waiting(&self) -> MutexGuard<'_, HashMap<u64, Waiting>> {
        self.waiting.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 请求 `id` 不等了。两样见 [`Self::call_heard`]；正好已经答了的当场丢掉、当场做。
    fn leave(&self, id: u64, (kept, answered): (Box<dyn Send>, Option<Answered>)) {
        let now = Instant::now();
        let mut waiting = self.waiting();
        waiting.retain(|_, one| match one {
            Waiting::Late(at, kept, answered) if now - *at >= LATE => {
                *kept = Box::new(());
                answered.is_some()
            }
            _ => true,
        });
        if let Some(one) = waiting.get_mut(&id) {
            *one = Waiting::Late(now, kept, answered);
            return;
        }
        drop(waiting);
        if let Some(answered) = answered {
            answered(true);
        }
    }

    /// 等着的 `id` 有回答了：还等着的拿去交，不等了的在这里了结。
    fn answered(&self, id: &Value, done: bool) -> Option<Waiting> {
        let waiting = id.as_u64().and_then(|id| self.waiting().remove(&id));
        match waiting {
            Some(Waiting::Late(_, kept, answered)) => {
                drop(kept);
                if let Some(answered) = answered {
                    answered(done);
                }
                None
            }
            waiting => waiting,
        }
    }

    pub fn notify(&self, method: &str, params: Value) {
        self.write(&json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    /// 回答对方的一个请求。
    pub fn respond(&self, id: Value, result: Result<Value, RpcError>) {
        let message = match result {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err(error) => json!({ "jsonrpc": "2.0", "id": id, "error": error }),
        };
        self.write(&message);
    }

    /// 一行行读，读到头为止。回答交给等着的 [`Peer::call`]；对方的请求和通知交给 `on`（它不能
    /// 久占：做得久的自己另开线程）。读到头以后等着的都按断开回。
    ///
    /// 不是消息的行（对方把别的字写进了标准输出）交给 `bad`；一行超过 [`LINE`] 的也交给它（前面那一段），
    /// 不接着读了。读不成的回答、请求也交给它，看得出是哪一个的，那一个马上按出错算，不让人一直等。
    pub fn read(&self, input: impl BufRead, on: impl FnMut(Incoming), bad: impl FnMut(&[u8])) {
        self.each(input, LINE, on, bad);
        self.close();
    }

    /// 同 [`Self::read`]，一行最多 `most` 字节，读到头不断开：还有话要说的自己断（[`Self::finish`]）。
    pub fn each(
        &self,
        input: impl BufRead,
        most: usize,
        mut on: impl FnMut(Incoming),
        mut bad: impl FnMut(&[u8]),
    ) {
        lines(input, most, |line, cut| {
            let message = match cut {
                true => None,
                false => parse(line).map_err(|err| self.garbled(line, &err)).ok(),
            };
            let Some(Value::Object(mut map)) = message else {
                if !line.is_empty() {
                    bad(line);
                }
                return !cut;
            };
            let id = map.remove("id").filter(|id| !id.is_null());
            let method = (map.remove("method")).and_then(|m| m.as_str().map(str::to_string));
            match (method, id) {
                (Some(method), Some(id)) => on(Incoming::Request {
                    id,
                    method,
                    params: map.remove("params").unwrap_or(Value::Null),
                }),
                (Some(method), None) => on(Incoming::Notify {
                    method,
                    params: map.remove("params").unwrap_or(Value::Null),
                }),
                (None, Some(id)) => {
                    let waiting = self.answered(&id, !map.contains_key("error"));
                    if let Some(Waiting::Answer(waiting, heard)) = waiting {
                        let result = match map.remove("error") {
                            Some(error) => {
                                Err(serde_json::from_value(error).unwrap_or_else(|_| {
                                    RpcError::other("对方报了看不懂的错")
                                        .en("The other side reported an error in an unknown form")
                                }))
                            }
                            None => Ok(map.remove("result").unwrap_or(Value::Null)),
                        };
                        if let (Ok(result), Some(heard)) = (&result, heard) {
                            heard(result);
                        }
                        let _ = waiting.send(result);
                    }
                }
                (None, None) => bad(line),
            }
            true
        });
    }

    /// `line` 读不成 JSON：看得出是哪个请求、哪个回答的，那一个按出错算。
    fn garbled(&self, line: &[u8], err: &serde_json::Error) {
        match about(line) {
            Some((id, true)) => {
                if let Some(Waiting::Answer(waiting, _)) = self.answered(&id, true) {
                    let _ = waiting.send(Err(RpcError::broken_answer(err)));
                }
            }
            Some((id, false)) => self.respond(id, Err(RpcError::bad_params(err))),
            None => {}
        }
    }

    /// 断开，等交出去的都写完：写的人马上要退出时用。
    pub fn finish(&self) {
        self.close();
        let writer = (self.writer.lock().unwrap_or_else(|e| e.into_inner())).take();
        if let Some(writer) = writer {
            let _ = writer.join();
        }
    }

    /// 断开：等着回答的都按断开回，之后的请求马上失败；交出去的写完就关掉写的那一头（对方读到头）。
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        *self.out.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.waiting().clear();
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
}

/// 一行行读，每行（不带换行）交给 `on`，读到头、`on` 返回 false 为止。照字节断行：有一行不是 UTF-8，后面
/// 的照样读。
///
/// 一行只留 `most` 个字节：到了就把前面这些交出去（第二个参数是 true，不等这一行写完），剩下的跳过。
pub fn lines(mut input: impl BufRead, most: usize, mut on: impl FnMut(&[u8], bool) -> bool) {
    let mut line = Vec::new();
    loop {
        // 多读一个字节：正好 `most` 长的带得上换行
        let mut head = input.by_ref().take((most as u64).saturating_add(1));
        if !matches!(head.read_until(b'\n', &mut line), Ok(read) if read > 0) {
            return;
        }
        let whole = line.strip_suffix(b"\n");
        let cut = whole.is_none() && line.len() > most;
        let more = match (whole, cut) {
            (_, true) => on(&line[..most], true) && input.skip_until(b'\n').is_ok(),
            (whole, false) => {
                let text = whole.unwrap_or(&line);
                on(text.strip_suffix(b"\r").unwrap_or(text), false)
            }
        };
        if !more {
            return;
        }
        line.clear();
        // 偶尔一行很长的，不一直占着那么多内存
        line.shrink_to(1 << 20);
    }
}

/// 读一行。半个表情（`\ud83d` 后面没有另一半）换成 `\ufffd` 再读：JavaScript 截断文字时常写出它来，
/// JSON 照理不收。
pub fn parse(line: &[u8]) -> Result<Value, serde_json::Error> {
    serde_json::from_slice(line).or_else(|err| match mend(line) {
        Some(line) => serde_json::from_slice(&line),
        None => Err(err),
    })
}

/// 把落单的半个代理对换成 `\ufffd`；没有的是 None。
fn mend(line: &[u8]) -> Option<Vec<u8>> {
    /// `line[at..]` 是 `\uXXXX` 的话，写的是哪个码
    fn unit(line: &[u8], at: usize) -> Option<u16> {
        let code = line.get(at..at + 6)?.strip_prefix(b"\\u")?;
        u16::from_str_radix(std::str::from_utf8(code).ok()?, 16).ok()
    }
    let mut out = line.to_vec();
    let (mut at, mut found) = (0, false);
    while at < line.len() {
        if line[at] != b'\\' {
            at += 1;
            continue;
        }
        at += match unit(line, at) {
            Some(0xd800..=0xdbff) if matches!(unit(line, at + 6), Some(0xdc00..=0xdfff)) => 12,
            Some(0xd800..=0xdfff) => {
                out[at..at + 6].copy_from_slice(b"\\ufffd");
                found = true;
                6
            }
            Some(_) => 6,
            None => 2,
        };
    }
    found.then_some(out)
}

/// 读不成的一行说的是哪一个：编号，是回答（真）还是请求。看到出错的地方为止，前面没写编号的看不出。
fn about(line: &[u8]) -> Option<(Value, bool)> {
    #[derive(Default)]
    struct Seen {
        id: Value,
        /// 先写了 `method` 的是请求，先写了 `result`、`error` 的是回答
        answer: Option<bool>,
    }
    struct Look<'a>(&'a mut Seen);
    impl<'de> serde::de::Visitor<'de> for Look<'_> {
        type Value = ();
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a message")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            while let Some(key) = map.next_key::<String>()? {
                match key.as_str() {
                    "method" => _ = self.0.answer.get_or_insert(false),
                    "result" | "error" => _ = self.0.answer.get_or_insert(true),
                    _ => {}
                }
                match key.as_str() {
                    "id" => self.0.id = map.next_value()?,
                    _ => _ = map.next_value::<serde::de::IgnoredAny>()?,
                }
            }
            Ok(())
        }
    }
    let mut seen = Seen::default();
    let mut from = serde_json::Deserializer::from_slice(line);
    let _ = serde::Deserializer::deserialize_map(&mut from, Look(&mut seen));
    match seen.id.is_null() {
        true => None,
        false => Some((seen.id, seen.answer?)),
    }
}

/// 读成 `T`；读不成的写明是哪一格：`hosts[1].id: invalid type: …`。
///
/// 没有的写成了 `null`（Python 的 `None`）、那一格又不收的，当没写。
pub fn read<T: DeserializeOwned>(mut value: Value) -> Result<T, String> {
    let said = |err: serde_path_to_error::Error<serde_json::Error>| match err.path().to_string() {
        at if at == "." => err.inner().to_string(),
        at => format!("{at}: {}", err.inner()),
    };
    match serde_path_to_error::deserialize(&value) {
        Ok(read) => Ok(read),
        Err(_) if lean(&mut value) => serde_path_to_error::deserialize(value).map_err(said),
        Err(err) => Err(said(err)),
    }
}

/// 去掉值是 `null` 的键，去掉过的是真。列表里的 `null` 不动。
fn lean(value: &mut Value) -> bool {
    match value {
        Value::Object(map) => {
            let before = map.len();
            map.retain(|_, one| !one.is_null());
            let mut less = map.len() < before;
            for one in map.values_mut() {
                less |= lean(one);
            }
            less
        }
        Value::Array(items) => items.iter_mut().fold(false, |less, one| lean(one) | less),
        _ => false,
    }
}

/// 把参数读成 `T`；读不成报参数不对。
pub fn params<T: DeserializeOwned>(value: Value) -> Result<T, RpcError> {
    read(value).map_err(RpcError::bad_params)
}

/// 把对方对 `method` 的回答读成 `T`；读不成是它答得不对。
pub fn answer<T: DeserializeOwned>(method: &str, value: Value) -> Result<T, RpcError> {
    read(value).map_err(|err| RpcError::bad_answer(method, err))
}

/// 把回答写成 JSON。
pub fn result<T: Serialize>(value: T) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(|err| RpcError::other(err.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufReader;

    /// 进程里的一根管子：一头写、一头读。
    fn pipe() -> (impl Write + Send + 'static, impl Read + Send + 'static) {
        struct W(mpsc::Sender<Vec<u8>>);
        impl Write for W {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                (self.0.send(buf.to_vec()))
                    .map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe))?;
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        struct R(mpsc::Receiver<Vec<u8>>, Vec<u8>);
        impl Read for R {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.1.is_empty() {
                    match self.0.recv() {
                        Ok(bytes) => self.1 = bytes,
                        Err(_) => return Ok(0),
                    }
                }
                let len = buf.len().min(self.1.len());
                buf[..len].copy_from_slice(&self.1[..len]);
                self.1.drain(..len);
                Ok(len)
            }
        }
        let (send, receive) = mpsc::channel();
        (W(send), R(receive, Vec::new()))
    }

    #[test]
    fn 不等了的_到了时限的_都请对方停手() {
        let (write, read) = pipe();
        let peer = Peer::new(write);
        let mut left = 2;
        let wait = || {
            left -= 1;
            match left {
                0 => Err(RpcError::cancelled()),
                _ => Ok(Duration::from_millis(1)),
            }
        };
        let done = peer.call_while("files.get", json!({}), wait, || Box::new(()));
        assert!(done.unwrap_err().is(RpcError::CANCELLED));
        let done = peer.call("view", json!({}), Duration::from_millis(1));
        assert!(done.unwrap_err().is(RpcError::TIMEOUT));
        peer.close();
        let mut sent = Vec::new();
        lines(BufReader::new(read), usize::MAX, |line, _| {
            sent.push(serde_json::from_slice::<Value>(line).unwrap());
            true
        });
        assert_eq!(sent.len(), 4);
        for pair in sent.chunks(2) {
            assert_eq!(pair[1]["method"], "cancel");
            assert_eq!(pair[1]["params"]["id"], pair[0]["id"]);
        }
    }

    #[test]
    fn 不等了的_留着的东西等对方答了_断开了才丢掉() {
        struct Kept(mpsc::Sender<u64>, u64);
        impl Drop for Kept {
            fn drop(&mut self) {
                let _ = self.0.send(self.1);
            }
        }
        let peer = Peer::new(std::io::sink());
        let (gone, dropped) = mpsc::channel();
        let ask = |n: u64| {
            let kept = Kept(gone.clone(), n);
            let stop = || Err(RpcError::timeout());
            let done = peer.call_while("view", json!({}), stop, || Box::new(kept));
            assert!(done.unwrap_err().is(RpcError::TIMEOUT));
        };
        ask(1);
        ask(2);
        assert!(dropped.try_recv().is_err());
        // 迟到的回答没人看，但知道它做完了
        peer.each(
            &b"{\"id\":1,\"result\":{}}\n"[..],
            LINE,
            |_| {},
            |_| panic!("是回答"),
        );
        assert_eq!(dropped.try_iter().collect::<Vec<_>>(), [1]);
        peer.close();
        assert_eq!(dropped.try_iter().collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn 不等了的_对方后来答了_说得出做成了没有() {
        let peer = Peer::new(std::io::sink());
        let (told, seen) = mpsc::channel();
        for n in 1..=4 {
            let told = told.clone();
            let then: Answered = Box::new(move |done| {
                let _ = told.send((n, done));
            });
            let stop = || Err(RpcError::cancelled());
            let late = || (Box::new(()) as Box<dyn Send>, Some(then));
            let done = peer.call_heard("view.open", json!({}), None, stop, late);
            assert!(done.unwrap_err().is(RpcError::CANCELLED));
        }
        let hear = |line: &str| peer.each(line.as_bytes(), LINE, |_| panic!("是回答"), |_| {});
        assert!(seen.try_recv().is_err(), "没答以前不做");
        hear(
            "{\"id\":1,\"result\":{}}\n{\"id\":2,\"error\":{\"code\":-32007,\"message\":\"x\"}}\n",
        );
        // 读不成的回答：多半是做成了
        hear("{\"id\":3,\"result\":{\"a\":tru}}\n");
        assert_eq!(
            seen.try_iter().collect::<Vec<_>>(),
            [(1, true), (2, false), (3, true)]
        );
        // 断开了的，没有答
        peer.close();
        assert!(seen.try_recv().is_err());
    }

    #[test]
    fn 一行太长的_不接着攒_不是消息的行说得出来() {
        let mut seen = Vec::new();
        let input = b"12345\n1234567890\r\nab\r\n\nlast";
        lines(&input[..], 5, |line, cut| {
            seen.push((String::from_utf8(line.to_vec()).unwrap(), cut));
            true
        });
        let whole = |text: &str| (text.to_string(), false);
        assert_eq!(
            seen,
            [
                whole("12345"),
                ("12345".to_string(), true),
                whole("ab"),
                whole(""),
                whole("last")
            ]
        );

        // 一直写、不换行的：到了上限就知道，不等它写完
        struct Endless;
        impl Read for Endless {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                buf.fill(b'x');
                Ok(buf.len())
            }
        }
        let peer = Peer::new(std::io::sink());
        let mut bad = Vec::new();
        let on = |_| panic!("不是消息");
        peer.each(BufReader::new(Endless), 100, on, |line| {
            bad.push(line.len())
        });
        assert_eq!(bad, [100]);
        let mut bad = Vec::new();
        let input = b"hello\n\n{\"id\":9,\"result\":1}\n[1]\n{\"a\":1}\n";
        peer.each(&input[..], LINE, on, |line| {
            bad.push(String::from_utf8(line.to_vec()).unwrap());
        });
        assert_eq!(bad, ["hello", "[1]", "{\"a\":1}"]);
    }

    #[test]
    fn 半个表情照样读_读不成的那一个马上知道_不等到时限() {
        // JavaScript 照字数截断的：半个写成 `\ud83d`，后面可能接着别的转义
        let line = br#"{"id":1,"result":["\ud83d","\ud83d\ude00","\\ud83d","\ude00\n","\ud83d\ud83d\ude00","\u4e2d"]}"#;
        let read = parse(line).unwrap();
        let wanted = json!([
            "\u{fffd}",
            "😀",
            "\\ud83d",
            "\u{fffd}\n",
            "\u{fffd}😀",
            "中"
        ]);
        assert_eq!(read["result"], wanted);
        assert!(mend(br#"{"a":"\u4e2d\ud83d\ude00\\"}"#).is_none());
        assert!(mend(br#"{"a":"\ud8"#).is_none() && mend(b"\\").is_none());

        // `NaN` 是 Python 写得出来的
        let peer = Peer::new(std::io::sink());
        let ask = |line: &'static [u8]| {
            let (send, receive) = mpsc::channel();
            peer.waiting().insert(7, Waiting::Answer(send, None));
            let mut bad = 0;
            peer.each(line, LINE, |_| panic!("没有要办的"), |_| bad += 1);
            assert_eq!(bad, 1);
            peer.waiting().clear();
            receive.recv().ok()
        };
        let err = ask(b"{\"jsonrpc\":\"2.0\",\"id\":7,\"result\":{\"n\":[1,NaN]}}\n");
        let err = err.unwrap().unwrap_err();
        assert!(err.message.starts_with("回答不是有效的 JSON："), "{err}");
        assert!(ask(b"{\"id\":7,\"error\":nope}\n").unwrap().is_err());
        // 看不出是哪一个的、不是等着的那个，都不算
        for line in [
            &b"{\"result\":NaN,\"id\":7}\n"[..],
            b"{\"id\":8,\"result\":NaN}\n",
            b"{\"id\":7,\"method\":\"host.ask\",\"params\":NaN}\n",
            b"{\"id\":7,\n",
            b"[7,NaN]\n",
        ] {
            assert!(ask(line).is_none());
        }

        // 对方问的写坏了：回它一个错
        let (write, read) = pipe();
        let peer = Peer::new(write);
        let line = &b"{\"id\":\"a1\",\"method\":\"host.ask\",\"params\":{\"x\":Infinity}}\n"[..];
        peer.each(line, LINE, |_| panic!("读不成"), |_| {});
        peer.close();
        let mut said = Vec::new();
        lines(BufReader::new(read), usize::MAX, |line, _| {
            said.push(serde_json::from_slice::<Value>(line).unwrap());
            true
        });
        assert_eq!((said.len(), &said[0]["id"]), (1, &json!("a1")));
        assert_eq!(said[0]["error"]["code"], RpcError::INVALID_PARAMS);
    }

    #[test]
    fn 没有的写成_null_也读得成() {
        #[derive(Debug, Default, PartialEq, Deserialize)]
        #[serde(default)]
        struct Host {
            name: String,
            tags: Vec<String>,
            note: Option<String>,
            inner: Option<Box<Host>>,
        }
        let read = |value| read::<Host>(value);
        let bare = json!({ "name": null, "tags": null, "note": null, "inner": { "tags": null } });
        let wanted = Host {
            inner: Some(Box::default()),
            ..Host::default()
        };
        assert_eq!(read(bare).unwrap(), wanted);
        // 列表里的照旧不收，写错了的照旧说得出是哪一格
        assert_eq!(
            read(json!({ "name": null, "tags": ["a", null] })).unwrap_err(),
            "tags[1]: invalid type: null, expected a string"
        );
        assert!(
            read(json!({ "name": 1 }))
                .unwrap_err()
                .starts_with("name: ")
        );
        // 收 null 的地方原样给
        let value: Value = super::read(json!({ "a": null })).unwrap();
        assert_eq!(value, json!({ "a": null }));
    }

    #[test]
    fn 回答读不成的_写明是哪个方法_不说参数不对() {
        let err = answer::<String>("command.run", json!(5)).unwrap_err();
        assert!(err.message.starts_with("command.run 的回答格式错误："));
        assert!(err.is(RpcError::OTHER) && err.data["en"].as_str().is_some());
    }

    #[test]
    fn 对方不读了_发的人不跟着卡住() {
        /// 写进去就不回来，像写满了的管子
        struct Full(mpsc::Receiver<()>);
        impl Write for Full {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                let _ = self.0.recv();
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let (free, full) = mpsc::channel();
        let peer = Peer::new(Full(full));
        let since = std::time::Instant::now();
        let asked = |limit| peer.call("view", json!({}), Duration::from_millis(limit));
        assert!(asked(50).unwrap_err().is(RpcError::TIMEOUT));
        peer.notify("ping", json!({ "n": 1 }));
        assert!(asked(50).unwrap_err().is(RpcError::TIMEOUT));
        assert!(since.elapsed() < Duration::from_secs(5) && !peer.is_closed());
        // 管子断了：等着的马上知道
        let waiting = peer.clone();
        let waiting =
            std::thread::spawn(move || waiting.call("view", json!({}), Duration::from_secs(30)));
        std::thread::sleep(Duration::from_millis(50));
        drop(free);
        let err = waiting.join().unwrap().unwrap_err();
        assert!(err.is(RpcError::CLOSED) && since.elapsed() < Duration::from_secs(10));
        assert!(peer.is_closed());
    }

    #[test]
    fn 有一行不是_utf8_后面的照样读() {
        let input = b"{\"method\":\"a\"}\n\xb4\xed\xce\xf3\r\n[1]\n{\"method\":\"\xe4\xb8\xad\"}";
        let mut seen = Vec::new();
        let on = |incoming| {
            if let Incoming::Notify { method, .. } = incoming {
                seen.push(method);
            }
        };
        Peer::new(std::io::sink()).read(&input[..], on, |_| {});
        assert_eq!(seen, ["a", "中"]);
        let mut count = 0;
        lines(&input[..], usize::MAX, |_, _| {
            count += 1;
            true
        });
        assert_eq!(count, 4);
    }

    #[test]
    fn 两头互相发请求_超时和断开() {
        let (a_out, b_in) = pipe();
        let (b_out, a_in) = pipe();
        let a = Peer::new(a_out);
        let b = Peer::new(b_out);
        let b_reader = b.clone();
        let b_thread = std::thread::spawn(move || {
            let peer = b_reader.clone();
            let on = |incoming| {
                if let Incoming::Request { id, method, params } = incoming {
                    match method.as_str() {
                        "echo" => peer.respond(id, Ok(params)),
                        "slow" => {}
                        _ => peer.respond(
                            id,
                            Err(RpcError::new(RpcError::METHOD_NOT_FOUND, "没有这个方法")),
                        ),
                    }
                }
            };
            b_reader.read(BufReader::new(b_in), on, |_| {});
        });
        let a_reader = a.clone();
        let a_thread =
            std::thread::spawn(move || a_reader.read(BufReader::new(a_in), |_| {}, |_| {}));
        let second = Duration::from_secs(5);
        assert_eq!(
            a.call("echo", json!({"x": "中文"}), second).unwrap()["x"],
            "中文"
        );
        let err = a.call("nope", Value::Null, second).unwrap_err();
        assert!(err.is(RpcError::METHOD_NOT_FOUND));
        let err = a
            .call("slow", Value::Null, Duration::from_millis(50))
            .unwrap_err();
        assert!(err.is(RpcError::TIMEOUT));
        // 一头断了：另一头读到头，之后的请求马上失败
        a.close();
        b_thread.join().unwrap();
        assert!(b.is_closed());
        assert!(
            b.call("echo", Value::Null, second)
                .unwrap_err()
                .is(RpcError::CLOSED)
        );
        a_thread.join().unwrap();
    }
}
