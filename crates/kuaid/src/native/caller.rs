//! 现在这个线程替谁做事：哪一端、还等不等、问得到他吗。`conn` 分派请求时设上（[`scoped`]），发给插件的
//! 请求照它填 `by`（见 [`super::running`]）。没人在场的（定时任务、后台刷新）不设。

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use fr_core::offers::Client;
use fr_core::protocol::AskForm;
use serde::Serialize;

/// 发起请求的那一头。
pub trait Person: Send + Sync {
    /// 在不在场：不在场的不给插件问人的记号。
    fn here(&self) -> bool {
        true
    }

    /// 要他填几样、确认一下：等他答（各字段的值写成的 JSON）。取消了、断开了、等太久是 None。
    fn ask(&self, form: AskForm) -> Option<String>;
    /// 做到哪了。
    fn progress(&self, progress: &Progress);
}

/// 插件报的做到哪了：当流的一块发给要进度的请求（参数里有 `"progress": true`）。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Progress {
    /// 哪个插件报的
    pub plugin: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    pub done: u64,
    /// 不知道一共多少的是 0
    pub total: u64,
}

#[derive(Clone)]
pub struct Caller {
    /// 认不出的客户端没有
    pub client: Option<Client>,
    pub person: Arc<dyn Person>,
    /// 不等了：取消了、断开了
    pub stopped: Arc<AtomicBool>,
}

/// 没人在场：不问，进度没人看。
struct Nobody;

impl Person for Nobody {
    fn here(&self) -> bool {
        false
    }

    fn ask(&self, _: AskForm) -> Option<String> {
        None
    }

    fn progress(&self, _: &Progress) {}
}

impl Caller {
    /// 没人在场，但能叫停（后台重连）。
    pub fn nobody(stopped: Arc<AtomicBool>) -> Caller {
        Caller {
            client: None,
            person: Arc::new(Nobody),
            stopped,
        }
    }

    /// 还是这一端发起的，但不问他。
    pub fn silent(self) -> Caller {
        Caller {
            person: Arc::new(Nobody),
            ..self
        }
    }

    pub fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Caller>> = const { RefCell::new(None) };
}

/// 这个线程现在替谁做事。
pub fn current() -> Option<Caller> {
    CURRENT.with_borrow(Clone::clone)
}

/// 到返回的这个值被丢掉为止，这个线程替 `caller` 做事。
pub fn scoped(caller: Option<Caller>) -> Scoped {
    Scoped(CURRENT.replace(caller))
}

pub struct Scoped(Option<Caller>);

impl Drop for Scoped {
    fn drop(&mut self) {
        CURRENT.set(self.0.take());
    }
}
