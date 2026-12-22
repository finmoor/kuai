//! 开发模式的插件：和它之间收发的每一行记进 `<数据目录>/trace.log`，`kuai plugin log` 读它。
//!
//! 每行前面是从这次起来算起的秒数和方向：`→` 是 kuaid 发给插件的，`←` 是插件发来的，`!` 是它写到
//! 标准错误输出的。文件超过 [`MAX`] 就从头再记。密码、令牌（[`Trace::hide`]）写成 `***`。

use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// 文件名（在插件的数据目录里）
pub const FILE: &str = "trace.log";
/// 记到多大从头再记
const MAX: u64 = 8 << 20;
/// 短于这么长的密码只在它单独是一个值时遮：到处都遮的话，别的字也没法看了
const SHORT: usize = 6;

struct Inner {
    path: PathBuf,
    file: Option<std::fs::File>,
    size: u64,
    since: Instant,
    /// 要遮掉的，写在 JSON 里的样子（短的带着两头的引号）；长的在前
    hidden: Vec<Vec<u8>>,
}

#[derive(Clone)]
pub struct Trace(Arc<Mutex<Inner>>);

impl Trace {
    /// 在 `dir` 里从头开始记。
    pub fn open(dir: &Path) -> Trace {
        let _ = std::fs::create_dir_all(dir);
        let path = dir.join(FILE);
        Trace(Arc::new(Mutex::new(Inner {
            file: std::fs::File::create(&path).ok(),
            path,
            size: 0,
            since: Instant::now(),
            hidden: Vec::new(),
        })))
    }

    /// 以后记的里面把 `secret` 遮掉。
    pub fn hide(&self, secret: &str) {
        if secret.is_empty() {
            return;
        }
        let quoted = serde_json::Value::from(secret).to_string();
        let text = match secret.len() < SHORT {
            true => quoted.as_str(),
            false => &quoted[1..quoted.len() - 1],
        };
        let mut inner = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if !inner.hidden.iter().any(|one| one == text.as_bytes()) {
            inner.hidden.push(text.as_bytes().to_vec());
            inner.hidden.sort_by_key(|one| std::cmp::Reverse(one.len()));
        }
    }

    /// 记一行（`line` 不带换行）。
    pub fn line(&self, mark: char, line: &[u8]) {
        // 插件交来存的保密值，第一次出现就在这一行里
        const KEEP: &[u8] = b"host.keep.set";
        if line.windows(KEEP.len()).any(|part| part == KEEP)
            && let Ok(message) = serde_json::from_slice::<serde_json::Value>(line)
            && let Some(secret) = message["params"]["value"].as_str()
        {
            self.hide(secret);
        }
        let mut inner = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if inner.size >= MAX {
            inner.file = std::fs::File::create(&inner.path).ok();
            inner.size = 0;
        }
        let head = format!("{:9.3} {mark} ", inner.since.elapsed().as_secs_f64());
        let line = masked(line, &inner.hidden);
        let Some(file) = inner.file.as_mut() else {
            return;
        };
        let written = file
            .write_all(head.as_bytes())
            .and_then(|()| file.write_all(&line))
            .and_then(|()| file.write_all(b"\n"));
        if written.is_ok() {
            inner.size += (head.len() + line.len() + 1) as u64;
        }
    }

    /// 把 `bytes` 接到 `pending` 后面，凑成整行的记下来。
    fn feed(&self, mark: char, pending: &mut Vec<u8>, bytes: &[u8]) {
        pending.extend_from_slice(bytes);
        while let Some(end) = pending.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = pending.drain(..=end).collect();
            self.line(mark, line.strip_suffix(b"\n").unwrap_or(&line));
        }
    }
}

/// `line` 里要遮掉的换成 `***`。
fn masked<'a>(line: &'a [u8], hidden: &[Vec<u8>]) -> std::borrow::Cow<'a, [u8]> {
    let mut line = std::borrow::Cow::Borrowed(line);
    for secret in hidden {
        let quoted = secret.starts_with(b"\"");
        let mask: &[u8] = if quoted { b"\"***\"" } else { b"***" };
        let mut from = 0;
        while let Some(at) = (line.get(from..))
            .and_then(|rest| rest.windows(secret.len()).position(|part| part == secret))
        {
            let at = from + at;
            line.to_mut()
                .splice(at..at + secret.len(), mask.iter().copied());
            from = at + mask.len();
        }
    }
    line
}

/// 发给插件的那一头：写过去的同时记下来。
pub struct Sent<W> {
    out: W,
    trace: Trace,
    pending: Vec<u8>,
}

impl<W: Write> Sent<W> {
    pub fn new(out: W, trace: Trace) -> Sent<W> {
        Sent {
            out,
            trace,
            pending: Vec::new(),
        }
    }
}

impl<W: Write> Write for Sent<W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let written = self.out.write(bytes)?;
        self.trace.feed('→', &mut self.pending, &bytes[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

/// 插件发来的那一头：读到的同时记下来。
pub struct Seen<R> {
    input: R,
    trace: Trace,
    pending: Vec<u8>,
}

impl<R: BufRead> Seen<R> {
    pub fn new(input: R, trace: Trace) -> Seen<R> {
        Seen {
            input,
            trace,
            pending: Vec::new(),
        }
    }
}

impl<R: BufRead> Read for Seen<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let ready = self.fill_buf()?;
        let count = ready.len().min(out.len());
        out[..count].copy_from_slice(&ready[..count]);
        self.consume(count);
        Ok(count)
    }
}

impl<R: BufRead> BufRead for Seen<R> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        self.input.fill_buf()
    }

    fn consume(&mut self, count: usize) {
        // 已经在缓冲里的，再要一次不会去读
        if let Ok(ready) = self.input.fill_buf() {
            let taken = ready[..count.min(ready.len())].to_vec();
            self.trace.feed('←', &mut self.pending, &taken);
        }
        self.input.consume(count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 收发的每一行都记下来_带方向_密码遮掉() {
        let dir = std::env::temp_dir().join(format!("kuaid-trace-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let trace = Trace::open(&dir);
        let mut sent = Sent::new(Vec::new(), trace.clone());
        sent.write_all(b"{\"a\":1}\n{\"b\"").unwrap();
        sent.write_all(b":2}\n").unwrap();
        let mut seen = Seen::new(
            std::io::BufReader::new(&b"{\"c\":3}\nrest"[..]),
            trace.clone(),
        );
        let mut line = String::new();
        seen.read_line(&mut line).unwrap();
        assert_eq!(line, "{\"c\":3}\n");
        trace.line('!', b"oops");
        trace.hide("p\"w-long");
        trace.hide("on");
        trace.line('→', br#"{"token":"p\"w-long","mode":"on","only":1}"#);
        trace.line('!', b"on fire");
        trace.line(
            '←',
            br#"{"method":"host.keep.set","params":{"id":"a","value":"kept-1"}}"#,
        );
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        let lines: Vec<&str> = (text.lines())
            .map(|line| line.trim_start().split_once(' ').unwrap().1)
            .collect();
        assert_eq!(
            lines,
            [
                "→ {\"a\":1}",
                "→ {\"b\":2}",
                "← {\"c\":3}",
                "! oops",
                "→ {\"token\":\"***\",\"mode\":\"***\",\"only\":1}",
                "! on fire",
                "← {\"method\":\"host.keep.set\",\"params\":{\"id\":\"a\",\"value\":\"***\"}}",
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
