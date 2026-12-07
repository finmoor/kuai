//! 连本机的常驻进程，说和桌面端一样的接口（`fr_core::protocol`）。kuaid 问密码、要确认主机密钥时
//! 在终端里问人；不在终端里就取消。

use std::io::BufReader;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow};
use fr_core::i18n::{lang, tr};
use fr_core::protocol::{self, Ask, AskKind, Hello, Request, Response, method as m};
use fr_core::tf;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::daemon::{Paths, Stream, dial};

/// 请 1.x 的常驻进程换成这一版以后，等新的那个最多这么久
const LEGACY_WAIT: Duration = Duration::from_secs(15);

/// 写请求的那一头：接入终端时另一个线程也要写（按键）。
#[derive(Clone)]
pub struct Writer(Arc<Mutex<Stream>>);

impl Writer {
    pub fn send(&self, id: u64, method: &str, params: Value, payload: &[u8]) -> Result<()> {
        let request = Request {
            id,
            method: method.into(),
            params,
            bytes: payload.len() as u64,
        };
        let mut stream = self.0.lock().unwrap();
        protocol::write_message(&mut *stream, &request, payload).context(tr("常驻进程连接已断开"))
    }

    /// 关掉连接：另一个线程里卡在读上的马上回来。
    pub fn close(&self) {
        let _ = self.0.lock().unwrap().shutdown(std::net::Shutdown::Both);
    }
}

pub struct Client {
    reader: BufReader<Stream>,
    pub writer: Writer,
    next: u64,
    pub hello: Hello,
}

/// 流里的一块。
pub struct Chunk {
    pub result: Option<Value>,
    pub bytes: Vec<u8>,
    /// 最后一块
    pub last: bool,
}

impl Client {
    /// 连上常驻进程。`start`：没在跑就拉起来；不拉的连不上报「常驻进程未运行」。
    pub fn connect(start: bool) -> Result<Client> {
        let stream = match start {
            true => crate::bridge::open(),
            false => Client::existing(),
        };
        match stream.and_then(Client::over) {
            Ok(client) => Ok(client),
            Err(err) => Client::after_legacy().unwrap_or(Err(err)),
        }
    }

    /// 只连正在跑的：没在跑是 None。
    pub fn running() -> Result<Option<Client>> {
        let paths = Paths::new()?;
        let result = match dial(&paths) {
            Ok(stream) => Client::over(stream).map(Some),
            Err(_) => Ok(None),
        };
        match result {
            Ok(Some(client)) => Ok(Some(client)),
            other => Client::after_legacy().map_or(other, |client| client.map(Some)),
        }
    }

    /// 还是 1.x 的常驻进程（不认 `hello`；Windows 上听的是端口，连管道连不上）：请它原地换成这一版、
    /// 终端带过去，等新的那个连得上。不是 1.x 的是 None。过渡用，只留一版。
    fn after_legacy() -> Option<Result<Client>> {
        let paths = Paths::new().ok()?;
        let exe = crate::exe().ok()?;
        if !crate::bridge::upgrade_legacy(&paths, &exe) {
            return None;
        }
        let deadline = Instant::now() + LEGACY_WAIT;
        loop {
            if let Ok(stream) = dial(&paths)
                && let Ok(client) = Client::over(stream)
            {
                return Some(Ok(client));
            }
            if Instant::now() >= deadline {
                let message = tr("常驻进程启动超时。请运行 kuaid log 查看日志。");
                return Some(Err(anyhow!("{message}")));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn existing() -> Result<Stream> {
        let paths = Paths::new()?;
        dial(&paths).map_err(|_| {
            super::out::Fail {
                code: super::out::FAILED,
                message: tr("常驻进程未运行。请运行 kuaid daemon start。").into(),
            }
            .into()
        })
    }

    fn over(stream: Stream) -> Result<Client> {
        // 连的时候可能设了读超时（Windows）：之后等多久都行（开终端、等回复）
        let _ = stream.set_read_timeout(None);
        let reader = BufReader::new(stream.try_clone().context(tr("套接字不可用"))?);
        let mut client = Client {
            reader,
            writer: Writer(Arc::new(Mutex::new(stream))),
            next: 1,
            hello: Hello::default(),
        };
        let ask = json!({
            "api": protocol::API,
            "client": format!("kuaid-cli/{}", crate::VERSION),
            "lang": lang().code(),
        });
        client.hello = client.call_as(m::HELLO, ask)?;
        // 1.x 的常驻进程也认 hello，回的没有 api（是 0）：报错，调用的人接着请它原地换成这一版
        let theirs = client.hello.api;
        if theirs > protocol::API {
            anyhow::bail!("{}", tr("当前 kuaid 版本低于常驻进程。请使用新版 kuaid。"));
        }
        if theirs < protocol::API {
            anyhow::bail!("{}", tr("常驻进程版本过低。请运行 kuaid daemon upgrade。"));
        }
        Ok(client)
    }

    /// 发一个请求，返回它的编号。
    pub fn send(&mut self, method: &str, params: Value, payload: &[u8]) -> Result<u64> {
        let id = self.next;
        self.next += 1;
        self.writer.send(id, method, params, payload)?;
        Ok(id)
    }

    /// 读下一条消息。kuaid 的提问在这里就答了，不交出去。
    pub fn next(&mut self) -> Result<(Response, Vec<u8>)> {
        loop {
            let (response, payload) = protocol::read_message::<_, Response>(&mut self.reader)?
                .context(tr("常驻进程连接已断开"))?;
            if let Some(ask) = &response.ask {
                let answer = answer(ask);
                let params = json!({ "id": ask.id, "answer": answer });
                self.writer.send(0, m::ANSWER, params, &[])?;
                continue;
            }
            return Ok((response, payload));
        }
    }

    /// 调一个方法，等它的结果。
    pub fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        Ok(self.call_with(method, params, &[])?.0)
    }

    /// 同 [`Self::call`]，结果按类型读出来。
    pub fn call_as<T: DeserializeOwned>(&mut self, method: &str, params: Value) -> Result<T> {
        let value = self.call(method, params)?;
        serde_json::from_value(value).context(tr("kuaid 返回的结果格式错误"))
    }

    /// 带着数据调，结果连同回应带的数据一起返回。
    pub fn call_with(
        &mut self,
        method: &str,
        params: Value,
        payload: &[u8],
    ) -> Result<(Value, Vec<u8>)> {
        let id = self.send(method, params, payload)?;
        loop {
            let (response, bytes) = self.next()?;
            if response.id != id || response.chunk {
                continue;
            }
            if let Some(err) = response.error {
                return Err(err.into());
            }
            return Ok((response.result.unwrap_or(Value::Null), bytes));
        }
    }

    /// 调一个流式的方法：每块交给 `each`，它返回假就取消，等流结束。
    pub fn stream(
        &mut self,
        method: &str,
        params: Value,
        mut each: impl FnMut(Chunk) -> Result<bool>,
    ) -> Result<()> {
        let id = self.send(method, params, &[])?;
        self.follow(id, &mut each)
    }

    /// 接着读编号为 `id` 的流，直到它结束或者 `each` 返回假（取消它，不等：订阅、接入终端这些
    /// 取消了就不再有消息）。
    pub fn follow(&mut self, id: u64, each: &mut dyn FnMut(Chunk) -> Result<bool>) -> Result<()> {
        loop {
            let (response, bytes) = self.next()?;
            if response.id != id {
                continue;
            }
            if let Some(err) = response.error {
                return Err(err.into());
            }
            let last = !response.chunk;
            let going = each(Chunk {
                result: response.result,
                bytes,
                last,
            })?;
            if last {
                return Ok(());
            }
            if !going {
                return self.writer.send(0, m::CANCEL, json!({ "id": id }), &[]);
            }
        }
    }

    /// 改主机状态（仓库、工作区、预设、主机……），返回改完的整份。
    pub fn apply(&mut self, ops: Vec<fr_core::store::Op>) -> Result<fr_core::store::Store> {
        self.call_as(m::STATE_APPLY, json!({ "ops": ops }))
    }

    pub fn store(&mut self) -> Result<fr_core::store::Store> {
        self.call_as(m::STATE_GET, json!({}))
    }

    /// 这台主机是不是 Windows。
    pub fn windows(&self) -> bool {
        self.hello.os == "windows"
    }
}

/// kuaid 问的话：在终端里问人，回答原样给；不在终端里取消（null）。
fn answer(ask: &Ask) -> Value {
    if !super::out::can_ask() {
        return Value::Null;
    }
    let asked = match ask.kind {
        AskKind::Password | AskKind::Passphrase => super::tty::secret(&prompt_text(&ask.prompt)),
        AskKind::HostKey => {
            let host = ask.host.as_deref().unwrap_or_default();
            eprintln!(
                "{}",
                tf!(
                    "首次连接 {host} · 密钥类型 {kind} · 指纹 {fingerprint}",
                    host = host,
                    kind = ask.key_type.as_deref().unwrap_or_default(),
                    fingerprint = ask.fingerprint.as_deref().unwrap_or_default()
                )
            );
            super::tty::line(tr("信任此主机吗？[y/N] ")).map(|reply| {
                match reply.trim().to_ascii_lowercase().as_str() {
                    "y" | "yes" => "yes".to_string(),
                    _ => "no".to_string(),
                }
            })
        }
        AskKind::Text => super::tty::line(&prompt_text(&ask.prompt)),
    };
    match asked {
        Ok(text) => Value::String(text),
        Err(_) => Value::Null,
    }
}

/// 提问的原文末尾补一个空格。
fn prompt_text(prompt: &str) -> String {
    let prompt = prompt.trim_end();
    format!("{prompt} ")
}
