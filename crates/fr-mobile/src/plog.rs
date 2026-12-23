//! 看一个插件的日志（`plugin.log`）：和它收发的消息、它写到标准错误输出的，新的跟着来。一条只给前面一段，
//! 点「共 N KB」再要长的。断线、切到后台由界面放下，回来重新打开，头一块换掉原来的。

use std::sync::Arc;

use fr_channel::{Connection, Samples};
use fr_core::files::human_size;
use fr_core::plugins::{Log, LogAsk, LogKind, LogLine};
use fr_core::protocol::ApiError;
use fr_core::tf;
use futures::StreamExt as _;

use crate::app::{Core, CoreError};
use crate::ssh::runtime;

/// 点开以后一条最多画多少字节；复制的是全部
const WHOLE: usize = 32 * 1024;

/// 界面实现：在 Rust 的线程上调用。
#[uniffi::export(with_foreign)]
pub trait LogListener: Send + Sync {
    /// 来了几条；`first`：头一块，换掉原来的。
    fn lines(&self, fresh: Vec<LogRow>, first: bool);
    fn failed(&self, error: String);
}

/// 日志的一条。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct LogRow {
    pub seq: u64,
    /// 「15:04:05」
    pub at: String,
    /// 前面的记号
    pub mark: String,
    /// 是什么（「发给插件」）
    pub label: String,
    /// 记号的颜色：`sent`、`received`、`stderr`，`kuai` 不上色
    pub tone: String,
    pub text: String,
    /// 截断了的：「共 12 KB」
    pub more: String,
}

fn log_row(line: LogLine, zone: i32) -> LogRow {
    let seconds = (line.at / 1000) as i64 + i64::from(zone) * 60;
    let clock = seconds.rem_euclid(24 * 3600);
    LogRow {
        seq: line.seq,
        at: format!(
            "{:02}:{:02}:{:02}",
            clock / 3600,
            clock / 60 % 60,
            clock % 60
        ),
        mark: line.kind.mark().to_string(),
        label: line.kind.label().to_string(),
        tone: match line.kind {
            LogKind::Sent => "sent",
            LogKind::Received => "received",
            LogKind::Stderr => "stderr",
            LogKind::Kuai => "kuai",
        }
        .to_string(),
        more: match line.size {
            0 => String::new(),
            size => tf!("共 {size}", size = human_size(size)),
        },
        text: line.text,
    }
}

#[derive(uniffi::Object)]
pub struct LogHandle {
    conn: Arc<Connection>,
    name: String,
    pump: tokio::task::JoinHandle<()>,
}

/// 界面放下了：不跟了。
impl Drop for LogHandle {
    fn drop(&mut self) {
        self.pump.abort();
    }
}

async fn pump(mut log: Samples<Log>, zone: i32, listener: Arc<dyn LogListener>) {
    let mut first = true;
    while let Some(got) = log.next().await {
        match got {
            Ok(got) => {
                let fresh = got.lines.into_iter().map(|line| log_row(line, zone));
                listener.lines(fresh.collect(), std::mem::take(&mut first));
            }
            // 断线的由界面在重连以后再打开
            Err(err) if ApiError::code_of(&err).is_none() => return,
            Err(err) => listener.failed(ApiError::from_anyhow(&err).message),
        }
    }
}

#[uniffi::export]
impl LogHandle {
    /// 第 `seq` 条要长的；`all` 是全部（复制用的）。已经不在了的是空的。
    pub fn whole(&self, seq: u64, all: bool) -> Option<String> {
        let ask = LogAsk {
            name: self.name.clone(),
            cut: if all { usize::MAX } else { WHOLE },
            ..LogAsk::default()
        };
        let log = runtime().block_on(self.conn.plugin_log_now(&ask)).ok()?;
        let line = log.lines.into_iter().find(|line| line.seq == seq)?;
        Some(line.text)
    }
}

#[uniffi::export]
impl Core {
    /// 跟着看插件 `name` 的日志；丢弃就是不看了。`zone` 是比世界时早几分钟。
    pub fn open_plugin_log(
        &self,
        host: String,
        name: String,
        zone: i32,
        listener: Arc<dyn LogListener>,
    ) -> Result<Arc<LogHandle>, CoreError> {
        let conn = self.live(&host)?;
        let log = conn.plugin_log(&name, 0);
        let pump = runtime().spawn(pump(log, zone, listener));
        Ok(Arc::new(LogHandle { conn, name, pump }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 时间照手机的时区_截断了的写共多少() {
        let line = |at, size| LogLine {
            seq: 3,
            at,
            kind: LogKind::Received,
            text: "{}".into(),
            size,
        };
        // 世界时 16:00:05，东八区是第二天零点
        let row = log_row(line(57_605_000, 0), 480);
        assert_eq!((row.at.as_str(), row.more.as_str()), ("00:00:05", ""));
        assert_eq!((row.mark.as_str(), row.tone.as_str()), ("←", "received"));
        // 西边的往前一天
        assert_eq!(log_row(line(5_000, 0), -60).at, "23:00:05");
        assert_eq!(log_row(line(0, 9000), 0).more, "共 8.8 KB");
    }
}
