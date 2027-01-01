//! 插件问 kuaid 的（`host.*`）：每件另起线程答，不挡着收它别的消息。
//!
//! 做到一半问人（`host.ask`）、报进度（`host.progress`）要带着正在做的那个请求的记号（`by.ask`，见
//! [`Doing`]）：记号只在请求做的时候、只对收到它的那个插件有用。等人的时间不算进时限，也不占着道。

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use fr_core::form;
use fr_core::i18n::tr;
use fr_core::protocol::AskForm;
use fr_core::tf;
use fr_plugin::proto::{HostAnswer, HostAsk, HostKeep, HostKept, HostProgress};
use fr_plugin::rpc::{self, RpcError};
use fr_plugin::shape;
use serde_json::{Value, json};

use super::caller::{Caller, Progress};
use super::mask::Masks;
use super::safe::{Owner, Safe};
use super::trace::{Journal, Trace};

/// 排队最多等这么久
const QUEUE: Duration = Duration::from_secs(30);
/// 有人在等的请求，隔这么久看一眼他还等不等
const LOOK: Duration = Duration::from_millis(100);
/// 不等了的请求，插件没答也最多再占这么久的位置
const LATE: Duration = match cfg!(test) {
    true => Duration::from_millis(600),
    false => rpc::LATE,
};
/// 进度最多隔这么久报给客户端一次
const GAP: Duration = Duration::from_millis(100);
/// 一个插件同时问着的最多这么多件
const MOST: u32 = 32;
/// 提问框里标题、正文、按钮最多几个字，最多几格
pub(super) const TITLE: usize = 200;
pub(super) const TEXT: usize = 4000;
const BUTTON: usize = 30;
const FIELDS: usize = 20;
/// 插件自己存的一个密钥最长几个字节
const KEEP: usize = 64 * 1024;

/// 一条道：同时最多放进去几个请求，多的排队。
pub struct Lane {
    seats: Mutex<Seats>,
    freed: Condvar,
}

struct Seats {
    /// 还能放几个。等人的请求让出来、答完再拿回去时不排队，会少于零
    free: i32,
    /// 不等了、插件多半还在做的（[`Late`]）：编号 → 从什么时候起。过了 [`LATE`] 不算占着
    late: HashMap<u64, Instant>,
    next: u64,
}

/// 不等了的请求还占着的那个位置：插件答了、断开了才丢掉（见 [`rpc::Peer::call_while`]），这时让出来。
struct Late {
    lane: Arc<Lane>,
    id: u64,
}

impl Drop for Late {
    fn drop(&mut self) {
        let mut seats = self.lane.seats();
        // 没了的是已经过了 [`LATE`]、让出来了
        if seats.late.remove(&self.id).is_some() {
            seats.free += 1;
            self.lane.freed.notify_one();
        }
    }
}

impl Lane {
    pub fn new(size: u32) -> Arc<Lane> {
        Arc::new(Lane {
            seats: Mutex::new(Seats {
                free: size.clamp(1, 1000) as i32,
                late: HashMap::new(),
                next: 0,
            }),
            freed: Condvar::new(),
        })
    }

    fn seats(&self) -> MutexGuard<'_, Seats> {
        self.seats.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 排队进去；排了 [`QUEUE`] 还没轮到、`stopped` 说不等了的不排了。
    pub fn enter(&self, stopped: impl Fn() -> bool) -> Result<(), RpcError> {
        let since = Instant::now();
        let mut seats = self.seats();
        loop {
            let before = seats.late.len();
            seats.late.retain(|_, at| at.elapsed() < LATE);
            seats.free += (before - seats.late.len()) as i32;
            if seats.free > 0 {
                seats.free -= 1;
                return Ok(());
            }
            if stopped() {
                return Err(RpcError::cancelled());
            }
            if since.elapsed() >= QUEUE {
                return Err(RpcError::new(RpcError::BUSY, "插件正忙").en("The plugin is busy"));
            }
            seats = (self.freed.wait_timeout(seats, LOOK))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    fn take(&self) {
        self.seats().free -= 1;
    }

    fn leave(&self) {
        self.seats().free += 1;
        self.freed.notify_one();
    }

    /// 占着的那个位置先不让，等插件答了再让。
    fn late(self: &Arc<Self>) -> Late {
        let mut seats = self.seats();
        seats.next += 1;
        let id = seats.next;
        seats.late.insert(id, Instant::now());
        Late {
            lane: self.clone(),
            id,
        }
    }
}

/// 一个请求最多等多久（从交给插件算起，等人的时间不算）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Limit {
    Total(Duration),
    /// 做得久的：这么久没动静才算
    Still(Duration),
}

/// 交给了插件、还没答的一个请求。占着一条道的一个位置，[`Doing::done`] 时让出来。
pub struct Doing {
    lane: Arc<Lane>,
    limit: Limit,
    /// 没人在场的没有
    caller: Option<Caller>,
    clock: Mutex<Clock>,
    /// 上次把进度报给客户端是什么时候
    told: Mutex<Option<Instant>>,
}

struct Clock {
    /// 停表以前走了多久
    spent: Duration,
    /// 从什么时候又走起；停着的没有
    since: Option<Instant>,
    /// 正在等人答的几件
    asking: u32,
    over: bool,
}

impl Doing {
    /// `lane` 是已经排进去了的。
    pub fn new(lane: Arc<Lane>, limit: Limit, caller: Option<Caller>) -> Arc<Doing> {
        Arc::new(Doing {
            lane,
            limit,
            caller,
            clock: Mutex::new(Clock {
                spent: Duration::ZERO,
                since: Some(Instant::now()),
                asking: 0,
                over: false,
            }),
            told: Mutex::new(None),
        })
    }

    fn clock(&self) -> MutexGuard<'_, Clock> {
        self.clock.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 接着等多久再来问；不等了是 Err。
    pub fn left(&self) -> Result<Duration, RpcError> {
        if self.caller.as_ref().is_some_and(Caller::stopped) {
            return Err(RpcError::cancelled());
        }
        let left = {
            let clock = self.clock();
            let Some(since) = clock.since else {
                return Ok(LOOK);
            };
            let (Limit::Total(limit) | Limit::Still(limit)) = self.limit;
            limit.saturating_sub(clock.spent + since.elapsed())
        };
        match (left.is_zero(), &self.caller, self.limit) {
            (true, ..) => Err(RpcError::timeout()),
            (_, None, Limit::Total(_)) => Ok(left),
            _ => Ok(left.min(LOOK)),
        }
    }

    /// 有动静：没动静才算的从头算起。
    pub fn moved(&self) {
        let mut clock = self.clock();
        if let (Limit::Still(_), Some(since)) = (self.limit, &mut clock.since) {
            *since = Instant::now();
            clock.spent = Duration::ZERO;
        }
    }

    /// 做完了。
    pub fn done(&self) {
        let mut clock = self.clock();
        if !std::mem::replace(&mut clock.over, true) && clock.asking == 0 {
            self.lane.leave();
        }
    }

    /// 不等它了：插件多半还在做，位置占到回的这个丢掉。
    pub fn late(&self) -> Box<dyn Send> {
        let mut clock = self.clock();
        match !std::mem::replace(&mut clock.over, true) && clock.asking == 0 {
            true => Box::new(self.lane.late()),
            // 正在等人答的，位置早让出来了
            false => Box::new(()),
        }
    }

    /// 等人答：停表、让出道。`wait` 返回以后接着走。请求已经做完了的不问。
    fn asking<T>(&self, wait: impl FnOnce() -> Option<T>) -> Option<T> {
        {
            let mut clock = self.clock();
            if clock.over {
                return None;
            }
            clock.asking += 1;
            if clock.asking == 1 {
                let since = clock.since.take();
                clock.spent += since.map_or(Duration::ZERO, |at| at.elapsed());
                self.lane.leave();
            }
        }
        let answer = wait();
        let mut clock = self.clock();
        clock.asking -= 1;
        if clock.asking == 0 && !clock.over {
            clock.since = Some(Instant::now());
            self.lane.take();
        }
        answer
    }
}

/// 要会话列表、要通知渠道的那几件怎么答（插件的名字、方法、参数）；不认得的方法是 None。
pub type Outside = Box<dyn Fn(&str, &str, Value) -> Option<Result<Value, RpcError>> + Send + Sync>;

/// 一个起着的插件问得到的。
pub struct Host {
    pub plugin: String,
    /// 随 Kuai 提供的：向用户提问时不写是哪个插件
    pub builtin: bool,
    pub owner: Owner,
    pub safe: Arc<Safe>,
    pub outside: Arc<OnceLock<Outside>>,
    /// 人填的密码、它存的密钥：不写进收发记录、日志、报错
    pub masks: Masks,
    /// 往它的日志里记
    pub trace: Trace,
    /// 提醒过的写错的（[`Self::review`]）
    told: Mutex<HashSet<String>>,
    /// 写进 `kuaid.log` 的有多勤（[`Self::jot`]）
    jots: Mutex<Jots>,
    /// 它开着的东西（`connect.state` 说的是哪一样）
    pub opens: super::open::Opens,
    /// 正在做的：记号 → 请求
    doing: Mutex<HashMap<String, Arc<Doing>>>,
    answering: AtomicU32,
}

/// 记号：丢掉就作废。
pub struct Token<'a> {
    host: &'a Host,
    pub text: String,
}

impl Drop for Token<'_> {
    fn drop(&mut self) {
        self.host.table().remove(&self.text);
    }
}

/// `kuaid.log` 里一个插件一分钟最多几行、一行最多多少字节：全的在它自己的日志（[`Trace`]）里。
const JOTS: usize = 20;
const JOT: usize = 2 << 10;

/// 这一分钟写了几行、略过了几行。
#[derive(Default)]
struct Jots {
    since: Option<Instant>,
    lines: usize,
    skipped: usize,
}

impl Jots {
    /// 现在能不能再写一行；能写的回前面略过了几行。
    fn pass(&mut self, now: Instant) -> Option<usize> {
        let minute = Duration::from_secs(60);
        if (self.since).is_none_or(|since| now.duration_since(since) >= minute) {
            let skipped = self.skipped;
            *self = Jots {
                since: Some(now),
                lines: 1,
                skipped: 0,
            };
            return Some(skipped);
        }
        if self.lines < JOTS {
            self.lines += 1;
            return Some(0);
        }
        self.skipped += 1;
        None
    }
}

/// 去掉控制字符，最多 `most` 个字。`lines`：换行留着。
pub(super) fn plain(text: &str, most: usize, lines: bool) -> String {
    let text = text.replace("\r\n", "\n");
    (text.trim().chars())
        .filter(|c| !c.is_control() || (lines && *c == '\n'))
        .take(most)
        .collect()
}

/// 插件写的 `value` 哪里写错了：`answer` 是它对 `method` 的回答，不是的是它发来的参数。
fn wrong(method: &str, answer: bool, value: &Value) -> Option<String> {
    let known = match answer {
        true => shape::from_kuaid(method).map(|one| one.answer),
        false => shape::from_plugin(method).map(|one| Some(one.params)),
    };
    let wrong = match known {
        Some(shape) => shape?.wrong(value)?,
        None => tr("无法识别的方法").to_string(),
    };
    Some(match answer {
        true => tf!("{method} 的回答：{wrong}", method, wrong),
        false => format!("{method}{}{wrong}", tr("：")),
    })
}

/// 插件自己起的编号合不合规矩。
pub(super) fn named(id: &str) -> Result<(), RpcError> {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.".contains(&b);
    match !id.is_empty() && id.len() <= 100 && id.bytes().all(plain) {
        true => Ok(()),
        false => {
            let text = "id 只能是字母、数字和 -、_、.，最多 100 个";
            Err(RpcError::new(RpcError::INVALID_PARAMS, text))
        }
    }
}

impl Host {
    pub fn new(
        plugin: &str,
        owner: Owner,
        safe: Arc<Safe>,
        outside: Arc<OnceLock<Outside>>,
    ) -> Host {
        let masks = Masks::default();
        Host {
            plugin: plugin.to_string(),
            builtin: false,
            owner,
            safe,
            outside,
            trace: Trace::new(Arc::default(), masks.clone(), false),
            masks,
            told: Mutex::default(),
            jots: Mutex::default(),
            opens: Default::default(),
            doing: Mutex::default(),
            answering: AtomicU32::new(0),
        }
    }

    /// 它写的一行（标准错误、`host.log`）记进 `kuaid.log`。一直写的只记开头几行，免得把盘写满。
    pub fn jot(&self, text: &str) {
        let passed = (self.jots.lock().unwrap_or_else(|e| e.into_inner())).pass(Instant::now());
        let Some(skipped) = passed else {
            return;
        };
        let name = &self.plugin;
        if skipped > 0 {
            crate::daemon::log(&format!("[{name}] ({skipped} more lines in plugin log)"));
        }
        let text = fr_core::printable::line(&crate::models::strip_ansi(text));
        let kept = &text[..text.floor_char_boundary(JOT)];
        let more = if kept.len() < text.len() { "…" } else { "" };
        crate::daemon::log(&format!("[{name}] {kept}{more}"));
    }

    fn table(&self) -> MutexGuard<'_, HashMap<String, Arc<Doing>>> {
        self.doing.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 给一个请求发记号。
    pub fn token(&self, doing: &Arc<Doing>) -> Token<'_> {
        let text = fr_core::askpass::random_token();
        self.table().insert(text.clone(), doing.clone());
        Token { host: self, text }
    }

    /// 插件报的错：里面的密码遮掉。它要写进日志、发到各端。
    pub fn clean(&self, mut error: RpcError) -> RpcError {
        error.message = self.masks.text(&error.message);
        if let Some(english) = error.data.get_mut("en")
            && let Some(text) = english.as_str()
        {
            *english = self.masks.text(text).into();
        }
        error
    }

    /// 以后记到 `journal` 里。
    pub fn log_to(&mut self, journal: Arc<Journal>, dev: bool) {
        self.trace = Trace::new(journal, self.masks.clone(), dev);
    }

    /// 开发模式：插件写的 `value`（`answer` 是它对 `method` 的回答，不是的是它发来的参数）写错了的，在日志里
    /// 提醒一句。一样的只说一次。
    pub fn review(&self, method: &str, answer: bool, value: &Value) {
        if !self.trace.dev {
            return;
        }
        let Some(line) = wrong(method, answer, value) else {
            return;
        };
        let mut told = self.told.lock().unwrap_or_else(|e| e.into_inner());
        if !told.contains(&line) {
            (self.trace).note(|| wrong(method, answer, value).unwrap_or_default());
            told.insert(line);
        }
    }

    /// 答插件问的一件：另起线程，`answer` 把结果发回去。
    pub fn answer(
        self: &Arc<Self>,
        method: String,
        params: Value,
        answer: impl FnOnce(Result<Value, RpcError>) + Send + 'static,
    ) {
        if self.answering.fetch_add(1, Ordering::Relaxed) >= MOST {
            self.answering.fetch_sub(1, Ordering::Relaxed);
            return answer(Err(
                RpcError::new(RpcError::BUSY, "同时问得太多").en("Too many questions at once")
            ));
        }
        let host = self.clone();
        std::thread::spawn(move || {
            let result = host.result(&method, params);
            host.answering.fetch_sub(1, Ordering::Relaxed);
            answer(result);
        });
    }

    fn result(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        match method {
            "host.ask" => rpc::result(HostAnswer {
                values: self.ask(rpc::params(params)?)?,
            }),
            "host.keep.get" | "host.keep.set" | "host.keep.delete" => self.keep(method, params),
            _ => (self.outside.get())
                .and_then(|outside| outside(&self.plugin, method, params))
                .unwrap_or_else(|| Err(RpcError::no_method(method))),
        }
    }

    /// `host.ask`。
    fn ask(&self, ask: HostAsk) -> Result<form::Values, RpcError> {
        let invalid = |text: String| RpcError::new(RpcError::INVALID_PARAMS, text);
        let title = plain(&ask.title, TITLE, false);
        if title.is_empty() {
            return Err(invalid("没写 title".into()));
        }
        if ask.fields.len() > FIELDS {
            return Err(invalid(format!("最多 {FIELDS} 个字段")));
        }
        form::check_fields(&ask.fields).map_err(invalid)?;
        // 中途问的字段不属于哪一样东西，没处问选项
        if let Some(field) = ask.fields.iter().find(|field| field.source) {
            return Err(invalid(format!(
                "host.ask 的字段不能写 source：{}",
                field.id
            )));
        }
        // 先填上的：密码类的不给各端看，也就不收
        let mut shown = ask.fields.clone();
        shown
            .retain(|field| field.kind != form::Kind::Secret && ask.values.contains_key(&field.id));
        let values = form::given(&shown, &ask.values);
        shown.retain(|field| values.contains_key(&field.id));
        form::check(&shown, &values).map_err(invalid)?;
        let doing = (self.table().get(&ask.ask).cloned()).ok_or_else(RpcError::cancelled)?;
        let caller = doing.caller.as_ref().ok_or_else(RpcError::cancelled)?;
        let form = AskForm {
            values,
            plugin: match self.builtin {
                true => String::new(),
                false => self.plugin.clone(),
            },
            title,
            text: plain(&ask.text, TEXT, true),
            errors: (ask.errors.iter())
                .filter(|(id, _)| ask.fields.iter().any(|field| field.id == **id))
                .map(|(id, text)| (id.clone(), plain(text, TITLE, false)))
                .collect(),
            fields: ask.fields.clone(),
            confirm: plain(&ask.confirm, BUTTON, false),
        };
        let answer = (doing.asking(|| caller.person.ask(form))).ok_or_else(RpcError::cancelled)?;
        let values: form::Values = serde_json::from_str(&answer).map_err(RpcError::bad_params)?;
        let values = form::declared(&ask.fields, &values);
        form::check(&ask.fields, &values).map_err(RpcError::other)?;
        // 问的是现在要用的，不收引用：取它又要问插件
        if form::refs(&ask.fields, &values).next().is_some() {
            let err = RpcError::bad_params("不能填引用");
            return Err(err.en("Invalid parameters: a reference is not allowed here"));
        }
        for field in ask
            .fields
            .iter()
            .filter(|one| one.kind == form::Kind::Secret)
        {
            if let Some(secret) = values.get(&field.id).and_then(Value::as_str) {
                self.masks.add(secret);
            }
        }
        Ok(form::filled(&ask.fields, &values))
    }

    /// `host.progress`：报给发起的那一端。
    pub fn progress(&self, progress: HostProgress) {
        let Some(doing) = self.table().get(&progress.ask).cloned() else {
            return;
        };
        doing.moved();
        let Some(caller) = &doing.caller else {
            return;
        };
        {
            let mut told = doing.told.lock().unwrap_or_else(|e| e.into_inner());
            let last = progress.total > 0 && progress.done >= progress.total;
            if !last && told.is_some_and(|at| at.elapsed() < GAP) {
                return;
            }
            *told = Some(Instant::now());
        }
        caller.person.progress(&Progress {
            plugin: self.plugin.clone(),
            text: plain(&progress.text, TITLE, false),
            done: progress.done,
            total: progress.total,
        });
    }

    /// `host.keep.*`。
    fn keep(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let ask: HostKeep = rpc::params(params)?;
        named(&ask.id)?;
        let id = format!("keep/{}", ask.id);
        let failed = |err: anyhow::Error| RpcError::other(format!("{err:#}"));
        match method {
            "host.keep.get" => {
                let value = self.safe.get(&self.owner, &id).map_err(failed)?;
                if let Some(value) = &value {
                    self.masks.add(value);
                }
                rpc::result(HostKept { value })
            }
            "host.keep.set" => {
                if ask.value.len() > KEEP {
                    return Err(RpcError::new(RpcError::TOO_BIG, "太长，最多 64 KB")
                        .en("Too long, 64 KB at most"));
                }
                self.masks.add(&ask.value);
                self.safe
                    .set(&self.owner, &id, &ask.value)
                    .map_err(failed)?;
                Ok(json!({}))
            }
            _ => {
                self.safe.set(&self.owner, &id, "").map_err(failed)?;
                Ok(json!({}))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::offers::Client;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;

    /// 照给的答；进度记下来。
    struct Told {
        answers: Mutex<mpsc::Receiver<Option<String>>>,
        asked: Mutex<Vec<AskForm>>,
        progress: Mutex<Vec<Progress>>,
    }

    impl super::super::caller::Person for Told {
        fn ask(&self, form: AskForm) -> Option<String> {
            self.asked.lock().unwrap().push(form);
            self.answers.lock().unwrap().recv().ok().flatten()
        }

        fn progress(&self, progress: &Progress) {
            self.progress.lock().unwrap().push(progress.clone());
        }
    }

    fn person() -> (Arc<Told>, Caller, mpsc::Sender<Option<String>>) {
        let (tx, rx) = mpsc::channel();
        let told = Arc::new(Told {
            answers: Mutex::new(rx),
            asked: Mutex::default(),
            progress: Mutex::default(),
        });
        let caller = Caller {
            client: Some(Client::Desktop),
            person: told.clone(),
            stopped: Arc::new(AtomicBool::new(false)),
        };
        (told, caller, tx)
    }

    #[test]
    fn 一直写的_一分钟只记开头几行_略过的下次补一句() {
        let mut jots = Jots::default();
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let passed = (0..100).filter(|one| jots.pass(at(one / 10)).is_some());
        assert_eq!(passed.count(), JOTS);
        assert_eq!(jots.pass(at(61)), Some(100 - JOTS));
        assert_eq!(jots.pass(at(62)), Some(0));
        // 停了很久再写的，前面没有略过的
        assert_eq!(jots.pass(at(500)), Some(0));
    }

    fn host(plugin: &str) -> Host {
        Host::new(
            plugin,
            Owner::new(plugin, ""),
            Arc::default(),
            Arc::default(),
        )
    }

    fn ask(token: &str) -> Value {
        json!({
            "ask": token, "title": "登录\u{7} 跳板机", "text": "第一行\n第二行\u{1b}",
            "fields": [{ "id": "code", "label": "验证码", "kind": "text", "required": true }],
            "errors": { "code": "不对", "other": "没有这一格" },
        })
    }

    #[test]
    fn 问人_写明是哪个插件_填的带回去_取消了没人在场的都是取消() {
        let host = host("jump");
        let (told, caller, answers) = person();
        let lane = Lane::new(1);
        lane.enter(|| false).unwrap();
        let doing = Doing::new(
            lane.clone(),
            Limit::Total(Duration::from_secs(60)),
            Some(caller),
        );
        let token = host.token(&doing);
        answers
            .send(Some(r#"{"code":"123","x":1}"#.into()))
            .unwrap();
        let values = host.result("host.ask", ask(&token.text)).unwrap();
        assert_eq!(values, json!({ "values": { "code": "123" } }));
        let asked = told.asked.lock().unwrap().remove(0);
        assert_eq!(
            (
                asked.plugin.as_str(),
                asked.title.as_str(),
                asked.text.as_str()
            ),
            ("jump", "登录 跳板机", "第一行\n第二行")
        );
        assert_eq!(asked.errors.len(), 1);
        // 先填上的：密码、没有的那几格不带，种类对不上的不问
        let mut filled = ask(&token.text);
        filled["fields"] = json!([
            { "id": "code", "required": true }, { "id": "key", "kind": "secret" },
            { "id": "note" }, { "id": "size", "kind": "number" },
        ]);
        filled["values"] = json!({ "code": "", "key": "旧的", "note": "改过的", "x": 1 });
        answers.send(Some(r#"{"code":"1"}"#.into())).unwrap();
        host.result("host.ask", filled.clone()).unwrap();
        let asked = told.asked.lock().unwrap().remove(0);
        assert_eq!(json!(asked.values), json!({ "note": "改过的" }));
        filled["values"]["size"] = json!("大");
        let err = host.result("host.ask", filled).unwrap_err();
        assert!(err.is(RpcError::INVALID_PARAMS), "{}", err.message);
        // 取消
        answers.send(None).unwrap();
        let cancelled = |params| {
            host.result("host.ask", params)
                .unwrap_err()
                .is(RpcError::CANCELLED)
        };
        assert!(cancelled(ask(&token.text)));
        // 没有记号（没人在场）、别的插件的记号、做完了的
        assert!(cancelled(ask("")));
        let other = super::tests::host("other");
        assert!((other.result("host.ask", ask(&token.text)).unwrap_err()).is(RpcError::CANCELLED));
        let text = token.text.clone();
        drop(token);
        doing.done();
        assert!(cancelled(ask(&text)));
        assert_eq!(lane.seats().free, 1);
    }

    #[test]
    fn 等人的时候_停表_让出道_答完接着走() {
        let host = Arc::new(host("jump"));
        let (_told, caller, answers) = person();
        let lane = Lane::new(1);
        lane.enter(|| false).unwrap();
        let limit = Limit::Total(Duration::from_millis(400));
        let doing = Doing::new(lane.clone(), limit, Some(caller));
        let token = host.token(&doing);
        let asking = {
            let (host, params) = (host.clone(), ask(&token.text));
            std::thread::spawn(move || host.result("host.ask", params))
        };
        // 让出来了：别的请求进得去
        lane.enter(|| false).unwrap();
        std::thread::sleep(Duration::from_millis(600));
        assert!(doing.left().is_ok());
        answers.send(Some(r#"{"code":"1"}"#.into())).unwrap();
        asking.join().unwrap().unwrap();
        assert!(doing.left().is_ok());
        assert_eq!(lane.seats().free, -1);
        std::thread::sleep(Duration::from_millis(500));
        assert!(doing.left().unwrap_err().is(RpcError::TIMEOUT));
        doing.done();
        lane.leave();
        assert_eq!(lane.seats().free, 1);
    }

    #[test]
    fn 不等了的占着位置_插件答了就让_一直不答的到时候也让() {
        let lane = Lane::new(1);
        let start = || {
            lane.enter(|| false).unwrap();
            Doing::new(lane.clone(), Limit::Total(Duration::from_secs(60)), None)
        };
        let since = Instant::now();
        let kept = start().late();
        assert!(lane.enter(|| true).unwrap_err().is(RpcError::CANCELLED));
        // 答了
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(100));
                drop(kept);
            });
            start().done();
        });
        assert!(since.elapsed() < LATE);
        // 不答的
        let since = Instant::now();
        let kept = start().late();
        lane.enter(|| false).unwrap();
        assert!(since.elapsed() >= LATE);
        // 到时候让过了，迟到的回答不再让一次
        drop(kept);
        assert_eq!(lane.seats().free, 0);
        // 做完了的、正在等人的没有位置可占
        lane.leave();
        let doing = start();
        doing.done();
        drop(doing.late());
        assert_eq!(lane.seats().free, 1);
    }

    #[test]
    fn 有动静的接着等_不等了的马上停_进度报给发起的那一端() {
        let host = host("get");
        let (told, caller, _answers) = person();
        let stopped = caller.stopped.clone();
        let lane = Lane::new(1);
        lane.enter(|| false).unwrap();
        let limit = Limit::Still(Duration::from_millis(300));
        let doing = Doing::new(lane.clone(), limit, Some(caller));
        let token = host.token(&doing);
        for done in 1..=3 {
            std::thread::sleep(Duration::from_millis(200));
            host.progress(HostProgress {
                ask: token.text.clone(),
                done,
                total: 3,
                ..HostProgress::default()
            });
            assert!(doing.left().is_ok());
        }
        assert_eq!(told.progress.lock().unwrap().len(), 3);
        assert!(lane.enter(|| true).unwrap_err().is(RpcError::CANCELLED));
        stopped.store(true, Ordering::Relaxed);
        assert!(doing.left().unwrap_err().is(RpcError::CANCELLED));
    }

    #[test]
    fn 自己存的密钥_各存各的() {
        let safe: Arc<Safe> = Arc::default();
        let host =
            |plugin: &str| Host::new(plugin, Owner::new(plugin, ""), safe.clone(), Arc::default());
        let (one, two) = (host("one"), host("two"));
        let get = |host: &Host| {
            host.result("host.keep.get", json!({ "id": "token" }))
                .unwrap()
        };
        assert_eq!(get(&one), json!({ "value": null }));
        let set = json!({ "id": "token", "value": "s3" });
        one.result("host.keep.set", set).unwrap();
        assert_eq!(get(&one), json!({ "value": "s3" }));
        assert_eq!(get(&two), json!({ "value": null }));
        one.result("host.keep.delete", json!({ "id": "token" }))
            .unwrap();
        assert_eq!(get(&one), json!({ "value": null }));
        let bad = one.result("host.keep.get", json!({ "id": "a/b" }));
        assert!(bad.unwrap_err().is(RpcError::INVALID_PARAMS));
    }
}
