//! 连本机的常驻进程，说和桌面端一样的接口（`fr_core::protocol`）。kuaid 问密码、要确认主机密钥时
//! 在终端里问人；不在终端里就取消。
//!
//! 带 `--host` 时再经它通到名单里的那台主机（握手带 `host`）：之后这条连接上的消息由本机的常驻进程
//! 原样转过去，各个命令照旧办，办在那台主机上。

use crate::sync::LockExt as _;
use std::fmt;
use std::io::{BufReader, IsTerminal as _};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow};
use fr_core::i18n::{lang, tr};
use fr_core::protocol::{
    self, ApiError, Ask, AskKind, Hello, HelloAsk, HostEvent, Request, Response, method as m,
};
use fr_core::tf;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::daemon::{Paths, Stream, dial};

/// 请 1.x 的常驻进程换成这一版以后，等新的那个最多这么久
const LEGACY_WAIT: Duration = Duration::from_secs(15);
/// 在运行环境里：常驻进程听着的专用套接字在哪（[`crate::mcp::boxed`]）
pub const SOCK: &str = "KUAI_SOCK";

/// `--host` 给的主机。
static TARGET: OnceLock<Option<String>> = OnceLock::new();
/// 这次运行的命令是启动常驻进程：经 `--host` 连的那台被关闭了也拉起来（见 [`Client::start`]）。
static START: OnceLock<()> = OnceLock::new();
/// 经 `--host` 连上的那台主机。
static REMOTE: OnceLock<Remote> = OnceLock::new();

/// 经 `--host` 办事的那台主机：路径照它的写法、从它的主目录算（见 [`super::path`]）。
pub struct Remote {
    pub windows: bool,
    pub home: String,
}

/// 记下 `--host`：这次运行的命令都办在那台主机上。解析完命令行设一次。
pub fn set_target(host: Option<String>) {
    let _ = TARGET.set(host);
}

pub fn target() -> Option<&'static str> {
    TARGET.get().and_then(|host| host.as_deref())
}

/// 经 `--host` 连上的主机；在这台电脑上办事的是 None。
pub fn remote() -> Option<&'static Remote> {
    REMOTE.get()
}

/// 通到别的主机的连接断了，消息是原因。不是接口回的错误（`ApiError`）：这条连接不能再用。
#[derive(Debug)]
pub struct Lost(String);

impl fmt::Display for Lost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Lost {}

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
        let mut stream = self.0.locked();
        protocol::write_message(&mut *stream, &request, payload).context(tr("常驻进程连接已断开"))
    }

    /// 关掉连接：另一个线程里卡在读上的马上回来。
    pub fn close(&self) {
        let _ = self.0.locked().shutdown(std::net::Shutdown::Both);
    }
}

pub struct Client {
    reader: BufReader<Stream>,
    pub writer: Writer,
    next: u64,
    pub hello: Hello,
    /// 通到了哪台主机（本机名单里的键，见 [`Self::join`]）；本机是 None
    joined: Option<String>,
}

/// 流里的一块。
pub struct Chunk {
    pub result: Option<Value>,
    pub bytes: Vec<u8>,
    /// 最后一块
    pub last: bool,
}

impl Client {
    /// 连上常驻进程。`start`：没在跑就拉起来；不拉的连不上报「常驻进程未运行」。带 `--host` 的接着
    /// 通到那台主机。
    pub fn connect(start: bool) -> Result<Client> {
        let mut client = match Client::socket(start).and_then(Client::over) {
            Ok(client) => client,
            Err(err) => Client::after_legacy().unwrap_or(Err(err))?,
        };
        if let Some(host) = target() {
            client.onward(host)?;
        }
        Ok(client)
    }

    /// 明确启动（`daemon start`、`daemon restart`）：被关闭了的也拉起来，带 `--host` 的是那台主机的。
    pub fn start() -> Result<Client> {
        if target().is_none() {
            crate::closed::clear();
        }
        let _ = START.set(());
        Client::connect(true)
    }

    /// 连这台电脑上正在运行的，不拉起来。
    pub fn nearby() -> Result<Client> {
        Client::socket(false).and_then(Client::over)
    }

    /// 另开一条连接，就到这台电脑的常驻进程为止，不管 `--host`。
    pub fn here() -> Result<Client> {
        Client::socket(true).and_then(Client::over)
    }

    /// 通到了哪台主机：它在这台电脑名单里的键。
    pub fn joined(&self) -> Option<&str> {
        self.joined.as_deref()
    }

    /// 另开一条连接通到 `host`（编号或名称，在这台电脑的名单里找）：一条命令要同时和两台主机说话时用
    /// （`--host` 给的那台照旧是 [`Self::connect`]）。
    pub fn to_host(host: &str) -> Result<Client> {
        let mut client = Client::here()?;
        let (key, name) = client.locate(host)?;
        client.join(&key, &name)?;
        Ok(client)
    }

    /// 只连正在跑的：没在跑是 None。带 `--host` 的不分：本机的常驻进程要转接，没在跑就拉起来；那台
    /// 主机上的由它连接时拉起来。
    pub fn running() -> Result<Option<Client>> {
        if target().is_some() {
            return Client::connect(true).map(Some);
        }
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
                let message = tr("常驻进程启动超时。请运行 kuai log 查看日志。");
                return Some(Err(anyhow!("{message}")));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// `start`：没在跑就拉起来。在运行环境里只走专用的套接字，不在里面另起一个。
    fn socket(start: bool) -> Result<Stream> {
        #[cfg(unix)]
        if let Some(sock) = std::env::var_os(SOCK) {
            return Ok(Stream::connect(sock)?);
        }
        if start {
            return crate::bridge::open().map_err(closed_here);
        }
        let paths = Paths::new()?;
        dial(&paths).map_err(|_| {
            super::out::Fail {
                code: super::out::FAILED,
                message: tr("常驻进程未运行。请运行 kuai daemon start。").into(),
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
            joined: None,
        };
        let ask = json!({
            "api": protocol::API,
            "client": fr_core::offers::Client::hello(),
            "lang": lang().code(),
        });
        client.hello = client.call_as(m::HELLO, ask)?;
        fr_core::program::hosted_here(&client.hello.machine, &client.hello.programs);
        // 1.x 的常驻进程也认 hello，回的没有 api（是 0）：报错，调用的人接着请它原地换成这一版
        let theirs = client.hello.api;
        if theirs > protocol::API {
            anyhow::bail!("{}", tr("当前 kuai 版本低于常驻进程。请使用新版 kuai。"));
        }
        if theirs < protocol::API {
            anyhow::bail!("{}", tr("常驻进程版本过低。请运行 kuai daemon upgrade。"));
        }
        Ok(client)
    }

    /// 通到 `--host` 给的主机（见 [`Self::locate`]）。
    fn onward(&mut self, query: &str) -> Result<()> {
        let (key, name) = self.locate(query)?;
        self.go(&key, &name)
    }

    /// 把这条连接通到主机 `key`，之后的事都办在那台上。
    fn go(&mut self, key: &str, name: &str) -> Result<()> {
        self.join(key, name)?;
        let _ = REMOTE.set(Remote {
            windows: self.windows(),
            home: self.hello.home.clone(),
        });
        Ok(())
    }

    /// `query` 是会话号（`dev2-t001`，见 [`fr_core::session_no`]）的：这条连接通到它那台主机，回会话在那台上的
    /// 编号。只有编号的（`t001`）去掉补的零；别的原样。
    pub fn reach(&mut self, query: &str) -> Result<String> {
        let Some((code, term)) = fr_core::session_no::split(query) else {
            return Ok(fr_core::session_no::plain(query).unwrap_or_else(|| query.to_string()));
        };
        let store = self.store()?;
        match store.by_code(&code) {
            Some(None) => Ok(term),
            Some(Some(id)) => {
                let name = store.server(id).map_or(id, |server| &server.name);
                let key = match &self.joined {
                    Some(base) => format!("{base}>{id}"),
                    None => id.to_string(),
                };
                self.go(&key, name)?;
                Ok(term)
            }
            // 名字里正好有这样的写法：照名字找
            None if store.codes.is_empty() => Ok(query.to_string()),
            None => Err(ApiError::not_found(tf!(
                "未找到编号为 {code} 的主机。新添加的主机请先连接一次。",
                code = code
            ))),
        }
    }

    /// 照编号或名称找主机，在这条连接通到的那台的名单里找。`A>B` 是 A 名下的 B：B 在 A 的名单里找
    /// （另开一条连接通到 A，读它的名单），可以再往后。返回键（`sa>sb`，从这条连接通到的那台算）和
    /// 给人看的名字。
    pub fn locate(&mut self, query: &str) -> Result<(String, String)> {
        let named = |server: &'_ fr_core::store::Server| (server.id.clone(), server.name.clone());
        let find = |store: &fr_core::store::Store, query: &str| {
            super::data::find_server(store, query).map(named)
        };
        let mut parts = query.split('>').map(str::trim);
        let (mut key, mut name) = find(&self.store()?, parts.next().unwrap_or_default())?;
        for part in parts {
            // 这一段在前一台的名单里：另开一条连接通到它，读它的名单（到它的 ssh 接着还用）
            let mut via = Client::over(crate::bridge::open()?)?;
            let full = match &self.joined {
                Some(base) => format!("{base}>{key}"),
                None => key.clone(),
            };
            via.join(&full, &name)?;
            let (id, next) = find(&via.store()?, part)?;
            (key, name) = (format!("{key}>{id}"), next);
        }
        Ok((key, name))
    }

    /// 把这条连接通到主机 `key`（本机名单里的 id，它名下的是 `sa>sb`；`name` 是给人看的名字）：再握
    /// 一次手、带上它，本机的常驻进程连过去（要密码、要确认主机密钥照旧在终端里问），握手的结果换成
    /// 那台主机的。
    fn join(&mut self, key: &str, name: &str) -> Result<()> {
        let ask = HelloAsk {
            api: protocol::API,
            client: fr_core::offers::Client::hello(),
            lang: lang().code().into(),
            host: key.to_string(),
            start: START.get().is_some(),
            ..HelloAsk::default()
        };
        let id = self.send(m::HELLO, serde_json::to_value(&ask)?, &[])?;
        let (mut hello, mut said) = (Value::Null, false);
        let followed = self.follow(id, &mut |chunk| {
            let result = chunk.result.unwrap_or_default();
            if chunk.last {
                hello = result;
                return Ok(true);
            }
            // 装要等一会儿：有人看着就说一声
            let installing =
                serde_json::from_value::<HostEvent>(result).is_ok_and(|event| event.installing);
            if installing && !said && std::io::stderr().is_terminal() {
                said = true;
                errln!("{}", tf!("正在 {host} 上安装 kuaid…", host = name));
            }
            Ok(true)
        });
        if followed.as_ref().is_err_and(ApiError::closed_in) {
            anyhow::bail!(
                "{}",
                tf!(
                    "{host} 的常驻进程已关闭。请运行 kuai --host {host} daemon start。",
                    host = name
                )
            );
        }
        followed?;
        self.hello = serde_json::from_value(hello).context(tr("常驻进程返回的结果格式错误"))?;
        fr_core::program::hosted(&self.hello.machine, &self.hello.programs);
        self.joined = Some(key.to_string());
        Ok(())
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
            // 通到别的主机的连接：那头断了，本机的常驻进程回一条编号为 0 的错误（原因）再挂断
            if response.id == 0
                && let Some(error) = response.error
            {
                return Err(Lost(error.message).into());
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
        serde_json::from_value(value).context(tr("常驻进程返回的结果格式错误"))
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

    /// 同 [`Self::apply`]，只在主机上的名单还是修订号 `rev` 那一份时改（整份换掉的，免得盖掉
    /// 别处刚存的；不是了报冲突）。
    pub fn apply_at(
        &mut self,
        ops: Vec<fr_core::store::Op>,
        rev: u64,
    ) -> Result<fr_core::store::Store> {
        self.call_as(m::STATE_APPLY, json!({ "ops": ops, "rev": rev }))
    }

    pub fn store(&mut self) -> Result<fr_core::store::Store> {
        self.call_as(m::STATE_GET, json!({}))
    }

    /// 这台主机是不是 Windows。
    pub fn windows(&self) -> bool {
        self.hello.os == "windows"
    }

    /// 常驻进程有这项新功能（握手时报的 `capabilities`）；没有就报错，说是哪一版（经 `--host` 连的
    /// 主机可能还是旧版）。
    pub fn require(&self, capability: &str) -> Result<()> {
        if self
            .hello
            .capabilities
            .iter()
            .any(|have| have == capability)
        {
            return Ok(());
        }
        anyhow::bail!(
            "{}",
            fr_core::tf!(
                "此主机的 kuaid {version} 不支持此功能，请更新",
                version = self.hello.version.as_str()
            )
        )
    }
}

/// 这台电脑的常驻进程被人关闭了（见 [`crate::closed`]）：不替人拉起来，说怎么启动。
fn closed_here(err: anyhow::Error) -> anyhow::Error {
    match ApiError::closed_in(&err) {
        true => super::out::Fail {
            code: super::out::FAILED,
            message: tr("常驻进程已关闭。请运行 kuai daemon start。").into(),
        }
        .into(),
        false => err,
    }
}

/// kuaid 问的话：在终端里问人，回答原样给；不在终端里取消（null）。
fn answer(ask: &Ask) -> Value {
    if let Some(form) = &ask.form {
        return match super::form::fill(form) {
            Ok(text) => Value::String(text),
            Err(err) => {
                errln!("{err:#}");
                Value::Null
            }
        };
    }
    if !super::out::can_ask() {
        return Value::Null;
    }
    let asked = match ask.kind {
        AskKind::Password | AskKind::Passphrase => super::tty::secret(&prompt_text(&ask.prompt)),
        AskKind::HostKey => {
            let host = ask.host.as_deref().unwrap_or_default();
            errln!(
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
        AskKind::Text | AskKind::Form => super::tty::line(&prompt_text(&ask.prompt)),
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
