//! 直传：同一内网（同一跳板机后，见 [`fr_core::store::Store::direct_pair`]）的两台 SSH 主机之间，
//! 来源用 scp 直接传给目标，数据不经这台。
//!
//! 来源登录目标用这台存着的、目标的密钥，私钥不出这台：这台连来源时转发自己当的 ssh-agent
//! （[`crate::sshx::agent`]），只认目标的主机密钥、只签一次，传完就关。来源的 ssh 低于 8.9（不报连的
//! 是哪台）、目标的密钥不是 Ed25519 或 ECDSA、这台没记下目标的主机密钥，诸如此类，都改中转：返回
//! None，[`super::copy_between`] 接着照常传。
//!
//! 先传到目标旁边的临时名，传完再改名：没传完、出错、取消，目标那里都不留东西。

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use fr_core::exec::Tree;
use fr_core::i18n::tr;
use fr_core::ssh;
use fr_core::store::Host;
use ssh_key::{Algorithm, PrivateKey, PublicKey};

use super::{Client, Dial, Item, Job, join, part_path};
use crate::sshx::agent::{self, Gate};
use crate::sshx::{answers, vault};
use crate::sync::LockExt as _;

/// 来源上的脚本报做不了（ssh 低于 8.9、没有 scp）
const UNSUPPORTED: i32 = 90;
/// 隔这么久看一次传到哪了
const POLL: Duration = Duration::from_secs(1);
/// 来源的 ssh 在临时的 known_hosts 里认目标用的名字
const ALIAS: &str = "kuai-target";
/// 能核对签名的主机密钥（RSA 不在内：没带 RSA 的实现）
const HOST_KEYS: [&str; 4] = [
    "ssh-ed25519",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
];

/// 要传的：两台主机（id），两头的路径（规范化过的，目标还不存在），来源是不是目录、里面有什么。
pub(super) struct Plan<'a> {
    pub from: &'a str,
    pub to: &'a str,
    pub source: &'a str,
    pub target: &'a str,
    pub dir: bool,
    pub items: &'a [Item],
    pub total: u64,
}

/// 试着直传。传完返回传了几个文件、多少字节；做不了（见模块说明）返回 None，目标那里不留东西。
/// `dst` 是这台到目标的连接：看传到哪了、改名、收拾。
pub(super) fn send(
    dial: &Dial,
    plan: &Plan,
    dst: &mut Client,
    job: &Job,
    report: &mut dyn FnMut(&str, u32, u64),
) -> Result<Option<(u32, u64)>> {
    let ready = match prepare(dial, plan) {
        Ok(ready) => ready,
        Err(err) => {
            note(plan, &format!("{err:#}"));
            return Ok(None);
        }
    };
    let temp = part_path(plan.target);
    let ran = run(dial, plan, &ready, &temp, dst, job, report);
    if !matches!(ran, Ok(Ok(()))) {
        clear(dst, &temp);
    }
    match ran? {
        Ok(()) => {}
        Err(reason) => {
            job.check()?;
            note(plan, &reason);
            return Ok(None);
        }
    }
    if let Err(err) = dst.rename(&temp, plan.target, false) {
        clear(dst, &temp);
        return Err(err);
    }
    let files = match plan.dir {
        true => plan.items.iter().filter(|item| !item.entry.dir).count() as u32,
        false => 1,
    };
    Ok(Some((files, plan.total)))
}

/// 直传要的、在这台就能备好的。
struct Ready {
    gate: Arc<Gate>,
    /// 来源连目标用的地址、端口、用户名（这台的 ssh 解析出来的）
    peer: Peer,
    /// 目标的主机密钥（`类型 base64`）
    known: Vec<String>,
    /// 登录目标的公钥：来源的 ssh 只用代理里的这一把，不试它自己的
    public: String,
}

fn prepare(dial: &Dial, plan: &Plan) -> Result<Ready> {
    let store = &dial.store;
    if !store.direct_pair(plan.from, plan.to) {
        bail!("两台不在同一跳板机后");
    }
    let source = store.resolved(plan.from).context("来源不在了")?;
    // 连来源的 ssh 换用自己的代理：登录来源不能靠 ssh-agent
    if !source.password_auth && vault::key_file(&source).is_none() {
        bail!("来源没有选这台存着的密钥");
    }
    let (target, _) = store.host_route(plan.to)?;
    let key = target_key(dial, &target)?;
    let peer = resolve(&target.destination)?;
    let known = known_keys(&peer);
    let hosts: Vec<PublicKey> = (known.iter())
        .filter_map(|line| PublicKey::from_openssh(line).ok())
        .collect();
    if hosts.is_empty() {
        bail!("这台没记下目标的 Ed25519、ECDSA 主机密钥");
    }
    let public = key.public_key().to_openssh()?;
    let gate = Gate::new(key, hosts, &peer.user)?;
    Ok(Ready {
        gate: Arc::new(gate),
        peer,
        known,
        public,
    })
}

/// 登录目标的私钥：这台存着的，有口令的用存着的口令解开。
fn target_key(dial: &Dial, target: &Host) -> Result<PrivateKey> {
    let id = target.key.as_deref().context("目标没有密钥")?;
    let text = vault::read(&vault::dir(), id).context("这台没有目标的私钥")?;
    let mut key = PrivateKey::from_openssh(text.trim()).context("目标的私钥格式不支持")?;
    if key.is_encrypted() {
        let saved = dial.secrets.get(&target.id).cloned();
        let passphrase =
            answers::known(dial.conn, &target.id, saved).context("目标的私钥口令没存")?;
        let passphrase = dial
            .native
            .reveal_text(passphrase)
            .map_err(|why| anyhow!(why))?;
        key = key
            .decrypt(passphrase.as_bytes())
            .map_err(|_| anyhow!("目标的私钥口令不对"))?;
    }
    match key.algorithm() {
        Algorithm::Ed25519 | Algorithm::Ecdsa { .. } => Ok(key),
        other => bail!("目标的密钥是 {other}"),
    }
}

/// 这台的 ssh 连目标时用的地址、端口、用户名和 known_hosts。
#[derive(Debug, Default, PartialEq)]
struct Peer {
    host: String,
    port: String,
    user: String,
    /// known_hosts 里记的名字
    alias: Option<String>,
    files: Vec<String>,
}

/// `ssh -G`：照这台的 ssh 配置解析目标（别名、默认用户名、端口）。
fn resolve(destination: &str) -> Result<Peer> {
    let mut cmd = Command::new(ssh::program());
    cmd.args(["-G", "--", destination])
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    ssh::no_window(&mut cmd);
    let out = cmd.output().context("无法运行 ssh -G")?;
    if !out.status.success() {
        bail!("ssh -G 失败");
    }
    let peer = parse_config(&String::from_utf8_lossy(&out.stdout));
    if peer.host.is_empty() || peer.user.is_empty() {
        bail!("ssh -G 没给出地址、用户名");
    }
    Ok(peer)
}

fn parse_config(text: &str) -> Peer {
    let mut peer = Peer {
        port: "22".to_string(),
        ..Peer::default()
    };
    for line in text.lines() {
        let Some((key, value)) = line.trim().split_once(' ') else {
            continue;
        };
        let value = value.trim();
        match key.to_ascii_lowercase().as_str() {
            "hostname" => peer.host = value.to_string(),
            "port" => peer.port = value.to_string(),
            "user" => peer.user = value.to_string(),
            "hostkeyalias" if value != "none" => peer.alias = Some(value.to_string()),
            "userknownhostsfile" | "globalknownhostsfile" => {
                peer.files
                    .extend(value.split_whitespace().map(str::to_string));
            }
            _ => {}
        }
    }
    peer
}

/// known_hosts 里目标的、能核对签名的主机密钥（`类型 base64`，不重复）。
fn known_keys(peer: &Peer) -> Vec<String> {
    let name = peer.alias.clone().unwrap_or_else(|| peer.host.clone());
    let name = match peer.port.as_str() {
        "22" => name,
        port => format!("[{name}]:{port}"),
    };
    let mut keys: Vec<String> = Vec::new();
    for file in &peer.files {
        let path = expand(file);
        if !path.is_file() {
            continue;
        }
        let mut cmd = Command::new(crate::sshx::keys::keygen());
        cmd.arg("-F")
            .arg(&name)
            .arg("-f")
            .arg(&path)
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        ssh::no_window(&mut cmd);
        let Ok(out) = cmd.output() else { continue };
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if let Some(key) = known_line(line)
                && !keys.contains(&key)
            {
                keys.push(key);
            }
        }
    }
    keys.sort_by_key(|key| !key.starts_with("ssh-ed25519"));
    keys
}

/// `ssh-keygen -F` 输出的一行里的主机密钥：注释、带标记的（`@revoked`、`@cert-authority`）、认不了
/// 签名的类型都不要。
fn known_line(line: &str) -> Option<String> {
    let mut fields = line.split_whitespace();
    let pattern = fields.next()?;
    if pattern.starts_with(['#', '@']) {
        return None;
    }
    let (kind, blob) = (fields.next()?, fields.next()?);
    HOST_KEYS.contains(&kind).then(|| format!("{kind} {blob}"))
}

/// `~/`、`%d/` 开头的换成主目录。
fn expand(file: &str) -> PathBuf {
    let home = PathBuf::from(fr_core::dir::home());
    match file.strip_prefix("~/").or_else(|| file.strip_prefix("%d/")) {
        Some(rest) => home.join(rest),
        None => PathBuf::from(file),
    }
}

/// 在来源上跑 scp，等它传完。外层的 Err 是这边出了错（取消、连目标的连接断了），里层的 Err 是直传
/// 不成（原因），改中转。
fn run(
    dial: &Dial,
    plan: &Plan,
    ready: &Ready,
    temp: &str,
    dst: &mut Client,
    job: &Job,
    report: &mut dyn FnMut(&str, u32, u64),
) -> Result<Result<(), String>> {
    let served = match Served::start(dial, ready.gate.clone()) {
        Ok(served) => served,
        Err(err) => return Ok(Err(format!("{err:#}"))),
    };
    let remote = script(plan, ready, temp);
    let (mut cmd, tags) = match command(dial, plan.from, &remote, &served.path) {
        Ok(built) => built,
        Err(err) => return Ok(Err(format!("{err:#}"))),
    };
    let forget = |tags: &[String]| tags.iter().for_each(|tag| answers::forget(tag));
    let log = match crate::sshx::log_path(&dial.run) {
        Ok(log) => log,
        Err(err) => {
            forget(&tags);
            return Ok(Err(format!("{err:#}")));
        }
    };
    let spawned = crate::sshx::open_log(&log, false)
        .and_then(|file| Ok((file.try_clone()?, file)))
        .and_then(|(out, err)| {
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::from(out))
                .stderr(Stdio::from(err));
            ssh::no_window(&mut cmd);
            Tree::spawn(&mut cmd)
        });
    let (tree, pipes) = match spawned {
        Ok(spawned) => spawned,
        Err(err) => {
            forget(&tags);
            let _ = std::fs::remove_file(&log);
            return Ok(Err(err.to_string()));
        }
    };
    // 标准输入留着不写：关了 ssh 会当输入结束
    let stdin = pipes.stdin;
    job.killers.locked().push(tree.killer());
    let (done, waited) = mpsc::channel();
    let waiting = tree.clone();
    std::thread::spawn(move || {
        let _ = done.send(waiting.wait());
    });
    let mut killed = false;
    let status = loop {
        match waited.recv_timeout(POLL) {
            Ok(status) => break status,
            Err(mpsc::RecvTimeoutError::Disconnected) => break Err(std::io::Error::other("")),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if job.cancelled() {
            if !killed {
                tree.killer().kill();
                killed = true;
            }
            continue;
        }
        let (file, files, bytes) = measure(dst, temp, plan);
        report(&file, files, bytes);
    };
    drop(stdin);
    forget(&tags);
    let said = std::fs::read(&log)
        .map(|bytes| tail(&String::from_utf8_lossy(&bytes)))
        .unwrap_or_default();
    let _ = std::fs::remove_file(&log);
    drop(served);
    job.check()?;
    let code = status.ok().and_then(|status| status.code());
    match code {
        Some(0) => Ok(Ok(())),
        Some(UNSUPPORTED) => Ok(Err("来源的 ssh 低于 8.9 或没有 scp".to_string())),
        code => Ok(Err(format!("退出码 {code:?}：{said}"))),
    }
}

/// 连来源的 ssh：带着 pty（这台断开时来源上的 scp 随之结束），转发自己的代理。
fn command(dial: &Dial, from: &str, remote: &str, agent: &str) -> Result<(Command, Vec<String>)> {
    let (cmd, tags) = crate::sshx::command(dial, (from, remote), true)?;
    let mut out = Command::new(cmd.get_program());
    for arg in cmd.get_args() {
        if arg == "-T" {
            continue;
        }
        if arg == "--" {
            let agent = format!("IdentityAgent=\"{agent}\"");
            out.args(["-tt", "-A", "-o", &agent]);
        }
        out.arg(arg);
    }
    for (name, value) in cmd.get_envs() {
        match value {
            Some(value) => out.env(name, value),
            None => out.env_remove(name),
        };
    }
    Ok((out, tags))
}

/// 来源上跑的：认 ssh 的版本、有没有 scp，目标的主机密钥写进临时的 known_hosts，scp 传过去。写成
/// 一行（csh 的引号里不能换行），交给 sh。
fn script(plan: &Plan, ready: &Ready, temp: &str) -> String {
    let peer = &ready.peer;
    let lines: Vec<String> = (ready.known.iter())
        .map(|key| quote(&format!("{ALIAS} {key}")))
        .collect();
    let mut kinds: Vec<&str> = (ready.known.iter())
        .filter_map(|key| key.split(' ').next())
        .collect();
    kinds.dedup();
    let host = match peer.host.contains(':') {
        true => format!("[{}]", peer.host),
        false => peer.host.clone(),
    };
    let options = [
        "BatchMode=yes".to_string(),
        "LogLevel=ERROR".to_string(),
        "StrictHostKeyChecking=yes".to_string(),
        "GlobalKnownHostsFile=/dev/null".to_string(),
        format!("HostKeyAlias={ALIAS}"),
        "CheckHostIP=no".to_string(),
        "UpdateHostKeys=no".to_string(),
        format!("HostKeyAlgorithms={}", kinds.join(",")),
        "PreferredAuthentications=publickey".to_string(),
        "IdentitiesOnly=yes".to_string(),
        "ForwardAgent=no".to_string(),
        "ConnectTimeout=15".to_string(),
        "ServerAliveInterval=15".to_string(),
        format!("User={}", peer.user),
    ];
    let options: Vec<String> = (options.iter())
        .map(|option| format!("-o {}", quote(option)))
        .collect();
    let recursive = if plan.dir { " -r" } else { "" };
    let steps = [
        "v=$(ssh -V 2>&1)".to_string(),
        format!(
            "case $v in OpenSSH_[0-7].*|OpenSSH_8.[0-8]*) exit {UNSUPPORTED};; OpenSSH_8.9*) s=-s;; \
             OpenSSH_*) s=;; *) exit {UNSUPPORTED};; esac"
        ),
        format!("command -v scp >/dev/null 2>&1 || exit {UNSUPPORTED}"),
        "umask 077".to_string(),
        format!("f=$(mktemp \"${{TMPDIR:-/tmp}}/kuai.XXXXXX\") || exit {UNSUPPORTED}"),
        "trap 'rm -f \"$f\" \"$f.pub\"' EXIT".to_string(),
        "trap 'exit 129' HUP INT TERM".to_string(),
        format!(
            "printf '%s\\n' {} >\"$f\" || exit {UNSUPPORTED}",
            lines.join(" ")
        ),
        format!(
            "printf '%s\\n' {} >\"$f.pub\" || exit {UNSUPPORTED}",
            quote(&ready.public)
        ),
        format!(
            "scp $s -p{recursive} -F /dev/null {} -o \"UserKnownHostsFile=$f\" \
             -o \"IdentityFile=$f.pub\" -P {} -- {} {}",
            options.join(" "),
            quote(&peer.port),
            quote(plan.source),
            quote(&format!("{host}:{temp}")),
        ),
    ];
    format!("sh -c {}", quote(&steps.join("; ")))
}

/// 单引号括起来（sh、fish、csh 都认）。
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// 目标那边传到哪了：正在传的文件、传完几个、多少字节。看不了的算 0。
fn measure(dst: &mut Client, temp: &str, plan: &Plan) -> (String, u32, u64) {
    if !plan.dir {
        let size = (dst.stat(temp, false).ok().flatten())
            .and_then(|attrs| attrs.size)
            .unwrap_or(0);
        return (String::new(), 0, size.min(plan.total));
    }
    let sizes: HashMap<&str, u64> = (plan.items.iter())
        .filter(|item| !item.entry.dir)
        .map(|item| (item.rel.as_str(), item.entry.size))
        .collect();
    let mut found: Vec<(String, u64)> = Vec::new();
    let mut dirs = vec![String::new()];
    while let Some(rel) = dirs.pop() {
        let path = match rel.is_empty() {
            true => temp.to_string(),
            false => join(temp, &rel),
        };
        let Ok(entries) = dst.list(&path) else {
            continue;
        };
        for entry in entries {
            let child = match rel.is_empty() {
                true => entry.name.clone(),
                false => join(&rel, &entry.name),
            };
            match entry.dir && !entry.link {
                true => dirs.push(child),
                false => found.push((child, entry.size)),
            }
        }
    }
    let (mut files, mut bytes, mut current) = (0u32, 0u64, String::new());
    for (rel, size) in found {
        let Some(&want) = sizes.get(rel.as_str()) else {
            continue;
        };
        bytes += size.min(want);
        match size >= want {
            true => files += 1,
            false => current = rel,
        }
    }
    (current, files, bytes.min(plan.total))
}

/// 删掉临时名（没传完的）。来源上的 scp 可能还没停：隔一会儿再看一次。
fn clear(dst: &mut Client, temp: &str) {
    for pause in [Duration::ZERO, Duration::from_millis(500)] {
        std::thread::sleep(pause);
        if dst.broken {
            return;
        }
        if let Ok(Some(_)) = dst.stat(temp, false) {
            let _ = dst.remove(temp);
        }
    }
}

/// 日志里最后几行：不要 scp 的进度条（用回车覆盖，按回车也分行）、这台的 ssh 自己的收尾。
fn tail(text: &str) -> String {
    const NOISE: [&str; 5] = [
        "Transferred:",
        "Bytes per second:",
        "Connection to ",
        "Authenticated to ",
        "debug",
    ];
    let lines: Vec<&str> = (text.split(['\r', '\n']))
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.contains('%'))
        .filter(|line| !NOISE.iter().any(|noise| line.starts_with(noise)))
        .collect();
    lines[lines.len().saturating_sub(3)..].join(" / ")
}

fn note(plan: &Plan, reason: &str) {
    crate::daemon::log(&format!(
        "{} -> {} switched to relay: {reason}",
        plan.from, plan.to
    ));
}

/// 开着的代理：放掉时关上。
struct Served {
    /// 给 ssh 的 `IdentityAgent`
    path: String,
    stop: Arc<AtomicBool>,
    #[cfg(unix)]
    socket: PathBuf,
}

impl Served {
    #[cfg(unix)]
    fn start(dial: &Dial, gate: Arc<Gate>) -> Result<Served> {
        use std::os::unix::fs::PermissionsExt as _;
        use std::os::unix::net::UnixListener;
        let socket = dial.run.join(format!(
            "agent-{}-{}.sock",
            std::process::id(),
            super::tag()
        ));
        std::fs::create_dir_all(&dial.run)?;
        let listener = UnixListener::bind(&socket).context(tr("操作失败"))?;
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stopped.load(Ordering::SeqCst) {
                    return;
                }
                let (Ok(mut stream), gate) = (stream, gate.clone()) else {
                    continue;
                };
                std::thread::spawn(move || agent::serve(&mut stream, &gate));
            }
        });
        Ok(Served {
            path: socket.to_string_lossy().into_owned(),
            stop,
            socket,
        })
    }

    #[cfg(windows)]
    fn start(_dial: &Dial, gate: Arc<Gate>) -> Result<Served> {
        let name = format!(
            r"\\.\pipe\kuai-agent-{}-{}",
            std::process::id(),
            super::tag()
        );
        let mut listener = crate::pipe::Listener::bind(&name).context(tr("操作失败"))?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        std::thread::spawn(move || {
            loop {
                let pipe = listener.accept();
                if stopped.load(Ordering::SeqCst) {
                    return;
                }
                let (Ok(mut pipe), gate) = (pipe, gate.clone()) else {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                };
                std::thread::spawn(move || agent::serve(&mut pipe, &gate));
            }
        });
        // ssh 的配置里反斜杠是转义：用正斜杠
        Ok(Served {
            path: name.replace('\\', "/"),
            stop,
        })
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // 连一下，等着的 accept 才返回
        #[cfg(unix)]
        {
            let _ = std::os::unix::net::UnixStream::connect(&self.socket);
            let _ = std::fs::remove_file(&self.socket);
        }
        #[cfg(windows)]
        {
            let name = self.path.replace('/', "\\");
            let _ = crate::pipe::connect(&name, Duration::from_millis(200));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready(known: &[&str]) -> Ready {
        let key = PrivateKey::new(
            ssh_key::private::KeypairData::Ed25519(ssh_key::private::Ed25519Keypair::from_seed(
                &[7; 32],
            )),
            "",
        )
        .unwrap();
        Ready {
            gate: Arc::new(Gate::new(key, Vec::new(), "ops").unwrap()),
            peer: Peer {
                host: "10.0.0.5".into(),
                port: "2222".into(),
                user: "ops".into(),
                ..Peer::default()
            },
            known: known.iter().map(|key| key.to_string()).collect(),
            public: "ssh-ed25519 CCCC".into(),
        }
    }

    #[test]
    fn 解析_ssh_g_的输出() {
        let text = "user ops\nhostname 10.0.0.5\nport 2222\nhostkeyalias none\n\
                    userknownhostsfile ~/.ssh/known_hosts ~/.ssh/known_hosts2\n\
                    globalknownhostsfile /etc/ssh/ssh_known_hosts\n";
        let peer = parse_config(text);
        assert_eq!(
            (peer.host.as_str(), peer.port.as_str()),
            ("10.0.0.5", "2222")
        );
        assert_eq!((peer.user.as_str(), peer.alias), ("ops", None));
        assert_eq!(peer.files.len(), 3);
    }

    #[test]
    fn 主机密钥只要认得了签名的() {
        assert_eq!(
            known_line("|1|abc=|def= ssh-ed25519 AAAA").as_deref(),
            Some("ssh-ed25519 AAAA")
        );
        assert_eq!(known_line("[h]:2222 ssh-rsa AAAA"), None);
        assert_eq!(known_line("@revoked h ssh-ed25519 AAAA"), None);
        assert_eq!(known_line("# Host h found: line 3"), None);
    }

    #[test]
    fn 来源上的脚本_路径和名字都括起来() {
        let plan = Plan {
            from: "a",
            to: "b",
            source: "/srv/it's here",
            target: "/data/x",
            dir: true,
            items: &[],
            total: 0,
        };
        let ready = ready(&["ssh-ed25519 AAAA", "ecdsa-sha2-nistp256 BBBB"]);
        let text = script(&plan, &ready, "/data/x.t.kuaipart");
        assert!(text.starts_with("sh -c '"));
        assert!(!text.contains('\n'));
        // 外层引号里的单引号写成 '\''，里层的再套一层
        assert!(text.contains(r#"/srv/it'\''\'\'''\''s here"#));
        assert!(text.contains("HostKeyAlgorithms=ssh-ed25519,ecdsa-sha2-nistp256"));
        assert!(text.contains(" -p -r -F /dev/null "));
        assert!(text.contains("10.0.0.5:/data/x.t.kuaipart"));
    }

    #[test]
    fn 日志只留最后几句_不要进度条() {
        let log = "Host key verification failed.\r\na.txt  10%  1MB\rscp: /t: Permission denied\r\n\
                   Connection to h closed.\r\nTransferred: sent 3508, received 3640 bytes\r\n";
        assert_eq!(
            tail(log),
            "Host key verification failed. / scp: /t: Permission denied"
        );
    }
}
