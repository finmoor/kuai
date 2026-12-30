//! 远程页的主机的主机信息：经 ssh 在主机上跑一小段脚本，隔几秒报一次原文，这边算（见
//! [`crate::system::text`]）。
//!
//! 只认 Linux（读 `/proc`），别的系统不报。登录同 [`super::command`]，不问人：密码存着、
//! 或者这个客户端连着的期间输入过才连得上。一个请求一条 ssh，请求取消（面板关了、客户端断开）就结束。

use fr_core::tf;
use std::io::{BufRead as _, BufReader};
use std::process::Stdio;

use anyhow::{Context as _, Result, anyhow};
use fr_core::exec::Tree;
use fr_core::i18n::tr;
use fr_core::ssh;
use fr_core::system::SystemInfo;

use super::answers;
use super::sftp::Dial;
use crate::dial::Abort;
use crate::system::gpu;
use crate::system::text::{Extra, Lines, Reader};

/// 在主机上执行的：先报一遍不变的，之后头一次隔 1 秒、再往后隔 3 秒报一轮，一轮分几节（见
/// [`text::Lines`]）。没有 `/proc` 的只报一行 `none`。
///
/// 整段包在一对单引号里交给主机的登录 shell（不一定是 sh），里面不能有单引号、感叹号（csh）和换行。
/// 磁盘只问真的盘，挑的规则同 [`text::mounts`]：断了的网络盘问一下就会卡住。
fn script(top: bool) -> String {
    let every = [
        r#"echo @stat; grep "^cpu" /proc/stat; "#,
        r#"echo @mem; grep -E "^(Mem|Swap|Buffers|Cached)" /proc/meminfo; "#,
        "echo @load; cat /proc/loadavg; echo @uptime; cat /proc/uptime; ",
        "echo @net; cat /proc/net/dev; ",
        "echo @df; set --; while read -r s d k x; do ",
        "case $k in squashfs|iso9660|udf|erofs|cramfs) [ $d = / ] || continue;; esac; ",
        "case $s in /dev/fuse) continue;; /dev/*) ;; *) [ $k = zfs ] || [ $d = / ] || continue;; esac; ",
        r#"d=$(printf %b "$d"); [ -d "$d" ] && set -- "$@" "$d"; done < /proc/mounts; "#,
        r#"[ $# = 0 ] || df -Pk "$@" 2>/dev/null; "#,
        r#"[ "$g" ] && { echo @gpu; $t nvidia-smi "#,
        gpu::QUERY,
        " 2>/dev/null; }; ",
    ]
    .concat();
    // 名字里可以有空格、括号：从最后一个右括号往后数
    let top = match top {
        true => concat!(
            "echo @top; cat /proc/[0-9]*/stat 2>/dev/null | ",
            r#"sed -E "s/^([0-9]+ \(.*\)) [^ ]+( [^ ]+){10}( [^ ]+ [^ ]+)( [^ ]+){6}( [^ ]+) [^ ]+( [^ ]+).*/\1\3\5\6/"; "#,
        ),
        false => "",
    };
    [
        "sh -c 'LC_ALL=C; export LC_ALL; [ -r /proc/stat ] || { echo none; exit 0; }; ",
        "echo @os; cat /etc/os-release 2>/dev/null || cat /etc/redhat-release 2>/dev/null; ",
        "echo @name; uname -nrm; echo @page; getconf PAGESIZE 2>/dev/null; ",
        r#"echo @cpuinfo; grep -E "^(model name|Model|Hardware)" /proc/cpuinfo | head -n 3; "#,
        r#"echo @nics; for i in /sys/class/net/*/device; do [ -e "$i" ] && { i=${i%/device}; echo "${i##*/}"; }; done; "#,
        "g=; t=; command -v nvidia-smi >/dev/null 2>&1 && g=1; ",
        r#"command -v timeout >/dev/null 2>&1 && t="timeout 5"; "#,
        "n=1; while :; do ",
        &every,
        top,
        "echo @end; sleep $n; n=3; done'",
    ]
    .concat()
}

/// 盯着主机 `host`，直到 ssh 结束、`abort` 叫停：每一轮交给 `each`。`top`：连同占用最多的进程。返回主机
/// 报不报得出（不是 Linux 的是假）；连不上是错误。
pub fn watch(
    dial: &Dial,
    (host, top): (&str, bool),
    abort: &Abort,
    each: &mut dyn FnMut(SystemInfo),
) -> Result<bool> {
    let (mut cmd, tags) = super::command(dial, (host, &script(top)), true)?;
    let forget = || tags.iter().for_each(|tag| answers::forget(tag));
    let log = super::log_path(&dial.run).inspect_err(|_| forget())?;
    let started = super::open_log(&log, false)
        .with_context(|| tf!("无法写入 {path}", path = log.display()))
        .and_then(|file| {
            cmd.stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::from(file));
            ssh::no_window(&mut cmd);
            // 主机上的那段一直循环，标准输入又是空的：kuaid 没了由系统结束
            Tree::spawn_tied(&mut cmd).map_err(|err| match err.kind() {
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
    abort.hold(tree.killer());
    let (mut lines, mut reader) = (Lines::default(), Reader::default());
    let (mut seen, mut supported, mut primed) = (false, true, false);
    if let Some(stdout) = pipes.stdout {
        // 进程名、挂载点不一定是 UTF-8
        for line in BufReader::new(stdout).split(b'\n').map_while(Result::ok) {
            let line = String::from_utf8_lossy(&line);
            if !seen {
                // 有输出就是登录上了
                seen = true;
                answers::confirm(&tags);
            }
            if line.trim() == "none" {
                supported = false;
            }
            if let Some(round) = lines.line(&line) {
                let info = reader.round(&round, Extra::default());
                // 头一轮只垫底，同 [`crate::system::watch`]
                if std::mem::replace(&mut primed, true) {
                    each(info);
                }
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
    fn 脚本包在一对单引号里() {
        for top in [false, true] {
            let script = script(top);
            assert_eq!(script.matches('\'').count(), 2, "{script}");
            assert!(!script.contains(['!', '\n']), "{script}");
        }
    }

    /// 真的在这台上跑一遍这段脚本，和 kuaid 自己量的对得上。
    #[cfg(target_os = "linux")]
    #[test]
    fn 脚本报的和自己量的一样() {
        let mut cmd = std::process::Command::new("sh");
        cmd.arg("-c").arg(script(true)).stdout(Stdio::piped());
        let (tree, pipes) = Tree::spawn(&mut cmd).unwrap();
        let (mut lines, mut reader) = (Lines::default(), Reader::default());
        let mut rounds = Vec::new();
        for line in BufReader::new(pipes.stdout.unwrap())
            .lines()
            .map_while(Result::ok)
        {
            if let Some(round) = lines.line(&line) {
                rounds.push(reader.round(&round, Extra::default()));
            }
            if rounds.len() == 2 {
                break;
            }
        }
        tree.killer().kill();
        let _ = tree.wait();
        let mut own = Vec::new();
        let done = std::cell::Cell::new(false);
        crate::system::watch(false, &|| done.get(), &mut |info| {
            done.set(true);
            own.push(info);
        });
        let (own, theirs) = (&own[0], &rounds[0]);
        assert_eq!((&theirs.os, &theirs.host), (&own.os, &own.host));
        assert_eq!((&theirs.kernel, &theirs.arch), (&own.kernel, &own.arch));
        assert_eq!(theirs.cpu.model, own.cpu.model);
        assert_eq!(theirs.cpu.cores, own.cpu.cores);
        assert_eq!(theirs.mem.total, own.mem.total);
        let names = |info: &SystemInfo| -> Vec<(String, u64)> {
            (info.disks.iter())
                .map(|disk| (disk.name.clone(), disk.total >> 20))
                .collect()
        };
        assert_eq!(names(theirs), names(own));
        let second = &rounds[1];
        assert!(second.cpu.percent.is_some() && second.net.is_some());
        let me = std::process::id();
        assert!(!second.top.is_empty(), "进程那一节挑得出来：{me}");
    }
}
