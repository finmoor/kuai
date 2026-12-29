//! 远程页的主机当手机的跳板机（[`fr_core::pair::SshJump`]）：那台不装常驻进程，这台照它的设置登录上去
//! （同 [`super::command`]，要密码照常问发起的客户端），读写它的 `~/.ssh/authorized_keys`。
//!
//! 一次登录先读后写（[`SCRIPT`]）：先打出账户、OpenSSH 的版本、主机公钥和 `authorized_keys` 的每一行，
//! 这边算好改成什么样（[`Remote`] 上的几个方法），再从标准输入送回去；不改就关掉标准输入。
//!
//! 临时密钥那一行只许转发、注释带过期的时刻（`kuai-pair:<编号>.<秒数>`），以后每次改都顺手删掉过期的：
//! 电脑没来得及删也不会一直留着。手机的公钥那一行和装常驻进程的跳板机上的一样（见 [`crate::pair`]）。

use std::io::{BufRead as _, BufReader, Write as _};
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, anyhow, bail};
use fr_core::exec::Tree;
use fr_core::i18n::tr;
use fr_core::pair::{self, Check, PAIR_MARK, PHONE_MARK, Phone, Probed, SshJump, TTL, Ticket};
use fr_core::protocol::method as m;
use fr_core::{ssh, ssh_hello, tf};

use super::answers;
use super::sftp::Dial;
use crate::pair::{self as pair_keys, comment_of, forward_options, key_of};

/// 读完各行以后打的一行：之后等这边送不送新的内容来
const END: &str = "--kuai-end--";

/// 在 SSH 主机上执行的。要 POSIX 的 sh：Windows 主机（OpenSSH 默认的 shell 是命令提示符）运行不了。
/// 写的时候先写进同目录的临时文件，照说好的字节数写完整了再照原文件写回（留着它原来的权限、所有者）：写到一半断了的
/// 不写回，不然别的公钥就没了。
const SCRIPT: &str = concat!(
    r#"sh -c 'umask 077; d="$HOME/.ssh"; f="$d/authorized_keys"; "#,
    r#"printf "user=%s\n" "$(id -un)"; printf "ssh=%s\n" "$(ssh -V 2>&1 | head -n 1)"; "#,
    r#"for k in /etc/ssh/ssh_host_ed25519_key.pub /etc/ssh/ssh_host_ecdsa_key.pub; do "#,
    r#"[ -r "$k" ] && IFS= read -r l < "$k" && printf "hostkey=%s\n" "$l"; done; "#,
    r#"if [ -e "$f" ]; then w="$f"; elif [ -d "$d" ]; then w="$d"; else w="$HOME"; fi; "#,
    r#"[ -w "$w" ] && echo writable; "#,
    r#"[ -r "$f" ] && while IFS= read -r l || [ -n "$l" ]; do printf "line=%s\n" "$l"; done < "$f"; "#,
    r#"echo --kuai-end--; read -r go n || exit 0; [ "$go" = write ] || exit 0; "#,
    r#"mkdir -p "$d" && t="$d/.kuai-$$" && cat > "$t" && [ $(wc -c < "$t") -eq "$n" ] && "#,
    r#"cat "$t" > "$f"; s=$?; rm -f "$t"; exit $s'"#,
);

/// 登录、读、写合起来最多等多久（要密码时人还得输入）
const LIMIT: Duration = Duration::from_secs(120);
/// 试连主机的 SSH 端口最多等多久：登录跳板机最多 10 秒（ssh 的 `ConnectTimeout`），路不通的跳板机那边要
/// 等上两分钟，不等它
const PROBE: Duration = Duration::from_secs(12);
/// 连上以后问主机密钥最多再等多久
const KEY: Duration = Duration::from_secs(5);

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// 读出来的 SSH 主机。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Remote {
    user: String,
    /// OpenSSH 的版本（主、次）；不是 OpenSSH、读不出来是 None
    openssh: Option<(u32, u32)>,
    /// 主机公钥（类型和内容），手机优先用的在前：ed25519、ECDSA
    host_keys: Vec<String>,
    /// `authorized_keys` 写得了（没有的话 `.ssh` 或主目录建得了）
    writable: bool,
    lines: Vec<String>,
}

/// 读 [`SCRIPT`] 打出来的；没到 [`END`]（没登录上、运行不了 sh）是 None。
fn parse(text: &str) -> Option<Remote> {
    let mut remote = Remote::default();
    for line in text.lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line == END {
            return Some(remote);
        }
        if let Some(user) = line.strip_prefix("user=") {
            remote.user = user.trim().to_string();
        } else if let Some(version) = line.strip_prefix("ssh=") {
            remote.openssh = openssh_version(version);
        } else if let Some(key) = line.strip_prefix("hostkey=") {
            remote.host_keys.extend(key_of(key));
        } else if line == "writable" {
            remote.writable = true;
        } else if let Some(line) = line.strip_prefix("line=") {
            remote.lines.push(line.to_string());
        }
    }
    None
}

/// `ssh -V` 的那一行（`OpenSSH_8.9p1 Ubuntu-3ubuntu0.10, OpenSSL 3.0.2 …`）里的版本。
fn openssh_version(text: &str) -> Option<(u32, u32)> {
    let rest = &text[text.find("OpenSSH_")? + "OpenSSH_".len()..];
    let rest = &rest[rest.find(|c: char| c.is_ascii_digit())?..];
    let (major, rest) = rest.split_once('.')?;
    let minor: String = rest.chars().take_while(char::is_ascii_digit).collect();
    Some((major.parse().ok()?, minor.parse().ok()?))
}

/// 临时密钥那一行的注释里的编号和过期的时刻。
fn temp_of(line: &str) -> Option<(String, u64)> {
    let comment = comment_of(line);
    let (id, expires) = comment.strip_prefix(PAIR_MARK)?.split_once('.')?;
    Some((id.to_string(), expires.parse().ok()?))
}

impl Remote {
    /// 能不能当跳板机；不能的原因。
    fn problem(&self) -> Option<String> {
        if !self.writable {
            return Some(tr("无法写入 ~/.ssh/authorized_keys").to_string());
        }
        if self.openssh.is_some_and(|version| version < (7, 2)) {
            return Some(tr("跳板机的 OpenSSH 版本过旧，须为 7.2 或更新").to_string());
        }
        if self.host_keys.is_empty() {
            return Some(tr("无法读取跳板机的主机公钥").to_string());
        }
        None
    }

    /// 只许转发到 `forward` 的选项。读不出版本的当作新的，只是不写 `permitlisten`（旧的不认得它，整行
    /// 不认；不写它只是手机的公钥也能开反向端口）。
    fn options(&self, forward: &[String]) -> String {
        let listen = self.openssh.is_some_and(|version| version >= (7, 8));
        format!(
            "{},command=\"/bin/false\"",
            forward_options(forward, listen)
        )
    }

    /// 去掉过期的临时密钥和 `drop` 说的行。
    fn kept(&self, now: u64, drop: impl Fn(&str) -> bool) -> Vec<String> {
        (self.lines.iter())
            .filter(|line| !temp_of(line).is_some_and(|(_, expires)| expires < now))
            .filter(|line| !drop(line))
            .cloned()
            .collect()
    }

    /// 加一把临时密钥（只许转发到 `forward`）。
    fn add_temp(&self, id: &str, key: &str, forward: &[String], now: u64) -> Vec<String> {
        let mut lines = self.kept(now, |_| false);
        lines.push(format!(
            "{} {key} {PAIR_MARK}{id}.{}",
            self.options(forward),
            now + TTL
        ));
        lines
    }

    /// 删掉临时密钥 `id`。
    fn drop_temp(&self, id: &str, now: u64) -> Vec<String> {
        self.kept(now, |line| {
            temp_of(line).is_some_and(|(temp, _)| temp == id)
        })
    }

    /// 写进手机的公钥（只许转发到 `forward`），同时删掉临时密钥 `id`。同一把公钥原来那行换掉；原来就
    /// 能直接用的（这台同时是手机添加的主机）不降成只许转发。
    fn add_phone(
        &self,
        id: &str,
        key: &str,
        name: &str,
        forward: &[String],
        now: u64,
    ) -> Vec<String> {
        let mine = |line: &str| {
            comment_of(line).starts_with(PHONE_MARK) && key_of(line).as_deref() == Some(key)
        };
        let full = self
            .lines
            .iter()
            .any(|line| mine(line) && !line.contains("permitopen="));
        let mut lines = self.kept(now, |line| {
            temp_of(line).is_some_and(|(temp, _)| temp == id) || (!full && mine(line))
        });
        if !full {
            lines.push(format!(
                "{} {key} {PHONE_MARK}{}",
                self.options(forward),
                pair::clean_name(name)
            ));
        }
        lines
    }

    /// 删掉手机的公钥 `key`。
    fn drop_phone(&self, key: &str, now: u64) -> Vec<String> {
        self.kept(now, |line| {
            comment_of(line).starts_with(PHONE_MARK) && key_of(line).as_deref() == Some(key)
        })
    }

    fn phones(&self) -> Vec<Phone> {
        (self.lines.iter())
            .filter_map(|line| {
                let name = comment_of(line).strip_prefix(PHONE_MARK)?.to_string();
                Some(Phone {
                    name,
                    key: key_of(line)?,
                    jump: line.contains("permitopen="),
                })
            })
            .collect()
    }
}

/// `ssh.pair.*`、`ssh.phone.*`。
pub fn request(dial: &Dial, method: &str, ask: SshJump) -> Result<serde_json::Value> {
    let host = ask.host.as_str();
    let done = |_| serde_json::json!({});
    Ok(match method {
        m::SSH_PAIR_CHECK => {
            let remote = session(dial, host, false, |_| Ok(None))?;
            serde_json::to_value(Check {
                problem: remote.problem(),
                user: remote.user,
            })?
        }
        m::SSH_PAIR_START => {
            let start = ask
                .start
                .with_context(|| tf!("参数无效：{name}", name = "start"))?;
            if !pair::phone_key_ok(&start.key) {
                bail!("{}", tr("临时公钥格式无效"));
            }
            let key = key_of(&start.key).unwrap_or_default();
            let id = fr_core::askpass::random_token()[..12].to_string();
            let remote = session(dial, host, false, |remote| {
                if let Some(problem) = remote.problem() {
                    bail!("{problem}");
                }
                Ok(Some(remote.add_temp(&id, &key, &start.forward, now())))
            })?;
            crate::daemon::log(&format!(
                "Phone pairing: registered temporary key {id} on SSH host {host}"
            ));
            serde_json::to_value(Ticket {
                id,
                user: remote.user,
                host_keys: remote.host_keys,
                elevate: None,
            })?
        }
        m::SSH_PAIR_ALLOW => {
            if !pair::phone_key_ok(&ask.key) {
                bail!("{}", tr("手机公钥格式无效"));
            }
            let key = key_of(&ask.key).unwrap_or_default();
            session(dial, host, false, |remote| {
                Ok(Some(remote.add_phone(
                    &ask.id,
                    &key,
                    &ask.name,
                    &ask.forward,
                    now(),
                )))
            })
            .map(done)?
        }
        m::SSH_PAIR_CANCEL => session(dial, host, false, |remote| {
            Ok(Some(remote.drop_temp(&ask.id, now())))
        })
        .map(done)?,
        m::SSH_PAIR_PROBE => serde_json::to_value(probe(dial, host, &ask.address)?)?,
        // 设置页打开时读：不问密码
        m::SSH_PHONE_LIST => {
            serde_json::to_value(session(dial, host, true, |_| Ok(None))?.phones())?
        }
        m::SSH_PHONE_REMOVE => {
            let key = key_of(&ask.key).unwrap_or_default();
            session(dial, host, false, |remote| {
                Ok(Some(remote.drop_phone(&key, now())))
            })
            .map(done)?
        }
        other => bail!("unknown method {other}"),
    })
}

/// 登录 `host` 运行 [`SCRIPT`]，读出来的交给 `edit`：返回新的各行就写回去（和原来一样的不写）。
/// `quiet`：不许问密码（同 [`super::command`]）。
fn session(
    dial: &Dial,
    host: &str,
    quiet: bool,
    edit: impl FnOnce(&Remote) -> Result<Option<Vec<String>>>,
) -> Result<Remote> {
    let (cmd, tags) = super::command(dial, (host, SCRIPT), quiet)?;
    let result = run(cmd, (&dial.run, LIMIT), edit);
    // 没成的当作没登录上：输入过的密码不留，下次再问
    match &result {
        Ok(_) => answers::confirm(&tags),
        Err(_) => answers::reject(&tags),
    }
    tags.iter().for_each(|tag| answers::forget(tag));
    result
}

fn run(
    mut cmd: std::process::Command,
    (run, limit): (&std::path::Path, Duration),
    edit: impl FnOnce(&Remote) -> Result<Option<Vec<String>>>,
) -> Result<Remote> {
    let log = super::log_path(run)?;
    let result = (|| {
        let file = super::open_log(&log, false)
            .with_context(|| tf!("无法写入 {path}", path = log.display()))?;
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(file));
        ssh::no_window(&mut cmd);
        let (tree, pipes) = Tree::spawn(&mut cmd).map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => anyhow!(ssh::missing()),
            _ => anyhow!(err).context(tr("无法启动 ssh")),
        })?;
        // 要密码的人一直不答、对面一直不回：到时候结束它
        let killer = tree.killer();
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let watch = std::thread::spawn(move || {
            let late = matches!(
                stopped.recv_timeout(limit),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            );
            if late {
                killer.kill();
            }
            late
        });
        let mut text = Vec::new();
        if let Some(stdout) = pipes.stdout {
            for line in BufReader::new(stdout).split(b'\n').map_while(Result::ok) {
                text.extend_from_slice(&line);
                text.push(b'\n');
                if line.trim_ascii_end() == END.as_bytes() {
                    break;
                }
            }
        }
        let read = parse(&pair_keys::decode(&text));
        let mut stdin = pipes.stdin;
        let outcome = match &read {
            None => Ok(None),
            Some(remote) => edit(remote).map(|lines| lines.filter(|lines| *lines != remote.lines)),
        };
        if let (Ok(Some(lines)), Some(stdin)) = (&outcome, stdin.as_mut()) {
            let mut body = String::new();
            for line in lines {
                body.push_str(line);
                body.push('\n');
            }
            let body = pair_keys::encode(&body);
            // 写不进去是 ssh 已经退出了，看退出码
            let _ = (stdin.write_all(format!("write {}\n", body.len()).as_bytes()))
                .and_then(|()| stdin.write_all(&body));
        }
        drop(stdin);
        let status = tree.wait().context(tr("无法启动 ssh"))?;
        drop(stop);
        if watch.join().unwrap_or(false) {
            bail!(tf!("跳板机未响应（{n} 秒）", n = limit.as_secs()));
        }
        let wrote = matches!(outcome, Ok(Some(_)));
        outcome?;
        let Some(read) = read else {
            let text = std::fs::read(&log).unwrap_or_default();
            // ssh 自己出错是 255；登录上了却没读到，是那台运行不了 sh（Windows）
            match (status.code(), ssh::failure(&String::from_utf8_lossy(&text))) {
                (Some(255), Some(reason)) => bail!("{reason}"),
                (Some(255) | None, None) => bail!("{}", tr("无法登录跳板机")),
                _ => bail!("{}", tr("跳板机须为 Linux 或 macOS")),
            }
        };
        if wrote && !status.success() {
            bail!("{}", tr("无法写入 ~/.ssh/authorized_keys"));
        }
        Ok(read)
    })();
    let _ = std::fs::remove_file(&log);
    result
}

/// `ssh.pair.probe`：经 `host` 连 `address` 的 SSH 端口（`ssh -W`），读到 `SSH-` 开头的问候才算通：
/// 同时也看出这个账户能不能端口转发。
fn probe(dial: &Dial, host: &str, address: &str) -> Result<Probed> {
    let (cmd, tags) = super::stdio_forward(dial, host, address)?;
    let result = probe_with(cmd, &dial.run, address);
    match &result {
        Ok(_) => answers::confirm(&tags),
        Err(_) => answers::reject(&tags),
    }
    tags.iter().for_each(|tag| answers::forget(tag));
    result
}

fn probe_with(
    mut cmd: std::process::Command,
    run: &std::path::Path,
    address: &str,
) -> Result<Probed> {
    let log = super::log_path(run)?;
    let result = (|| {
        let file = super::open_log(&log, false)
            .with_context(|| tf!("无法写入 {path}", path = log.display()))?;
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(file));
        ssh::no_window(&mut cmd);
        let (tree, pipes) = Tree::spawn(&mut cmd).map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => anyhow!(ssh::missing()),
            _ => anyhow!(err).context(tr("无法启动 ssh")),
        })?;
        // 问候（不是 SSH 的说一声），再是主机密钥
        let (greeted, greeting) = std::sync::mpsc::channel::<std::io::Result<()>>();
        let (told, key) = std::sync::mpsc::channel::<Option<String>>();
        if let (Some(mut stdout), Some(mut stdin)) = (pipes.stdout, pipes.stdin) {
            std::thread::spawn(move || {
                let hello = ssh_hello::greeting(&mut stdout);
                let fine = hello.is_ok();
                let _ = greeted.send(hello);
                if fine {
                    let _ = told.send(ssh_hello::host_key(&mut stdout, &mut stdin).unwrap_or(None));
                }
            });
        }
        let got = greeting.recv_timeout(PROBE);
        let key = match got {
            Ok(Ok(())) => key.recv_timeout(KEY).unwrap_or(None),
            _ => None,
        };
        // 读到了就不用再连着；没读到的也结束它，原因看日志
        tree.killer().kill();
        let _ = tree.wait();
        if matches!(got, Ok(Ok(()))) {
            return Ok(Probed { key });
        }
        let other = matches!(&got, Ok(Err(err)) if err.kind() == std::io::ErrorKind::InvalidData);
        let text = String::from_utf8_lossy(&std::fs::read(&log).unwrap_or_default()).to_string();
        if text.contains("administratively prohibited") {
            bail!("{}", tr("跳板机不允许端口转发"));
        }
        match (other, ssh::failure(&text)) {
            (true, _) => bail!("{}", tf!("{address} 不是 SSH 服务", address = address)),
            (false, Some(reason)) => bail!(
                "{}",
                tf!(
                    "跳板机无法连接 {address}：{err}",
                    address = address,
                    err = reason
                )
            ),
            (false, None) => bail!("{}", tf!("跳板机无法连接 {address}", address = address)),
        }
    })();
    let _ = std::fs::remove_file(&log);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHONE: &str =
        "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBPhone";

    fn remote(lines: &[&str]) -> Remote {
        Remote {
            user: "kuai".into(),
            openssh: Some((8, 9)),
            host_keys: vec!["ssh-ed25519 AAAAhost".into()],
            writable: true,
            lines: lines.iter().map(|line| line.to_string()).collect(),
        }
    }

    /// 登录上了、对面一直不回：到时间结束它，说是没回应。
    #[test]
    fn 跳板机一直不回_说没有回应() {
        let dir = crate::files::tests::TempDir::new();
        let mut cmd = match cfg!(windows) {
            true => std::process::Command::new("ping"),
            false => std::process::Command::new("sleep"),
        };
        match cfg!(windows) {
            true => cmd.args(["-n", "30", "127.0.0.1"]),
            false => cmd.arg("30"),
        };
        let start = std::time::Instant::now();
        let err = run(cmd, (&dir.0, Duration::from_secs(1)), |_| Ok(None)).unwrap_err();
        assert_eq!(format!("{err:#}"), tf!("跳板机未响应（{n} 秒）", n = 1));
        assert!(start.elapsed() < Duration::from_secs(20));
    }

    /// 送到一半断了：原来的一行都不少。
    #[cfg(unix)]
    #[test]
    fn 没写完整的不写回() {
        use std::process::Command;
        let dir = crate::files::tests::TempDir::new();
        let file = dir.0.join(".ssh/authorized_keys");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "ssh-ed25519 AAAA a\n").unwrap();
        let run = |input: &str| {
            let mut sh = Command::new("sh");
            sh.args(["-c", SCRIPT]).env("HOME", &dir.0);
            let mut child = (sh.stdin(Stdio::piped()).stdout(Stdio::null()))
                .spawn()
                .unwrap();
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(input.as_bytes()).unwrap();
            drop(stdin);
            let done = child.wait().unwrap().success();
            (done, std::fs::read_to_string(&file).unwrap())
        };
        let kept = "ssh-ed25519 AAAA a\n".to_string();
        assert_eq!(run("write 40\nssh-ed25519 BBBB b\n"), (false, kept));
        let new = "ssh-ed25519 BBBB b\n".to_string();
        assert_eq!(run(&format!("write 19\n{new}")), (true, new));
    }

    #[test]
    fn 读脚本打出来的() {
        let text = "Welcome\r\nuser=kuai\nssh=OpenSSH_7.4p1, OpenSSL 1.0.2k-fips\n\
            hostkey=ssh-ed25519 AAAAhost root@gw\nwritable\nline=ssh-ed25519 AAAAmine me\n\
            line=\n--kuai-end--\n";
        let read = parse(text).unwrap();
        assert_eq!(read.user, "kuai");
        assert_eq!(read.openssh, Some((7, 4)));
        assert_eq!(read.host_keys, vec!["ssh-ed25519 AAAAhost"]);
        assert!(read.writable);
        // 空行照留：写回去时不动别人的东西
        assert_eq!(read.lines, vec!["ssh-ed25519 AAAAmine me", ""]);
        // 没读到最后一行：没登录上、运行不了 sh
        assert_eq!(parse("user=kuai\n"), None);
    }

    #[test]
    fn 认出_openssh_的版本() {
        assert_eq!(
            openssh_version("OpenSSH_8.9p1 Ubuntu-3ubuntu0.10"),
            Some((8, 9))
        );
        assert_eq!(openssh_version("OpenSSH_10.0p2 Debian-5"), Some((10, 0)));
        assert_eq!(openssh_version("OpenSSH_for_Windows_9.5p1"), Some((9, 5)));
        assert_eq!(openssh_version("Dropbear SSH client v2022.83"), None);
        assert_eq!(openssh_version("sh: ssh: not found"), None);
    }

    #[test]
    fn 旧版_openssh_不写_permitlisten() {
        let mut old = remote(&[]);
        old.openssh = Some((7, 4));
        assert_eq!(
            old.options(&["10.0.0.2:22".into()]),
            "restrict,port-forwarding,permitopen=\"10.0.0.2:22\",command=\"/bin/false\""
        );
        assert!(
            remote(&[])
                .options(&["10.0.0.2:22".into()])
                .contains("permitlisten=")
        );
        old.openssh = Some((7, 1));
        assert!(old.problem().is_some());
        // 读不出版本的照常用
        old.openssh = None;
        assert_eq!(old.problem(), None);
        old.writable = false;
        assert!(old.problem().is_some());
    }

    #[test]
    fn 临时密钥_过期的顺手删掉() {
        let now = 1_000_000;
        let stale = "restrict ssh-ed25519 AAAAold kuai-pair:aaa.999999";
        let live = "restrict ssh-ed25519 AAAAlive kuai-pair:bbb.1000500";
        let mine = "ssh-ed25519 AAAAmine me";
        let added = remote(&[mine, stale, live]).add_temp(
            "ccc",
            "ssh-ed25519 AAAAtemp",
            &["10.0.0.2:22".into()],
            now,
        );
        assert_eq!(added.len(), 3);
        assert_eq!(added[..2], [mine.to_string(), live.to_string()]);
        assert!(added[2].ends_with(&format!("ssh-ed25519 AAAAtemp kuai-pair:ccc.{}", now + TTL)));
        assert!(added[2].starts_with("restrict,port-forwarding,permitopen=\"10.0.0.2:22\""));
        assert!(added[2].contains("command=\"/bin/false\""));
        assert_eq!(temp_of(&added[2]), Some(("ccc".to_string(), now + TTL)));
        // 作废
        let dropped =
            remote(&added.iter().map(String::as_str).collect::<Vec<_>>()).drop_temp("ccc", now);
        assert_eq!(dropped, vec![mine.to_string(), live.to_string()]);
    }

    #[test]
    fn 手机的公钥_换掉旧的_删掉临时密钥() {
        let now = 1_000_000;
        let temp = "restrict ssh-ed25519 AAAAtemp kuai-pair:ccc.1000500";
        let old =
            format!("restrict,port-forwarding,permitopen=\"10.0.0.9:22\" {PHONE} kuai-phone:Old");
        let before = remote(&["ssh-ed25519 AAAAmine me", temp, &old]);
        let after = before.add_phone("ccc", PHONE, "Pixel \"9\"", &["10.0.0.2:22".into()], now);
        assert_eq!(after.len(), 2);
        assert_eq!(after[0], "ssh-ed25519 AAAAmine me");
        assert!(after[1].contains("permitopen=\"10.0.0.2:22\""));
        assert!(after[1].ends_with(&format!("{PHONE} kuai-phone:Pixel 9")));
        let phones = remote(&after.iter().map(String::as_str).collect::<Vec<_>>()).phones();
        assert_eq!(phones.len(), 1);
        assert_eq!(
            (
                phones[0].name.as_str(),
                phones[0].key.as_str(),
                phones[0].jump
            ),
            ("Pixel 9", PHONE, true)
        );
        // 原来就能直接用的（这台也是添加的主机）不降成只许转发
        let full = format!("{PHONE} kuai-phone:Pixel 9");
        let kept =
            remote(&[&full, temp]).add_phone("ccc", PHONE, "Pixel 9", &["10.0.0.2:22".into()], now);
        assert_eq!(kept, vec![full.clone()]);
        // 移除
        let removed = remote(&["ssh-ed25519 AAAAmine me", &after[1]]).drop_phone(PHONE, now);
        assert_eq!(removed, vec!["ssh-ed25519 AAAAmine me".to_string()]);
    }
}
