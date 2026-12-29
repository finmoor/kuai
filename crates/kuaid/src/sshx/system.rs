//! 认远程页的主机是什么系统，记在名单里（[`Host::system`]）：卡片照它画标志。
//!
//! 头一次连上以后另起一条 ssh 问一次：Linux 读 `/etc/os-release`，别的看 `uname`；都没有的（Windows、交换机）
//! 照它的 ssh 服务端报的版本猜。认得了就不再问，换了地址、或者看主机信息时读到了新的（[`super::load`]）才更新。
//! 登录同 [`super::command`]，不问人；没问到的这次运行里不再试。
//!
//! [`Host::system`]: fr_core::store::Host::system

use std::collections::HashSet;
use std::io::Read as _;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use anyhow::{Context as _, Result};
use fr_core::exec::Tree;
use fr_core::ssh;
use fr_core::store::{Host, Op, Store};

use super::answers;
use super::sftp::Dial;
use crate::conn::Shared;
use crate::sync::LockExt as _;
use crate::system::text::os_name;

/// 问什么。整段交给主机的登录 shell，里面不能有单引号、感叹号和换行（见 [`super::load`] 的脚本）；在 Windows 的命令
/// 提示符里只会报几句错。
const ASK: &str = "sh -c 'cat /etc/os-release 2>/dev/null || cat /etc/redhat-release 2>/dev/null || { uname -s; sw_vers -productVersion; } 2>/dev/null'";
/// 最多等这么久
const WAIT: Duration = Duration::from_secs(20);
/// 最多读这么多字节：有的设备登录上就不停地打字
const MOST: u64 = 16 << 10;

/// 这次运行里问过的（编号和地址）。
#[derive(Default)]
pub struct Asked(Mutex<HashSet<String>>);

/// 用 SSH 连的 `host` 还不知道是什么系统、也没问过：该去问。
pub fn wanted(asked: &Asked, host: &Host) -> bool {
    host.connect.is_none()
        && host.system.is_empty()
        && (asked.0.locked()).insert(format!("{} {}", host.id, host.destination))
}

/// 记下 `host` 是什么系统。
pub fn learn(shared: &Shared, host: &str, system: &str) {
    let store = shared.workspaces.get();
    if system.is_empty() || known(&store, host).is_none_or(|was| was == system) {
        return;
    }
    if let Some(listed) = store.found_by(host) {
        return shared.sources.saw_system(shared, &listed.id, host, system);
    }
    let op = Op::SawSystem {
        id: host.to_string(),
        system: system.to_string(),
    };
    if let Err(err) = shared.workspaces.apply(&[op]) {
        crate::daemon::log(&format!("Could not save host OS: {err:#}"));
    }
}

fn known<'a>(store: &'a Store, host: &str) -> Option<&'a str> {
    store.host(host).map(|host| host.system.as_str())
}

/// 在后台问一次、记下。
pub fn ask(shared: Arc<Shared>, dial: Dial, host: String) {
    let _ = std::thread::Builder::new()
        .name("kuaid-ssh-system".into())
        .spawn(move || match probe(&dial, &host) {
            Ok(system) => learn(&shared, &host, &system),
            Err(err) => crate::daemon::log(&format!("Could not read host OS: {err:#}")),
        });
}

/// 连过去问。认不出的是空的。
fn probe(dial: &Dial, host: &str) -> Result<String> {
    let (cmd, tags) = super::command(dial, (host, ASK), true)?;
    let got = run(&mut verbose(&cmd), dial);
    match &got {
        Ok((out, _)) if !out.is_empty() => answers::confirm(&tags),
        _ => {}
    }
    tags.iter().for_each(|tag| answers::forget(tag));
    got.map(|(out, log)| read(&out, &log))
}

/// 同一条命令，带上 `-v`：日志里多出对方报的版本。
fn verbose(cmd: &Command) -> Command {
    let mut loud = Command::new(cmd.get_program());
    loud.arg("-v").args(cmd.get_args());
    for (name, value) in cmd.get_envs() {
        match value {
            Some(value) => loud.env(name, value),
            None => loud.env_remove(name),
        };
    }
    loud
}

/// 跑完，回标准输出和 ssh 的日志。
fn run(cmd: &mut Command, dial: &Dial) -> Result<(String, String)> {
    let log = super::log_path(&dial.run)?;
    let done = (|| {
        let file = super::open_log(&log, false)?;
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(file));
        ssh::no_window(cmd);
        let (tree, pipes) = Tree::spawn(cmd).context("ssh did not start")?;
        // 到时候还没完的结束它，读的那头跟着就断了
        let (over, ended) = mpsc::channel::<()>();
        let killer = tree.killer();
        let guard = std::thread::spawn(move || {
            if ended.recv_timeout(WAIT) == Err(mpsc::RecvTimeoutError::Timeout) {
                killer.kill();
            }
        });
        let mut out = Vec::new();
        if let Some(stdout) = pipes.stdout {
            let _ = stdout.take(MOST).read_to_end(&mut out);
        }
        let full = out.len() as u64 == MOST;
        if full {
            tree.killer().kill();
        }
        let _ = tree.wait();
        drop(over);
        let _ = guard.join();
        Ok(String::from_utf8_lossy(&out).into_owned())
    })();
    let text = std::fs::read(&log).unwrap_or_default();
    let _ = std::fs::remove_file(&log);
    done.map(|out| (out, String::from_utf8_lossy(&text).into_owned()))
}

/// 从答的 `out` 和 ssh 的日志里认。
fn read(out: &str, log: &str) -> String {
    if out.contains("PRETTY_NAME=") || out.contains("NAME=") {
        return os_name(out);
    }
    let mut lines = out.lines().map(str::trim).filter(|line| !line.is_empty());
    match lines.next().unwrap_or_default() {
        "Darwin" => {
            return format!("macOS {}", lines.next().unwrap_or_default())
                .trim()
                .into();
        }
        "Linux" => return "linux".to_string(),
        name @ ("FreeBSD" | "OpenBSD" | "NetBSD" | "DragonFly") => return name.to_string(),
        line if line.contains(" release ") && line.len() < 100 => return line.to_string(),
        _ => {}
    }
    // 目标的在最后：前面的是跳板机
    let version = (log.lines())
        .filter_map(|line| {
            line.split_once("remote software version ")
                .map(|(_, rest)| rest)
        })
        .next_back()
        .unwrap_or_default();
    let known = [
        ("for_Windows", "windows"),
        ("Ubuntu", "Ubuntu"),
        ("Raspbian", "Raspbian"),
        ("Debian", "Debian"),
        ("FreeBSD", "FreeBSD"),
    ];
    (known.iter().find(|(word, _)| version.contains(word)))
        .map_or(String::new(), |(_, name)| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 问的话包在一对单引号里() {
        assert_eq!(ASK.matches('\'').count(), 2);
        assert!(!ASK.contains(['!', '\n']));
    }

    #[test]
    fn 照答的认_没答的照版本认() {
        let release = "NAME=\"Ubuntu\"\nID=ubuntu\nPRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\n";
        let log = |version: &str| {
            format!(
                "debug1: Remote protocol version 2.0, remote software version OpenSSH_9.6\r\n\
                 debug1: Remote protocol version 2.0, remote software version {version}\r\nx"
            )
        };
        let cases = [
            (release, "", "Ubuntu 24.04.1 LTS"),
            (
                "CentOS release 6.10 (Final)\n",
                "",
                "CentOS release 6.10 (Final)",
            ),
            ("Darwin\n15.1\n", "", "macOS 15.1"),
            ("Darwin\n", "", "macOS"),
            ("Linux\n", "", "linux"),
            ("FreeBSD\n", "", "FreeBSD"),
            // Windows、交换机：答的不是话，看版本
            ("", "OpenSSH_for_Windows_9.5", "windows"),
            ("% Invalid input\n", "Cisco-1.25", ""),
            ("", "OpenSSH_9.2p1 Debian-2+deb12u3", "Debian"),
            ("", "", ""),
        ];
        for (out, version, system) in cases {
            assert_eq!(read(out, &log(version)), system, "{out:?} {version}");
        }
    }

    #[test]
    fn 一台只问一次_换了地址再问() {
        let asked = Asked::default();
        let mut host = Host {
            id: "h1".into(),
            destination: "ops@198.51.100.7".into(),
            ..Host::default()
        };
        assert!(wanted(&asked, &host) && !wanted(&asked, &host));
        host.destination = "ops@198.51.100.8".into();
        assert!(wanted(&asked, &host));
        // 知道了的、插件连的不问
        host.id = "h2".into();
        host.system = "Debian 12".into();
        assert!(!wanted(&asked, &host));
        host.system.clear();
        host.connect = Some(Default::default());
        assert!(!wanted(&asked, &host));
    }
}
