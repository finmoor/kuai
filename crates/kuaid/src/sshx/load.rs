//! 主机的负载：经 ssh 在主机上跑一小段脚本，隔几秒报一次 CPU、内存、磁盘。
//!
//! 只认 Linux（读 `/proc`），别的系统不报。登录同 [`super::command`]，不问人：密码存着、
//! 或者这个客户端连着的期间输入过才连得上。一个请求一条 ssh，请求取消（面板关了、客户端断开）就结束。

use fr_core::tf;
use std::io::{BufRead as _, BufReader};
use std::process::Stdio;

use anyhow::{Context as _, Result, anyhow};
use fr_core::exec::{Killer, Tree};
use fr_core::i18n::tr;
use fr_core::protocol::SshLoad;
use fr_core::ssh;

use super::answers;
use super::sftp::Dial;

/// 在主机上执行的：头一次隔 1 秒，之后隔 3 秒报一轮。每轮三行（`cpu 忙 闲`、`mem 总共 可用`、
/// `disk 总共 已用`，后两样单位是 KiB），再一行 `end`。没有 `/proc` 的只报一行 `none`。
const SCRIPT: &str = concat!(
    "sh -c 'LC_ALL=C; export LC_ALL; [ -r /proc/stat ] || { echo none; exit 0; }; n=1; ",
    "while :; do ",
    "read -r x a b c d e f g h y < /proc/stat; ",
    r#"echo "cpu $((a+b+c+${f:-0}+${g:-0}+${h:-0})) $((d+${e:-0}))"; "#,
    "t=0; v=0; r=0; while read -r k x y; do case $k in MemTotal:) t=$x;; MemAvailable:) v=$x;; ",
    "MemFree:|Buffers:|Cached:) r=$((r+x));; esac; done < /proc/meminfo; ",
    r#"[ "$v" = 0 ] && v=$r; echo "mem $t $v"; "#,
    r#"df -Pk / 2>/dev/null | { read -r x; read -r x s u y; echo "disk $s $u"; }; "#,
    "echo end; sleep $n; n=3; done'"
);

/// 把脚本的输出读成一轮一轮的。
#[derive(Default)]
struct Reader {
    /// 上一轮 CPU 的（忙，闲）：占用率是两轮之间的
    last: Option<(u64, u64)>,
    cpu: Option<(u64, u64)>,
    load: SshLoad,
}

impl Reader {
    /// 读一行；一轮读完时返回这一轮。
    fn line(&mut self, line: &str) -> Option<SshLoad> {
        let mut words = line.split_whitespace();
        let kind = words.next()?;
        let mut number = || words.next().and_then(|word| word.parse::<u64>().ok());
        match kind {
            "cpu" => self.cpu = Some((number()?, number()?)),
            "mem" => {
                let (total, free) = (number()?, number()?);
                self.load.mem_total = total << 10;
                self.load.mem_used = total.saturating_sub(free) << 10;
            }
            "disk" => {
                let (total, used) = (number()?, number()?);
                self.load.disk_total = total << 10;
                self.load.disk_used = used << 10;
            }
            "end" => {
                let now = self.cpu.take();
                self.load.cpu = match (self.last, now) {
                    (Some((busy0, idle0)), Some((busy, idle))) => {
                        let (busy, idle) = (busy.saturating_sub(busy0), idle.saturating_sub(idle0));
                        (busy + idle > 0).then(|| (busy * 100 / (busy + idle)) as u32)
                    }
                    _ => None,
                };
                self.last = now.or(self.last);
                return Some(std::mem::take(&mut self.load));
            }
            _ => {}
        }
        None
    }
}

/// 盯着主机 `host` 的负载，直到 ssh 结束：每一轮交给 `each`。`spawned`：ssh 起来了，拿去登记（取消时
/// 结束它）。返回主机报不报得出负载（不是 Linux 的是假）；连不上是错误。
pub fn watch(
    dial: &Dial,
    host: &str,
    spawned: &dyn Fn(Killer),
    each: &mut dyn FnMut(SshLoad),
) -> Result<bool> {
    let (mut cmd, tags) = super::command(dial, (host, SCRIPT), true)?;
    let forget = || tags.iter().for_each(|tag| answers::forget(tag));
    let log = super::log_path(&dial.run).inspect_err(|_| forget())?;
    let started = super::open_log(&log, false)
        .with_context(|| tf!("无法写入 {path}", path = log.display()))
        .and_then(|file| {
            cmd.stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::from(file));
            ssh::no_window(&mut cmd);
            Tree::spawn(&mut cmd).map_err(|err| match err.kind() {
                std::io::ErrorKind::NotFound => anyhow!(ssh::missing()),
                _ => anyhow!(err).context(tr("无法启动 ssh")),
            })
        });
    let (tree, pipes) = match started {
        Ok(started) => started,
        Err(err) => {
            forget();
            let _ = std::fs::remove_file(&log);
            return Err(err);
        }
    };
    spawned(tree.killer());
    let (mut reader, mut seen, mut supported) = (Reader::default(), false, true);
    if let Some(stdout) = pipes.stdout {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if !seen {
                // 有输出就是登录上了
                seen = true;
                answers::confirm(&tags);
            }
            if line.trim() == "none" {
                supported = false;
            }
            if let Some(load) = reader.line(&line) {
                each(load);
            }
        }
    }
    let _ = tree.wait();
    let text = std::fs::read(&log).unwrap_or_default();
    let _ = std::fs::remove_file(&log);
    if !seen {
        answers::reject(&tags);
    }
    forget();
    if seen {
        return Ok(supported);
    }
    // 一行都没读到：没登录上，或者主机上没有 sh（Windows）
    let reason = ssh::failure(&String::from_utf8_lossy(&text));
    Err(anyhow!(
        reason.unwrap_or_else(|| tr("连接已断开").to_string())
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 一轮一轮读_占用率是两轮之间的() {
        let mut reader = Reader::default();
        let mut feed = |text: &str| text.lines().filter_map(|line| reader.line(line)).last();
        let first = feed("cpu 100 900\nmem 8000000 5000000\ndisk 1000 610\nend\n").unwrap();
        assert_eq!(first.cpu, None);
        assert_eq!(
            (first.mem_total, first.mem_used),
            (8_000_000 << 10, 3_000_000 << 10)
        );
        assert_eq!((first.disk_total, first.disk_used), (1000 << 10, 610 << 10));
        let second = feed("cpu 130 1170\nmem 8000000 4000000\ndisk 1000 620\nend\n").unwrap();
        assert_eq!(second.cpu, Some(10));
        assert_eq!(second.mem_used, 4_000_000 << 10);
        // 读不懂的行不管；没读到 CPU 的那一轮不算占用率，下一轮接着上一次读到的算
        let third = feed("warning: x\nmem 1 1\nend\n").unwrap();
        assert_eq!((third.cpu, third.disk_total), (None, 0));
        assert_eq!(feed("cpu 190 1210\nend\n").unwrap().cpu, Some(60));
    }

    #[test]
    fn 脚本里没有单引号() {
        // 整段包在一对单引号里交给主机的 shell
        assert_eq!(SCRIPT.matches('\'').count(), 2);
    }
}
