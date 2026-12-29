//! 发给一个客户端的消息队列。
//!
//! 每个客户端一个写线程，别的线程只往队列里放，不直接写连接：客户端那头网络卡住时，
//! 终端的输出不能跟着卡住（不然里面的程序会停在写屏幕上）。几种放法：
//!
//! - [`Outbox::send`]：队列里积得多了就等。git 的输出用它，客户端收得慢 git 就慢下来。
//! - [`Outbox::try_send`]：积得太多就不放、返回 false。终端的输出用它，由调用方决定怎么办
//!   （先停发，积着的发掉了再接着，见 [`Outbox::queued`]）。
//! - [`Outbox::push_latest`]：只要最新一份的（仓库有变化、传文件的进度），同一个请求只留还没
//!   发出去的最新一份。
//! - [`Outbox::push_change`]：订阅推的改动（见 `events`），上一条还没发出去就换成整份。
//! - [`Outbox::push`]：不等也不丢，只有一个很高的总量上限，过了就当对方不收了，断开。
//!
//! 一条链路上可以有几个队列（[`Wire`]）：链路自己的连接一个，在它上面开的虚拟连接各一个。
//!
//! 虚拟连接那头的 kuaid 只是转给它的前端：写出去了不等于前端收到了，不管的话前端收得慢时旧输出全积在它
//! 那里。它把前端收下的字节数报回来（[`Outbox::acked`]，方法 `scope.ack`），终端的输出把没报的都算还积着。

use crate::sync::{CondvarExt as _, LockExt as _};
use std::collections::VecDeque;
use std::io::Write;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use fr_core::protocol::{self, Response, Scope};

/// 队列里积了这么多字节，[`Outbox::send`] 就等写线程发掉一些
const HIGH_WATER: usize = 4 << 20;
/// 终端的输出（[`Outbox::try_send`]）最多积大约这么久能发完的量：慢线路上积多了，程序刷屏时
/// 按 Ctrl+C，屏幕还要把积着的旧输出放完才停（300 KB/s 的线路原来要放 27 秒）。速度由写线程量
/// （见 [`Queue::rate`]），积多少在 [`TERM_MIN`] 和 [`TERM_MAX`] 之间
const TERM_SECONDS: f64 = 1.0;
/// 终端的输出至少能积这么多：太少的话慢线路上刷一屏就停发、重画
const TERM_MIN: usize = 256 << 10;
/// 还没量出对方收得多快时，终端的输出最多积这么多
const TERM_START: usize = 512 << 10;
/// 终端的输出最多积这么多（快的线路上）
const TERM_MAX: usize = 8 << 20;
/// 写线程一直有活干时，每隔这么久按写出去的量算一次速度；没积压就不算（那时量的是程序的速度）
const RATE_WINDOW: Duration = Duration::from_millis(200);
/// 队列里积了这么多字节还要 [`Outbox::push`]：对方很久没收了，断开（重连以后拿最新的）。比一次
/// 连上时还原很多个终端屏幕的量大得多
const PUSH_LIMIT: usize = if cfg!(test) { 16 << 20 } else { 128 << 20 };
/// 转给前端的一头攒够这么多字节才报一次（`scope.ack`）；没报的比这少就当都收下了
pub const ACK_EVERY: usize = 32 << 10;

/// 队列里一条消息的键：请求编号，和这个请求里的哪一路（订阅的各个主题各算一路）。
pub type Key = (u64, u8);

/// 一条链路写的那一头。链路自己的连接和它上面的虚拟连接（`scope.open`）共用，各有各的队列和写
/// 线程：一条消息一次写完，不和别的队列的搅在一起；一个队列积压、被关掉，不影响别的。
#[derive(Clone)]
pub struct Wire(Arc<Mutex<Option<Box<dyn Write + Send>>>>);

impl Wire {
    pub fn new(writer: impl Write + Send + 'static) -> Wire {
        Wire(Arc::new(Mutex::new(Some(Box::new(writer)))))
    }

    /// 这条链路上归 `scope` 的队列：开一个写线程，把队列里的消息依次写出去。写失败（对方断开）就关掉。
    pub fn outbox(&self, scope: Scope) -> Outbox {
        let inner = Arc::new(Inner {
            scope,
            queue: Mutex::default(),
            more: Condvar::new(),
            room: Condvar::new(),
            written: OnceLock::new(),
        });
        let (for_thread, wire) = (inner.clone(), self.clone());
        let spawned = std::thread::Builder::new()
            .name("kuaid-out".into())
            .spawn(move || write_loop(&for_thread, &wire));
        if spawned.is_err() {
            inner.queue.locked().closed = true;
        }
        Outbox(inner)
    }

    /// 写一条消息，不经队列（只用来回不大的、没有队列可放的）。
    pub fn write_now(&self, scope: Scope, response: &Response) {
        let mut frame = Vec::new();
        let _ = protocol::write_scoped(&mut frame, scope, response, &[]);
        let _ = self.write(&frame, true);
    }

    /// 写失败以后不再写：对方已经断开，半条消息后面接别的没法读。
    fn write(&self, frame: &[u8], flush: bool) -> std::io::Result<()> {
        let mut slot = self.0.locked();
        let Some(writer) = slot.as_mut() else {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        };
        let written = writer.write_all(frame).and_then(|()| match flush {
            true => writer.flush(),
            false => Ok(()),
        });
        if written.is_err() {
            *slot = None;
        }
        written
    }
}

#[derive(Clone)]
pub struct Outbox(Arc<Inner>);

struct Inner {
    /// 发出去的消息归哪个 `scope`
    scope: Scope,
    queue: Mutex<Queue>,
    /// 有新消息，或者关了：叫醒写线程
    more: Condvar,
    /// 发掉了一些，或者关了：叫醒在等空位的
    room: Condvar,
    /// 每写出去一条带负载的就告诉它负载多大（见 [`Outbox::on_written`]）
    written: OnceLock<Box<dyn Fn(usize) + Send + Sync>>,
}

struct Frame {
    /// 只留一条没发的（见 [`Outbox::push_latest`]、[`Outbox::push_change`]）
    key: Option<Key>,
    bytes: Vec<u8>,
    /// 里面负载有多大
    payload: usize,
}

#[derive(Default)]
struct Queue {
    /// 要发的消息
    frames: VecDeque<Frame>,
    bytes: usize,
    closed: bool,
    /// 对方收得多快（字节每秒），还没量出来是 0。写线程积着活干的时候量，见 [`RATE_WINDOW`]
    rate: f64,
    /// 正在量的这一段：从什么时候起一直有活干、这期间写出去多少
    busy: Option<(Instant, usize)>,
    /// 对方是转给前端的：写给它、它的前端还没收下的负载（[`Outbox::acked`]）
    on_way: Option<usize>,
}

impl Queue {
    /// 还没到对方（前端）手里的。
    fn load(&self) -> usize {
        self.bytes + self.on_way.unwrap_or_default()
    }

    /// 终端的输出最多积多少，见 [`TERM_SECONDS`]。
    fn term_limit(&self) -> usize {
        if self.rate <= 0.0 {
            return TERM_START;
        }
        ((self.rate * TERM_SECONDS) as usize).clamp(TERM_MIN, TERM_MAX)
    }

    /// 写出去 `size` 字节（从 `started` 开始写的），记进速度；`backlog`：后面还有等着写的。
    fn wrote(&mut self, size: usize, started: Instant, backlog: bool) {
        let now = Instant::now();
        let (since, bytes) = self.busy.get_or_insert((started, 0));
        *bytes += size;
        let (since, bytes) = (*since, *bytes);
        let elapsed = now.duration_since(since);
        if elapsed >= RATE_WINDOW {
            let sample = bytes as f64 / elapsed.as_secs_f64();
            self.rate = match self.rate > 0.0 {
                true => (self.rate + sample) / 2.0,
                false => sample,
            };
            self.busy = backlog.then_some((now, 0));
        } else if !backlog {
            // 一下子就写完了：对方收得比程序出得快，量不出来
            self.busy = None;
        }
    }
}

/// 结果太大、对方读不了（[`protocol::fits`]）时换成的报错。整个发出去的话对方当坏消息断开连接，
/// 同一连接上别的请求、终端都跟着断（大仓库的提交文件清单、整份补丁）。
fn oversize(id: u64, size: usize) -> Response {
    let text = fr_core::tf!("结果过大（{size} 字节），无法传输。", size);
    Response {
        id,
        error: Some(protocol::ApiError::new(protocol::ErrorCode::Failed, text)),
        ..Default::default()
    }
}

impl Outbox {
    /// 只有一个队列的链路（见 [`Wire::outbox`]）。
    #[cfg(test)]
    pub fn new(writer: impl Write + Send + 'static) -> Outbox {
        Wire::new(writer).outbox(protocol::ROOT)
    }

    fn encode(&self, message: &impl serde::Serialize, payload: &[u8]) -> Frame {
        let mut bytes = Vec::with_capacity(payload.len() + 96);
        // 往内存里写不会失败
        let _ = protocol::write_scoped(&mut bytes, self.0.scope, message, payload);
        Frame {
            key: None,
            bytes,
            payload: payload.len(),
        }
    }

    /// 对方是转给前端的，会把前端收下的报回来：从这时起没报的都算还积着。
    pub fn expect_acks(&self) {
        self.0.queue.locked().on_way.get_or_insert(0);
    }

    /// 对方的前端又收下了 `size` 字节的负载。
    pub fn acked(&self, size: usize) {
        let mut queue = self.0.queue.locked();
        let Some(left) = queue.on_way.map(|on_way| on_way.saturating_sub(size)) else {
            return;
        };
        queue.on_way = Some(left);
        queue.wrote(size, Instant::now(), left >= ACK_EVERY);
    }

    /// 每写出去一条带负载的，在写线程里调 `written`（负载多大）。只设头一次。
    pub fn on_written(&self, written: impl Fn(usize) + Send + Sync + 'static) {
        let _ = self.0.written.set(Box::new(written));
    }

    /// 放一条消息；队列里积得多了先等。已经关了就丢掉。超过对方读的上限的换成这个请求的报错
    /// （见 [`oversize`]）。
    pub fn send(&self, response: &Response, payload: &[u8]) {
        let mut frame = self.encode(response, payload);
        // 那一行 JSON（带换行）后面是附带的字节
        let line = frame.bytes.len() - payload.len() - 1;
        if !protocol::fits(line, payload.len()) {
            frame = self.encode(&oversize(response.id, line.max(payload.len())), &[]);
        }
        let mut queue = self.0.queue.locked();
        // 只等自己这里写出去：隔着一台转的，读线程也在这里等的话就读不到它报回来的（`scope.ack`）
        while queue.bytes > HIGH_WATER && !queue.closed {
            queue = self.0.room.wait_locked(queue);
        }
        self.enqueue(queue, frame);
    }

    /// 放一条消息，不等；队列里积得太多时不放，返回 false。已经关了也返回 false。
    pub fn try_send(&self, response: &Response, payload: &[u8]) -> bool {
        let queue = self.0.queue.locked();
        if queue.closed || queue.load() > queue.term_limit() {
            return false;
        }
        self.enqueue(queue, self.encode(response, payload));
        true
    }

    /// [`Self::try_send`] 放不进去以后，积着的少到这么多再接着发（停发线的四分之一）。
    pub fn resume_at(&self) -> usize {
        self.0.queue.locked().term_limit() / 4
    }

    /// 放一条消息，不等。只用来发不能丢的、不大的消息（流的开头和结尾、还原屏幕）。积到
    /// [`PUSH_LIMIT`] 还没发出去就断开：原来不看积了多少，对方一直不收时只增不减。
    pub fn push(&self, response: &Response, payload: &[u8]) {
        let queue = self.0.queue.locked();
        self.enqueue_capped(queue, self.encode(response, payload));
    }

    /// 放一条不是 [`Response`] 的消息，同 [`Self::push`]（1.x 的 Kuai 读得懂的，过渡用，见 `conn` 的
    /// `legacy`）。
    pub fn push_raw(&self, message: &serde_json::Value) {
        let queue = self.0.queue.locked();
        self.enqueue_capped(queue, self.encode(message, &[]));
    }

    /// 别处来的一条消息（不带 `scope` 的一行 JSON、负载），不解析，原样放进队列，同 [`Self::push`]。
    /// 返回 false：已经关了，或者积得太多、这就关掉。
    pub fn forward(&self, line: &str, payload: &[u8]) -> bool {
        let mut bytes = Vec::with_capacity(line.len() + payload.len() + 32);
        // 往内存里写不会失败
        let _ = protocol::write_frame(&mut bytes, self.0.scope, line, payload);
        let frame = Frame {
            key: None,
            bytes,
            payload: payload.len(),
        };
        let queue = self.0.queue.locked();
        if queue.closed {
            return false;
        }
        if queue.bytes > PUSH_LIMIT {
            drop(queue);
            crate::daemon::log(
                "Disconnecting client after prolonged inactivity on the receive side",
            );
            close(&self.0);
            return false;
        }
        self.enqueue(queue, frame);
        true
    }

    /// 只要最新一份的（`id` 是请求编号）：队列里还有这个请求没发出去的那条就换成这条，不再多排，
    /// 对方收得慢时不越积越多。
    pub fn push_latest(&self, id: u64, response: &Response, payload: &[u8]) {
        let mut frame = self.encode(response, payload);
        frame.key = Some((id, 0));
        let mut queue = self.0.queue.locked();
        match queue.frames.iter().position(|old| old.key == frame.key) {
            Some(at) => replace_at(&mut queue, at, frame),
            None => self.enqueue_capped(queue, frame),
        }
    }

    /// 订阅推的一次改动：同一个键还有没发出去的，那条换成 `snapshot()`（现在的整份，两次改动都在
    /// 里面），这次的不再排；不然排进这条。对方收得慢时不越积越多，也不漏改动。
    pub fn push_change(&self, key: Key, change: &Response, snapshot: impl FnOnce() -> Response) {
        let mut queue = self.0.queue.locked();
        let keyed = |response: &Response| Frame {
            key: Some(key),
            ..self.encode(response, &[])
        };
        match queue.frames.iter().position(|old| old.key == Some(key)) {
            Some(at) => replace_at(&mut queue, at, keyed(&snapshot())),
            None => self.enqueue_capped(queue, keyed(change)),
        }
    }

    fn enqueue_capped(&self, queue: std::sync::MutexGuard<'_, Queue>, frame: Frame) {
        if queue.bytes > PUSH_LIMIT && !queue.closed {
            drop(queue);
            crate::daemon::log(
                "Disconnecting client after prolonged inactivity on the receive side",
            );
            close(&self.0);
            return;
        }
        self.enqueue(queue, frame);
    }

    fn enqueue(&self, mut queue: std::sync::MutexGuard<'_, Queue>, frame: Frame) {
        if queue.closed {
            return;
        }
        queue.bytes += frame.bytes.len();
        queue.frames.push_back(frame);
        drop(queue);
        self.0.more.notify_one();
    }

    /// 不再发了：队列里剩下的丢掉，写线程退出。
    pub fn close(&self) {
        close(&self.0);
    }

    /// 对方已经断开（或者自己关了）。
    pub fn is_closed(&self) -> bool {
        self.0.queue.locked().closed
    }

    /// 还有多少字节没到对方那里（隔着一台转的，没到前端那里）。
    pub fn queued(&self) -> usize {
        self.0.queue.locked().load()
    }

    /// 等队列里的都写出去（最多等 `timeout`）。退出前用。
    pub fn drain(&self, timeout: std::time::Duration) {
        let deadline = std::time::Instant::now() + timeout;
        let mut queue = self.0.queue.locked();
        while queue.bytes > 0 && !queue.closed {
            let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) else {
                return;
            };
            queue = self.0.room.wait_timeout_locked(queue, left).0;
        }
    }
}

/// 队列里第 `at` 条换成 `frame`（还没发出去的）。
fn replace_at(queue: &mut Queue, at: usize, frame: Frame) {
    queue.bytes += frame.bytes.len();
    let old = std::mem::replace(&mut queue.frames[at], frame);
    queue.bytes -= old.bytes.len();
}

fn close(inner: &Inner) {
    let mut queue = inner.queue.locked();
    queue.closed = true;
    queue.frames.clear();
    queue.bytes = 0;
    drop(queue);
    inner.more.notify_all();
    inner.room.notify_all();
}

fn write_loop(inner: &Inner, wire: &Wire) {
    loop {
        let batch = {
            let mut queue = inner.queue.locked();
            while queue.frames.is_empty() && !queue.closed {
                queue = inner.more.wait_locked(queue);
            }
            if queue.closed {
                return;
            }
            std::mem::take(&mut queue.frames)
        };
        let count = batch.len();
        for (at, frame) in batch.into_iter().enumerate() {
            let started = Instant::now();
            let last = at + 1 == count;
            if wire.write(&frame.bytes, last).is_err() {
                close(inner);
                return;
            }
            if let Some(written) = inner.written.get().filter(|_| frame.payload > 0) {
                written(frame.payload);
            }
            // 写完才算发掉：等空位的看的是「还没到对方手里的」有多少。一条条记，不等整批：
            // 慢线路上一批要写好几秒，速度、空位都要跟着动
            // 期间被关掉的话计数已经清零了
            let mut queue = inner.queue.locked();
            queue.bytes = queue.bytes.saturating_sub(frame.bytes.len());
            if let Some(on_way) = queue.on_way {
                // 速度量的是前端收得多快，照报回来的算
                if on_way < ACK_EVERY && queue.busy.is_none() && frame.payload > 0 {
                    queue.busy = Some((started, 0));
                }
                queue.on_way = Some(on_way + frame.payload);
            } else {
                let backlog = !last || !queue.frames.is_empty();
                queue.wrote(frame.bytes.len(), started, backlog);
            }
            drop(queue);
            inner.room.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Read};
    use std::time::Duration;

    fn chunk(id: u64, len: usize) -> (Response, Vec<u8>) {
        let response = Response {
            id,
            chunk: true,
            bytes: len as u64,
            ..Default::default()
        };
        (response, vec![b'x'; len])
    }

    /// 等写线程把队列里的拿走（之后卡在写上）：不等的话它可能连后面放的一起拿走。
    fn wait_taken(out: &Outbox) {
        while !out.0.queue.locked().frames.is_empty() {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// 对方读不了的大结果换成这个请求的报错，连接还能接着用。
    #[test]
    fn 结果过大换成报错_连接不断() {
        let (reader, writer) = std::io::pipe().unwrap();
        let out = Outbox::new(writer);
        let big = Response {
            id: 7,
            result: Some(serde_json::Value::String("x".repeat(64 << 20))),
            ..Default::default()
        };
        out.send(&big, &[]);
        let (after, payload) = chunk(8, 3);
        out.send(&after, &payload);
        let mut reader = BufReader::new(reader);
        let (got, _) = protocol::read_message::<_, Response>(&mut reader)
            .unwrap()
            .unwrap();
        assert_eq!(got.id, 7);
        assert!(got.result.is_none() && got.error.is_some(), "{got:?}");
        let (got, payload) = protocol::read_message::<_, Response>(&mut reader)
            .unwrap()
            .unwrap();
        assert_eq!((got.id, payload.len()), (8, 3));
        out.close();
    }

    #[test]
    fn 消息按放进去的顺序写出来() {
        let (reader, writer) = std::io::pipe().unwrap();
        let out = Outbox::new(writer);
        for id in 1..=3 {
            let (response, payload) = chunk(id, id as usize * 10);
            out.send(&response, &payload);
        }
        let mut reader = BufReader::new(reader);
        for id in 1..=3u64 {
            let (got, payload) = protocol::read_message::<_, Response>(&mut reader)
                .unwrap()
                .unwrap();
            assert_eq!(got.id, id);
            assert_eq!(payload.len(), id as usize * 10);
        }
        out.close();
        assert!(out.is_closed());
    }

    #[test]
    fn 对方不收时终端的输出不等_积多了就不放() {
        // 管道没人读：写线程卡在写上，队列越积越多
        let (reader, writer) = std::io::pipe().unwrap();
        let out = Outbox::new(writer);
        let (response, payload) = chunk(1, 64 << 10);
        let mut accepted = 0;
        while out.try_send(&response, &payload) {
            accepted += 1;
            assert!(accepted < 1024, "一直放得进去，没有上限");
        }
        // 还没量出对方多快：积到开头的上限就停
        assert!(accepted >= 4);
        assert!(out.queued() <= TERM_START + (128 << 10), "{}", out.queued());
        // 不能丢的照样放得进去
        out.push(&Response::default(), &[]);
        // 对方开始收：积着的发出去，又放得进了
        std::thread::spawn(move || {
            let mut sink = Vec::new();
            let _ = BufReader::new(reader).read_to_end(&mut sink);
        });
        out.drain(Duration::from_secs(10));
        assert!(out.try_send(&response, &payload));
        out.close();
    }

    #[test]
    fn 订阅推的整份只留最新的一份() {
        // 管道没人读：写线程拿走第一批以后卡在写上，后面的都积在队列里
        let (reader, writer) = std::io::pipe().unwrap();
        let out = Outbox::new(writer);
        let (big, payload) = chunk(9, 1 << 20);
        while out.try_send(&big, &payload) {}
        wait_taken(&out);
        let before = out.0.queue.locked().bytes;
        for round in 0..100u64 {
            let (snapshot, payload) = chunk(5, 1000 + round as usize);
            out.push_latest(5, &snapshot, &payload);
        }
        let queue = out.0.queue.locked();
        let snapshots: Vec<_> = (queue.frames.iter())
            .filter(|frame| frame.key == Some((5, 0)))
            .collect();
        assert_eq!(snapshots.len(), 1);
        // 写线程可能正拿着一份在写（还没算发掉），队列里只排着一份：一百份只多出一两份的量
        assert!(
            queue.bytes < before + 3 * 1200,
            "{} {}",
            queue.bytes,
            before
        );
        drop(queue);
        // 最后收到的是最新的那份
        let reading = std::thread::spawn(move || {
            let mut reader = BufReader::new(reader);
            let mut last = 0;
            while let Ok(Some((got, payload))) = protocol::read_message::<_, Response>(&mut reader)
            {
                if got.id == 5 {
                    last = payload.len();
                }
            }
            last
        });
        out.drain(Duration::from_secs(10));
        out.close();
        assert_eq!(reading.join().unwrap(), 1099);
    }

    #[test]
    fn 改动还没发出去又有改动_换成整份() {
        // 同上：写线程卡住，后面的都积着
        let (reader, writer) = std::io::pipe().unwrap();
        let out = Outbox::new(writer);
        let (big, payload) = chunk(9, 1 << 20);
        while out.try_send(&big, &payload) {}
        wait_taken(&out);
        let tagged = |n: u64| Response {
            id: 5,
            chunk: true,
            result: Some(serde_json::json!(n)),
            ..Default::default()
        };
        out.push_change((5, 1), &tagged(1), || unreachable!());
        out.push_change((5, 1), &tagged(2), || tagged(100));
        out.push_change((5, 1), &tagged(3), || tagged(101));
        // 别的路、只要最新一份的各排各的
        out.push_change((5, 2), &tagged(7), || unreachable!());
        out.push_latest(5, &tagged(8), &[]);
        let reading = std::thread::spawn(move || {
            let mut reader = BufReader::new(reader);
            let mut got = Vec::new();
            while let Ok(Some((response, _))) = protocol::read_message::<_, Response>(&mut reader) {
                if response.id == 5 {
                    got.push(response.result.and_then(|n| n.as_u64()).unwrap());
                }
            }
            got
        });
        out.drain(Duration::from_secs(10));
        out.close();
        assert_eq!(reading.join().unwrap(), [101, 7, 8]);
    }

    #[test]
    fn 对方断开后不再等() {
        let (reader, writer) = std::io::pipe().unwrap();
        let out = Outbox::new(writer);
        drop(reader);
        let (response, payload) = chunk(1, 1 << 20);
        // 写失败后关掉；之后的 send 不会卡在等空位上
        for _ in 0..32 {
            out.send(&response, &payload);
        }
        out.drain(Duration::from_secs(5));
        assert!(out.is_closed());
        assert!(!out.try_send(&response, &payload));
    }

    /// 按限定的速度收的对方（像一条慢线路）。
    struct Throttled {
        rate: f64,
    }

    impl Write for Throttled {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let len = buf.len().min(16 << 10);
            std::thread::sleep(Duration::from_secs_f64(len as f64 / self.rate));
            Ok(len)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// 程序一直刷屏、往里放 `secs` 秒，返回最后半秒里队列积到过多少。
    fn flood(out: &Outbox, secs: f64) -> usize {
        let (response, payload) = chunk(1, 32 << 10);
        let started = std::time::Instant::now();
        let mut most = 0;
        while started.elapsed().as_secs_f64() < secs {
            if !out.try_send(&response, &payload) {
                std::thread::sleep(Duration::from_millis(2));
            }
            if started.elapsed().as_secs_f64() > secs - 0.5 {
                most = most.max(out.queued());
            }
        }
        most
    }

    /// 隔着一台转的：写给它的一下子就写完了，积多少看它的前端收得多快。
    #[test]
    fn 隔着一台转的_看前端收下多少() {
        let far = Outbox::new(std::io::sink());
        far.expect_acks();
        let front = Outbox::new(Throttled { rate: 300e3 });
        let (acked, waiting) = (far.clone(), std::sync::atomic::AtomicUsize::new(0));
        front.on_written(move |size| {
            use std::sync::atomic::Ordering::SeqCst;
            if waiting.fetch_add(size, SeqCst) + size >= ACK_EVERY {
                acked.acked(waiting.swap(0, SeqCst));
            }
        });
        // 中间那台照单全收，转给前端
        let (response, payload) = chunk(1, 8 << 10);
        let line = serde_json::to_string(&response).unwrap();
        let (started, mut most, mut sent) = (Instant::now(), 0, 0);
        while started.elapsed().as_secs_f64() < 2.0 {
            if far.try_send(&response, &payload) {
                assert!(front.forward(&line, &payload));
                sent += payload.len();
            } else {
                std::thread::sleep(Duration::from_millis(2));
            }
            if started.elapsed().as_secs_f64() > 1.5 {
                most = most.max(front.queued());
            }
        }
        assert!(most < 450 << 10, "中间积了 {most} 字节");
        assert!(sent > 500 << 10, "只收到 {sent} 字节");
        // 前端收完了：剩下没报的不到一份，马上又能发
        wait_drained(&front);
        assert!(far.queued() < ACK_EVERY, "{}", far.queued());
        assert!(far.try_send(&response, &payload));
        // 停一阵再发：闲着的时间不算进速度
        let rate = far.0.queue.locked().rate;
        std::thread::sleep(Duration::from_millis(600));
        for _ in 0..8 {
            assert!(far.try_send(&response, &payload));
            assert!(front.forward(&line, &payload));
        }
        wait_drained(&front);
        let after = far.0.queue.locked().rate;
        assert!(after > rate / 2.0, "{rate} → {after}");
    }

    fn wait_drained(out: &Outbox) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while out.queued() > 0 {
            assert!(Instant::now() < deadline, "还有 {} 字节", out.queued());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn 终端的输出积多少看对方收得多快() {
        // 300 KB/s 的线路：积到大约一秒的量就停，不会积几 MB（按 Ctrl+C 以后要放半分钟）
        let slow = Outbox::new(Throttled { rate: 300e3 });
        let most = flood(&slow, 1.5);
        assert!(most < 400 << 10, "慢线路上积了 {most} 字节");
        assert!(most > 200 << 10, "慢线路上只积了 {most} 字节");
        assert!(slow.resume_at() < 100 << 10);
        slow.close();

        // 40 MB/s 的线路：积到上限（8 MB），刷屏时少停发、少重画。电脑忙的时候这条线路跑不到这么快，多试几次
        let fast = Outbox::new(Throttled { rate: 40e6 });
        let most = (0..5)
            .map(|_| flood(&fast, 1.5))
            .find(|most| *most > 4 << 20)
            .expect("快线路上一直积不到 4 MB");
        assert!(most <= TERM_MAX + (64 << 10));
        fast.close();
    }
}
