//! 接上已有终端时还原屏幕的输出（电脑版、手机版共用）。

use std::collections::VecDeque;
use std::time::Instant;

/// 接上已有的会话时，开头的输出是还原屏幕用的，分几段（见 `TermOpened::restore`）：一段收齐了才
/// 一起交给仿真器，中间的样子不画出来（远程的线路上整份要传一会儿，照着一块块画，看到的是从最早的
/// 记录一路滚下来）。
#[derive(Default)]
pub struct Restore {
    /// 还没收齐的各段多长，最前面的是正在收的
    parts: VecDeque<usize>,
    /// 正在收的那一段已经到了的
    buf: Vec<u8>,
    /// 什么时候接上的（日志里写每段收齐时过了多久）
    since: Option<Instant>,
}

impl Restore {
    /// 接上了：后面还原屏幕的输出分这几段（空的是新开的会话）。
    pub fn start(&mut self, parts: Vec<u64>) {
        self.parts = parts
            .into_iter()
            .map(|len| len as usize)
            .filter(|&len| len > 0)
            .collect();
        self.buf.clear();
        self.since = Some(Instant::now());
        if !self.parts.is_empty() {
            // 只在 FR_LOG=1 时打出来：慢线路上量还原要多久用
            log::info!(
                "Attaching to terminal, restore chunks in bytes: {:?}",
                self.parts
            );
        }
    }

    /// 收到一块输出：凑齐了的段和还原以后的实时输出按顺序交给 `feed`。交过东西返回真（要重画）。
    pub fn take(&mut self, mut bytes: &[u8], mut feed: impl FnMut(&[u8])) -> bool {
        let mut fed = false;
        while let Some(&want) = self.parts.front() {
            let take = (want - self.buf.len()).min(bytes.len());
            self.buf.extend_from_slice(&bytes[..take]);
            bytes = &bytes[take..];
            if self.buf.len() < want {
                return fed;
            }
            self.parts.pop_front();
            let ms = self.since.map_or(0, |at| at.elapsed().as_millis());
            log::info!("Received {want} bytes of restore data {ms} ms after attaching");
            feed(&std::mem::take(&mut self.buf));
            fed = true;
        }
        if !bytes.is_empty() {
            feed(bytes);
            fed = true;
        }
        fed
    }
}

#[cfg(test)]
mod tests {
    use super::Restore;

    #[test]
    fn 还原屏幕的几段收齐了才交出去() {
        let mut restore = Restore::default();
        restore.start(vec![3, 0, 4]);
        assert_eq!(restore.parts, [3, 4], "空的段不算");
        let mut fed: Vec<Vec<u8>> = Vec::new();
        let mut take = |restore: &mut Restore, bytes: &[u8]| {
            let woke = restore.take(bytes, |part| fed.push(part.to_vec()));
            (woke, fed.clone())
        };
        // 第一段没收齐：什么都不交，不用重画
        assert_eq!(take(&mut restore, b"ab"), (false, vec![]));
        // 一块里收齐了第一段、第二段收了一截
        assert_eq!(take(&mut restore, b"cdef"), (true, vec![b"abc".to_vec()]));
        // 第二段收齐，同一块里后面的是实时的输出，照常交
        let (woke, got) = take(&mut restore, b"gHI");
        assert!(woke);
        assert_eq!(got, [&b"abc"[..], b"defg", b"HI"]);
        assert!(restore.parts.is_empty() && restore.buf.is_empty());
        assert_eq!(take(&mut restore, b"J").1.last().unwrap(), b"J");
        // 没有要还原的（新开的）：收到多少交多少
        let mut plain = Restore::default();
        let mut out = Vec::new();
        assert!(plain.take(b"xy", |part| out.extend_from_slice(part)));
        assert!(!plain.take(b"", |part| out.extend_from_slice(part)));
        assert_eq!(out, b"xy");
    }
}
