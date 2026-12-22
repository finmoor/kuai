//! 收发：一行一条 JSON（UTF-8），JSON-RPC 2.0，双向（两边都能发请求和通知）。kuaid 和插件用同一份。

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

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
    /// 文件加了密，打不开（`preview.open`）
    pub const LOCKED: i64 = -32011;
    /// 要的那一样不存在（`files.*`）
    pub const MISSING: i64 = -32012;
    /// 没有权限（`files.*`）
    pub const DENIED: i64 = -32013;
    /// 已经有了（`files.*`）
    pub const EXISTS: i64 = -32014;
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

    /// 带上英文的说法。
    pub fn en(mut self, english: impl Into<String>) -> RpcError {
        self.data = json!({ "en": english.into() });
        self
    }

    /// 照现在的界面语言说。
    pub fn said(&self) -> String {
        let english = (fr_core::i18n::lang() == fr_core::i18n::Lang::En)
            .then(|| self.data["en"].as_str())
            .flatten();
        english.unwrap_or(&self.message).to_string()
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

type Waiting = mpsc::Sender<Result<Value, RpcError>>;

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
        self.call_while(method, params, || {
            match end.saturating_duration_since(Instant::now()) {
                Duration::ZERO => Err(RpcError::timeout()),
                left => Ok(left),
            }
        })
    }

    /// 发请求，等回答。`wait` 说接着等多久再问它一次；它说不等了（`Err`）就照它的错回，请对方停手（通知
    /// `cancel`，带着请求的编号）。
    pub fn call_while(
        &self,
        method: &str,
        params: Value,
        mut wait: impl FnMut() -> Result<Duration, RpcError>,
    ) -> Result<Value, RpcError> {
        if self.is_closed() {
            return Err(RpcError::closed());
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (send, receive) = mpsc::channel();
        (self.waiting.lock().unwrap_or_else(|e| e.into_inner())).insert(id, send);
        let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        if !self.write(&message) {
            self.forget(id);
            return Err(RpcError::closed());
        }
        loop {
            let left = match wait() {
                Ok(left) => left,
                Err(err) => {
                    self.forget(id);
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

    fn forget(&self, id: u64) {
        (self.waiting.lock().unwrap_or_else(|e| e.into_inner())).remove(&id);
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
    pub fn read(&self, input: impl BufRead, on: impl FnMut(Incoming)) {
        self.each(input, on);
        self.close();
    }

    /// 同 [`Self::read`]，读到头不断开：还有话要说的自己断（[`Self::finish`]）。
    pub fn each(&self, input: impl BufRead, mut on: impl FnMut(Incoming)) {
        lines(input, |line| {
            let Ok(Value::Object(mut map)) = serde_json::from_slice(line) else {
                return;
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
                    let Some(id) = id.as_u64() else { return };
                    let waiting =
                        (self.waiting.lock().unwrap_or_else(|e| e.into_inner())).remove(&id);
                    let Some(waiting) = waiting else { return };
                    let result = match map.remove("error") {
                        Some(error) => Err(serde_json::from_value(error)
                            .unwrap_or_else(|_| RpcError::other("对方报了看不懂的错"))),
                        None => Ok(map.remove("result").unwrap_or(Value::Null)),
                    };
                    let _ = waiting.send(result);
                }
                (None, None) => {}
            }
        });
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
        (self.waiting.lock().unwrap_or_else(|e| e.into_inner())).clear();
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
}

/// 一行行读到头，每行（不带换行）交给 `on`。照字节断行：有一行不是 UTF-8，后面的照样读。
pub fn lines(mut input: impl BufRead, mut on: impl FnMut(&[u8])) {
    let mut line = Vec::new();
    while matches!(input.read_until(b'\n', &mut line), Ok(read) if read > 0) {
        let text = line.strip_suffix(b"\n").unwrap_or(&line);
        on(text.strip_suffix(b"\r").unwrap_or(text));
        line.clear();
    }
}

/// 把参数读成 `T`；读不成报参数不对。
pub fn params<T: for<'de> Deserialize<'de>>(value: Value) -> Result<T, RpcError> {
    serde_json::from_value(value).map_err(RpcError::bad_params)
}

/// 把回答写成 JSON。
pub fn result<T: Serialize>(value: T) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(|err| RpcError::other(err.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Read};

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
        let done = peer.call_while("files.get", json!({}), || {
            left -= 1;
            match left {
                0 => Err(RpcError::cancelled()),
                _ => Ok(Duration::from_millis(1)),
            }
        });
        assert!(done.unwrap_err().is(RpcError::CANCELLED));
        let done = peer.call("view", json!({}), Duration::from_millis(1));
        assert!(done.unwrap_err().is(RpcError::TIMEOUT));
        peer.close();
        let mut sent = Vec::new();
        lines(BufReader::new(read), |line| {
            sent.push(serde_json::from_slice::<Value>(line).unwrap());
        });
        assert_eq!(sent.len(), 4);
        for pair in sent.chunks(2) {
            assert_eq!(pair[1]["method"], "cancel");
            assert_eq!(pair[1]["params"]["id"], pair[0]["id"]);
        }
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
        Peer::new(std::io::sink()).read(&input[..], |incoming| {
            if let Incoming::Notify { method, .. } = incoming {
                seen.push(method);
            }
        });
        assert_eq!(seen, ["a", "中"]);
        let mut count = 0;
        lines(&input[..], |_| count += 1);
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
            b_reader.read(BufReader::new(b_in), |incoming| {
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
            });
        });
        let a_reader = a.clone();
        let a_thread = std::thread::spawn(move || a_reader.read(BufReader::new(a_in), |_| {}));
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
