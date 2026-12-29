//! 远程页的连接：这台电脑的 kuaid 用系统的 ssh 连 `Store` 里的主机。
//!
//! 终端是一个会话，里面跑的是 `ssh -t`，不是 shell（[`plan`]），客户端断开、退出以后连接还在。ssh 的
//! 标准错误不进终端的画面，另接到运行目录的一个日志文件里（[`run`]，各台跳板机的 ssh 也写在这里）：
//! 从里面看登录上了几台、失败时最先报的什么错（[`Link`]）。密码、口令：存着的自动回答一次，别的照旧
//! 问发起的客户端（[`answers`]）。

pub mod agent;
pub mod answers;
pub mod config;
pub mod forward;
pub mod import;
pub mod keys;
pub mod load;
pub mod login;
pub mod phone;
pub mod plugged;
pub mod record;
pub mod route;
pub mod secrets;
pub mod sftp;
pub mod system;
pub mod tunnel;
pub mod vault;

use crate::sync::LockExt as _;
use fr_core::i18n::tr;
use fr_core::tf;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result};
use fr_core::hop::{self, Hop};
use fr_core::protocol::SshBrief;
use fr_core::ssh;
use fr_core::store::{Host, Store};
use serde::{Deserialize, Serialize};

use self::sftp::Dial;
use crate::term::Session;

/// 还没连上时隔这么久看一次日志
const POLL: Duration = Duration::from_millis(150);
/// `kuaid --ssh-run <日志> <程序> <参数…>`：起这个程序，标准错误接到日志文件（见 [`run`]）
pub const RUN_FLAG: &str = "--ssh-run";

/// 起一个 SSH 会话要的：程序和参数、多带的环境变量、记着连到哪一步的 [`Link`]。
pub struct Plan {
    pub program: Vec<String>,
    pub env: Vec<(String, String)>,
    /// 在哪个目录运行；没有是主目录
    pub cwd: Option<String>,
    pub link: Arc<Link>,
}

/// 连 `host` 的 ssh 怎么起。`dir` 是登录后先进的目录（没给用主机设置的），`secrets` 是存着的密码、
/// 口令（按主机 id），`conn` 是发起的客户端（存着
/// 的答不了时问它），`env` 是它那条连接转发过来的 ssh-agent，`helper` 是 kuaid 自己（包着 ssh 起、
/// 转接跳板机，见 [`run`]、[`fr_core::hop`]），`run` 是放日志的目录（[`run_dir`]）。
pub fn plan(
    store: &Store,
    host: &str,
    dir: Option<&str>,
    secrets: &BTreeMap<String, String>,
    conn: u64,
    env: &[(String, String)],
    (helper, run): (&Path, &Path),
) -> Result<Plan> {
    let (target, route) = store.host_route(host)?;
    let askpass_env = fr_core::git::extra_env();
    // 开不了密码转发（见 `Shared::start_askpass`）时不走 askpass：ssh 在终端里自己问
    let askpass = !askpass_env.is_empty();
    let log = log_path(run)?;
    let mut tags: Vec<String> = Vec::new();
    // 第一台由 kuaid 找路（见 [`route`]）
    let first = route.first().unwrap_or(&target);
    let via = (route::routable(&first.destination))
        .then(|| route::proxy_command(helper, &target.id))
        .flatten();
    // 这台主机的登录选项和 askpass 的标记：存着口令的那一次只用公钥（见 `ssh::login_args`）
    let mut login = |server: &Host, forward_agent: bool| {
        let secret = answers::known(conn, &server.id, secrets.get(&server.id).cloned());
        let key_only = secret.is_some() && !server.password_auth;
        let key = vault::key_file(server);
        let tag = answers::register(conn, &server.id, secret, server.password_auth);
        if via.is_none() && server.id == first.id {
            answers::direct(&tag, &server.destination, key.as_deref());
        }
        tags.push(tag.clone());
        let mut args = ssh::login_args(
            key.as_deref(),
            server.password_auth,
            key_only,
            forward_agent,
            true,
        );
        if !askpass {
            // 没有 askpass 可用：密码照 ssh 自己的规矩问（目标主机的在终端里问）
            args.retain(|arg| arg != "NumberOfPasswordPrompts=1");
            if args.last().is_some_and(|arg| arg == "-o") {
                args.pop();
            }
        }
        (args, tag)
    };
    let hops: Vec<Hop> = route
        .iter()
        .enumerate()
        .map(|(index, jump)| {
            let (mut args, tag) = login(jump, false);
            if let (0, Some(via)) = (index, &via) {
                args.extend(["-o".to_string(), format!("ProxyCommand={via}")]);
            }
            args.extend(ssh::STAGE_OPTIONS.iter().map(|item| item.to_string()));
            Hop {
                destination: jump.destination.clone(),
                args,
                tag: Some(tag),
            }
        })
        .collect();
    let (mut args, tag) = login(&target, target.forward_agent);
    let mut program = vec![
        path_text(helper),
        RUN_FLAG.to_string(),
        path_text(&log),
        path_text(&ssh::program()),
    ];
    program.append(&mut args);
    let mut vars = fr_core::askpass::ssh_env(&askpass_env);
    vars.extend(env.iter().cloned());
    vars.push((fr_core::askpass::TAG_ENV.to_string(), tag));
    match (hops.is_empty(), &via) {
        (true, Some(via)) => program.extend(["-o".to_string(), format!("ProxyCommand={via}")]),
        (true, None) => program.extend(["-o".to_string(), "ConnectTimeout=10".to_string()]),
        (false, _) => {}
    }
    if !hops.is_empty() {
        vars.push((hop::HOPS_ENV.to_string(), hop::encode(&hops)));
        let proxy = hop::proxy_command(helper, hops.len() - 1);
        program.extend(["-o".to_string(), format!("ProxyCommand={proxy}")]);
    }
    program.extend(ssh::STAGE_OPTIONS.iter().map(|item| item.to_string()));
    program.push("-t".to_string());
    program.extend(ssh::KEEP_OPTIONS.iter().map(|item| item.to_string()));
    program.extend(["--".to_string(), target.destination.clone()]);
    if let Some(dir) = dir.or(target.start_dir.as_deref()).map(str::trim)
        && !dir.is_empty()
    {
        program.push(enter_dir(dir));
    }
    let link = Arc::new(Link {
        host: target.id.clone(),
        hops: hops.len() as u32 + 1,
        log,
        tags,
        plugged: false,
        open: Mutex::default(),
        state: Mutex::default(),
    });
    route::watch(&link);
    Ok(Plan {
        program,
        env: vars,
        cwd: None,
        link,
    })
}

/// 起不带终端的 ssh：连主机 `host`，在上面执行 `remote`。登录照 `dial`：存着的密码、口令自动回答
/// 一次，没存的问发起的客户端（它答的先记在标记上，登录上了调用的一方 [`answers::confirm`]，之后
/// 再连不用再问）。`quiet`：不许问人，没存的直接失败（存着的照答）。返回的标记用完撤掉
/// （[`answers::forget`]）。
pub fn command(
    dial: &Dial,
    (host, remote): (&str, &str),
    quiet: bool,
) -> Result<(Command, Vec<String>)> {
    build(dial, (host, remote), fr_core::git::extra_env(), quiet)
}

/// 同 [`command`]，连过去起的是子系统 `name`（`sftp`），不是命令；要密码、要确认主机密钥照常问。
pub fn subsystem(dial: &Dial, host: &str, name: &str) -> Result<(Command, Vec<String>)> {
    let (cmd, tags) = command(dial, (host, name), false)?;
    // 一样的参数和环境变量，`--` 前面多一个 `-s`
    let mut sub = Command::new(cmd.get_program());
    for arg in cmd.get_args() {
        if arg == "--" {
            sub.arg("-s");
        }
        sub.arg(arg);
    }
    for (name, value) in cmd.get_envs() {
        match value {
            Some(value) => sub.env(name, value),
            None => sub.env_remove(name),
        };
    }
    Ok((sub, tags))
}

/// 同 [`command`]，不运行命令：标准输入输出接到经 `host` 连过去的 `address`（`ssh -W`）。
pub fn stdio_forward(dial: &Dial, host: &str, address: &str) -> Result<(Command, Vec<String>)> {
    let (cmd, tags) = command(dial, (host, ""), false)?;
    let args: Vec<&std::ffi::OsStr> = cmd.get_args().collect();
    let mut forward = Command::new(cmd.get_program());
    // 最后一个是远程命令（空的），不要
    for arg in &args[..args.len().saturating_sub(1)] {
        if *arg == "--" {
            forward.args(["-W", address]);
        }
        forward.arg(arg);
    }
    for (name, value) in cmd.get_envs() {
        match value {
            Some(value) => forward.env(name, value),
            None => forward.env_remove(name),
        };
    }
    Ok((forward, tags))
}

/// [`command`]，密码转发要的环境变量（`askpass_env`，没开成是空的）由调用的给。
fn build(
    dial: &Dial,
    (host, remote): (&str, &str),
    askpass_env: &[(String, String)],
    quiet: bool,
) -> Result<(Command, Vec<String>)> {
    let (target, route) = dial.store.host_route(host)?;
    let route: Vec<login::Node> = route.iter().map(login::Node::from).collect();
    // 存着的，没有就是这个客户端连着的期间输入过的
    let secret_of = |id: &str| answers::known(dial.conn, id, dial.secrets.get(id).cloned());
    let asker = login::Asker {
        conn: dial.conn,
        request: 0,
        env: &dial.env,
        helper: &dial.helper,
        quiet,
    };
    let nodes = (&login::Node::from(&target), route.as_slice());
    // 第一台由 kuaid 找路（见 [`route`]）
    let first = route
        .first()
        .map_or(&target.destination, |node| &node.destination);
    let via = (route::routable(first))
        .then(|| route::proxy_command(&dial.helper, host))
        .flatten();
    Ok(login::command_via(
        nodes,
        &secret_of,
        &asker,
        askpass_env,
        (remote, via.as_deref()),
    ))
}

/// 连远程页的主机 `host` 现在连到哪、怎么登录（沿路各台的地址、登录方式、私钥、转发代理）：连接
/// 留着复用时拿它对一遍，主机改过就不再复用。
pub fn route_sig(store: &Store, host: &str) -> String {
    // 插件连的：填的那些，和经的跳板机
    if let Some(target) = store.resolved(host).filter(|host| host.connect.is_some()) {
        let jump = (target.jump.as_ref()).map(|jump| route_sig(store, jump));
        return serde_json::json!([target.connect, target.jump, jump]).to_string();
    }
    let Ok((target, route)) = store.host_route(host) else {
        return String::new();
    };
    (route.iter().chain([&target]))
        .map(|node| {
            format!(
                "{}\n{}\n{}\n{}\n{}",
                node.id,
                node.destination,
                node.password_auth,
                node.key.as_deref().unwrap_or_default(),
                node.forward_agent
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// 从 `before` 到 `after`，删掉了的、登录变了的远程页主机（地址、用户名、登录方式、私钥，含分组
/// 带来的；见 [`secrets::binding_of`]）：给它们存的、输入过的密码和口令不再作数。
pub fn changed_logins(before: &Store, after: &Store) -> Vec<String> {
    (before.hosts.iter())
        .map(|host| &host.id)
        .filter(|id| secrets::current(before, id) != secrets::current(after, id))
        .cloned()
        .collect()
}

/// 登录后先进 `dir` 再开登录 shell 的那条远程命令。`~` 开头的留给远程的 shell 展开。Windows 的路径
/// （`C:\work`，SFTP 列出的 `/C:/work` 也是）换成命令提示符的写法：OpenSSH 默认的 shell 是它，
/// 默认改成 PowerShell 的照样能运行。
fn enter_dir(dir: &str) -> String {
    if let Some(path) = windows_path(dir) {
        return format!("cmd /k cd /d \"{path}\"");
    }
    let quote = |text: &str| format!("'{}'", text.replace('\'', r"'\''"));
    let target = match dir.strip_prefix("~/") {
        Some(rest) => format!("~/{}", quote(rest)),
        None if dir == "~" => "~".to_string(),
        None => quote(dir),
    };
    format!("cd {target} && exec \"${{SHELL:-sh}}\" -l")
}

/// `dir` 是 Windows 的路径（带盘符）时，反斜杠写法的它。
fn windows_path(dir: &str) -> Option<String> {
    let dir = dir
        .strip_prefix('/')
        .filter(|rest| rest.get(1..2) == Some(":"))
        .unwrap_or(dir);
    let bytes = dir.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    let rest_ok = bytes.len() == 2 || matches!(bytes[2], b'\\' | b'/');
    (drive && rest_ok && !dir.contains('"')).then(|| dir.replace('/', "\\"))
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

/// 放日志的目录：kuaid 的运行目录。
pub fn run_dir() -> PathBuf {
    crate::dirs::kuai_root().join("run")
}

/// `run` 里一个新的日志文件：先建出来，只有自己能读（里面有主机地址和用户名）。
fn log_path(run: &Path) -> Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    std::fs::create_dir_all(run).with_context(|| tf!("无法创建 {path}", path = run.display()))?;
    let log = run.join(format!(
        "ssh-{}-{}.log",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    open_log(&log, true).with_context(|| tf!("无法写入 {path}", path = log.display()))?;
    Ok(log)
}

/// 打开日志：`fresh` 是新建（清空），不然往后追加。别的程序能同时读。
fn open_log(log: &Path, fresh: bool) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.create(true);
    match fresh {
        true => options.write(true).truncate(true),
        false => options.append(true),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(log)
}

/// 运行目录里不属于 `keep` 的日志：上一个程序没来得及删的，启动时清掉。
pub fn sweep(run: &Path, keep: &[PathBuf]) {
    // 传文件时收在这里的（见 [`sftp`]）
    let _ = std::fs::remove_dir_all(run.join("spool"));
    let Ok(entries) = std::fs::read_dir(run) else {
        return;
    };
    for path in entries.filter_map(|entry| Some(entry.ok()?.path())) {
        let ours = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("ssh-") && name.ends_with(".log"));
        if ours && !keep.contains(&path) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// `kuaid --ssh-run <日志> <程序> <参数…>`：起这个程序（ssh），标准输入输出原样（终端），标准错误接到
/// 日志文件。ssh 自己的日志选项（`-E`）用不了：Windows 自带的 ssh 把那个文件独占着，它还在跑时读不了。
/// 经跳板机时各层的 ssh 继承同一个标准错误，都写在这一个文件里。
///
/// Linux 上原地换成那个程序；Windows 上等它结束，用它的退出码退出。起不来时把原因写进日志。
pub fn run(log: &str, program: &[&str]) -> Result<()> {
    let (exe, args) = program
        .split_first()
        .context(tr("未为 --ssh-run 指定程序"))?;
    let file =
        open_log(Path::new(log), false).with_context(|| tf!("无法写入 {path}", path = log))?;
    let report = file.try_clone();
    let mut cmd = Command::new(exe);
    cmd.args(args).stderr(Stdio::from(file));
    if let Ok(spec) = std::env::var(tunnel::SPEC) {
        std::process::exit(tunnel::run(&spec, Path::new(log), cmd)?);
    }
    let failed = |err: std::io::Error| {
        let is_ssh = (Path::new(exe).file_stem()).is_some_and(|name| name == "ssh");
        let reason = match err.kind() {
            std::io::ErrorKind::NotFound if is_ssh => ssh::missing().to_string(),
            _ => format!("{exe}: {err}"),
        };
        if let Ok(mut report) = report {
            use std::io::Write as _;
            let _ = writeln!(report, "{reason}");
        }
        anyhow::anyhow!(reason)
    };
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        Err(failed(cmd.exec()))
    }
    #[cfg(not(unix))]
    {
        let status = cmd.status().map_err(failed)?;
        std::process::exit(status.code().unwrap_or(255));
    }
}

/// 一条 SSH 连接连到哪一步了。
pub struct Link {
    /// 主机的 id
    host: String,
    /// 一共要登录几台（跳板机和目标主机）
    hops: u32,
    /// 各层 ssh 的标准错误（见 [`run`]）
    log: PathBuf,
    /// askpass 的标记，结束时撤掉
    tags: Vec<String>,
    /// 里面跑的不是 ssh，是插件给的命令（见 [`plugged`]）：有了输出就算连上，标准错误里的原样当原因
    plugged: bool,
    /// 插件那边开着的，结束了就关
    open: Mutex<Option<crate::native::connects::Open>>,
    state: Mutex<LinkState>,
}

#[derive(Default)]
struct LinkState {
    stage: u32,
    connected: bool,
    reason: Option<String>,
    ended: bool,
    /// 登录上目标主机的时刻（1970 年以来的秒数）
    since: Option<u64>,
    /// 「记录输出」开着：输出写进这个文件
    record: Option<record::Recorder>,
    /// 找路：依次试的路径（见 [`route`]）
    route: Vec<fr_core::protocol::PathTry>,
    /// 连上以后经的那台断开了：它的名称
    lost: Option<String>,
    /// 找路有了进展，还没告诉接着的客户端
    dirty: bool,
    /// 插件给的命令写出字来没有
    visible: plugged::Visible,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// 升级换程序时带过去的。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub host: String,
    pub hops: u32,
    pub log: PathBuf,
    pub stage: u32,
    pub connected: bool,
    #[serde(default)]
    pub ended: bool,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub since: Option<u64>,
    /// 正在记录输出的文件
    #[serde(default)]
    pub record: Option<PathBuf>,
    #[serde(default)]
    pub plugged: bool,
}

impl Link {
    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn log(&self) -> &Path {
        &self.log
    }

    pub fn brief(&self) -> SshBrief {
        let state = self.state.locked();
        SshBrief {
            host: self.host.clone(),
            stage: state.stage,
            hops: self.hops,
            connected: state.connected,
            reason: state.reason.clone(),
            since: state.since,
            record: (state.record.as_ref())
                .map(|recorder| recorder.path().to_string_lossy().to_string()),
            route: state.route.clone(),
            lost: state.lost.clone(),
        }
    }

    /// askpass 的标记（找路时认出是哪个会话，见 [`route`]）。
    pub fn tags(&self) -> &[String] {
        &self.tags
    }

    /// 找路有了进展：改连接图，下次 [`Self::refresh`] 时告诉接着的客户端。
    pub fn set_route(&self, change: impl FnOnce(&mut Vec<fr_core::protocol::PathTry>)) {
        let mut state = self.state.locked();
        change(&mut state.route);
        state.dirty = true;
    }

    /// 连上以后经的那台（名称 `name`）断开了。
    pub fn set_lost(&self, name: &str) {
        let mut state = self.state.locked();
        state.lost = Some(name.to_string());
        state.dirty = true;
    }

    /// 程序的一块输出（终端 `cols` 列宽）：「记录输出」开着就写进文件。写不进去（磁盘满了）就停下，
    /// 返回真。
    pub fn output(&self, bytes: &[u8], cols: usize) -> bool {
        let mut state = self.state.locked();
        if self.plugged && !state.connected && state.visible.see(bytes) {
            state.connected = true;
            state.stage = self.hops;
            state.since = Some(now_secs());
            state.dirty = true;
        }
        let Some(recorder) = state.record.as_mut() else {
            return false;
        };
        if recorder.feed(bytes, cols).is_ok() {
            return false;
        }
        state.record = None;
        true
    }

    /// 开、关「记录输出」。`name` 是主机名（起文件名用），`line` 是光标所在的那一行。已经结束的连接
    /// 开不了。
    pub fn set_record(
        &self,
        on: bool,
        name: &str,
        cols: usize,
        line: Option<record::Seed>,
    ) -> Result<()> {
        let mut state = self.state.locked();
        match (on, state.record.take()) {
            (true, None) if !state.ended => {
                let recorder = record::Recorder::start(&record::dir(), name, cols, line)?;
                state.record = Some(recorder);
            }
            // 停下：最后一行没写成告诉开关的客户端（记录已经停了）
            (false, Some(recorder)) => {
                recorder.finish()?;
            }
            (_, kept) => state.record = kept,
        }
        Ok(())
    }

    pub fn connected(&self) -> bool {
        self.state.locked().connected
    }

    fn read_log(&self) -> String {
        std::fs::read(&self.log)
            .map(|bytes| String::from_utf8_lossy(&bytes).to_string())
            .unwrap_or_default()
    }

    /// 读一遍日志：登录上了几台（每台一行，从跳板机到目标主机）。返回变了没有。
    pub fn refresh(&self) -> bool {
        let mut state = self.state.locked();
        let dirty = std::mem::take(&mut state.dirty);
        // 插件连的：日志里只看得出跳板机，连上没有看它写没写出字来
        let logins = self.hops - u32::from(self.plugged);
        if state.connected || state.ended || state.stage >= logins {
            return dirty;
        }
        let stage = (ssh::authenticated(&self.read_log()) as u32).min(logins);
        let changed = dirty || stage != state.stage;
        state.stage = stage;
        if stage == logins {
            if !self.plugged {
                state.connected = true;
                state.since = Some(now_secs());
            }
            // 客户端输入的密码、口令是对的：它连着的期间留着
            answers::confirm(&self.tags);
        }
        changed
    }

    /// ssh 结束了（`code` 是退出码）：定下是怎么断的，日志和 askpass 的标记不留。返回原因：没连上
    /// 的，是最先出问题的那一台报的错；连上以后断的，只有 ssh 自己出错（退出码 255、被杀掉）时才有，
    /// 别的退出码是远程的 shell 的。
    pub fn finish(&self, code: Option<i32>) -> Option<String> {
        self.refresh();
        let mut state = self.state.locked();
        if state.ended {
            return state.reason.clone();
        }
        state.ended = true;
        if let Some(Err(err)) = state.record.take().map(record::Recorder::finish) {
            crate::daemon::log(&format!(
                "Could not write final SSH recording data: {err:#}"
            ));
        }
        drop(self.open.locked().take());
        let lost = match self.plugged {
            true => code != Some(0),
            false => matches!(code, Some(255) | None),
        };
        let logged_in = state.connected || (self.plugged && state.stage + 1 >= self.hops);
        state.reason = match (!state.connected || lost, self.plugged && logged_in) {
            (false, _) => None,
            (true, false) => ssh::failure(&self.read_log()),
            (true, true) => plugged::reason(&self.read_log()),
        };
        let _ = std::fs::remove_file(&self.log);
        if !logged_in {
            answers::reject(&self.tags);
        }
        for tag in &self.tags {
            answers::forget(tag);
        }
        state.reason.clone()
    }

    pub fn kept(&self) -> Kept {
        let state = self.state.locked();
        Kept {
            host: self.host.clone(),
            hops: self.hops,
            log: self.log.clone(),
            stage: state.stage,
            connected: state.connected,
            ended: state.ended,
            reason: state.reason.clone(),
            since: state.since,
            record: (state.record.as_ref()).map(|recorder| recorder.path().to_path_buf()),
            plugged: self.plugged,
        }
    }

    /// 升级换程序后接着记。askpass 的标记是上一个程序的，不带过来。`cols`、`line` 是终端的列数和光标
    /// 所在的那一行：「记录输出」接着往原来的文件里写。
    pub fn adopt(kept: Kept, cols: usize, line: Option<record::Seed>) -> Arc<Link> {
        Arc::new(Link {
            host: kept.host,
            hops: kept.hops.max(1),
            log: kept.log,
            tags: Vec::new(),
            plugged: kept.plugged,
            open: Mutex::default(),
            state: Mutex::new(LinkState {
                stage: kept.stage,
                connected: kept.connected,
                ended: kept.ended,
                reason: kept.reason,
                since: kept.since,
                record: (kept.record)
                    .and_then(|path| record::Recorder::resume(path, cols, line).ok()),
                ..LinkState::default()
            }),
        })
    }
}

/// 盯着一个刚开的 SSH 会话，直到连上或者 ssh 结束：每登录上一台告诉接着的客户端一次，连上目标主机
/// 时调用 `connected`。
pub fn watch(session: Arc<Session>, connected: impl FnOnce(&Arc<Session>) + Send + 'static) {
    let Some(link) = session.ssh.clone() else {
        return;
    };
    if link.connected() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("kuaid-ssh-watch".into())
        .spawn(move || {
            while session.is_alive() {
                if link.refresh() {
                    session.ssh_changed();
                }
                if link.connected() {
                    connected(&session);
                    return;
                }
                std::thread::sleep(POLL);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::store::Op;

    fn host(id: &str, destination: &str) -> Host {
        Host {
            id: id.into(),
            name: id.into(),
            destination: destination.into(),
            ..Host::default()
        }
    }

    #[test]
    fn 登录变了的主机认得出来_留着复用的连接跟着作废() {
        let grouped = |id: &str, destination: &str| Host {
            group: Some("g".into()),
            password_auth: true,
            ..host(id, destination)
        };
        let before = Store {
            hosts: vec![
                grouped("a", "203.0.113.1"),
                host("b", "203.0.113.2"),
                host("c", "203.0.113.3"),
            ],
            groups: vec![fr_core::store::Group {
                id: "g".into(),
                name: "g".into(),
                user: Some("deploy".into()),
                ..Default::default()
            }],
            ..Store::default()
        };
        // a 的分组改了默认用户名；b 只改了备注；c 删了
        let mut after = before.clone();
        after.groups[0].user = Some("root".into());
        after.hosts[1].note = Some("备注".into());
        after.hosts.remove(2);
        assert_eq!(changed_logins(&before, &after), ["a", "c"]);
        assert_ne!(route_sig(&before, "a"), route_sig(&after, "a"));
        assert_eq!(route_sig(&before, "b"), route_sig(&after, "b"));
        // 换了跳板机：登录没变，连接不能复用
        let mut jumped = before.clone();
        jumped.hosts[1].jump = Some("c".into());
        assert!(changed_logins(&before, &jumped).is_empty());
        assert_ne!(route_sig(&before, "b"), route_sig(&jumped, "b"));
    }

    #[test]
    fn 插件连的_改了填的_跳板机的地址_留着的连接也作废() {
        let mut store = Store {
            hosts: vec![host("a", ""), host("b", "203.0.113.2")],
            ..Store::default()
        };
        let connect = fr_core::store::Connect {
            values: [("host".to_string(), "10.0.0.5".into())].into(),
            ..Default::default()
        };
        store.hosts[0].connect = Some(connect);
        store.hosts[0].jump = Some("b".into());
        let before = route_sig(&store, "a");
        store.hosts[0].note = Some("备注".into());
        assert_eq!(route_sig(&store, "a"), before);
        let mut moved = store.clone();
        moved.hosts[1].destination = "203.0.113.3".into();
        assert_ne!(route_sig(&moved, "a"), before);
        let connect = store.hosts[0].connect.as_mut().unwrap();
        connect.values.insert("host".into(), "10.0.0.6".into());
        assert_ne!(route_sig(&store, "a"), before);
    }

    #[test]
    fn 主机改了_各个客户端输入过的密码不再用() {
        let (ask, id) = ("u@h's password: ", "forgotten-host");
        let tag = answers::register(41, id, None, true);
        assert!(matches!(
            answers::reply(&tag, ask),
            Some(answers::Reply::Ask(_))
        ));
        answers::answered(&tag, ask, "pw");
        answers::confirm(std::slice::from_ref(&tag));
        answers::forget(&tag);
        assert_eq!(answers::known(41, id, None), Some("pw".to_string()));
        answers::forget_hosts(&[id.to_string()]);
        assert_eq!(answers::known(41, id, None), None);
    }

    fn args(cmd: &Command) -> Vec<String> {
        cmd.get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    fn env_of(cmd: &Command, name: &str) -> Option<String> {
        cmd.get_envs()
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| value.map(|value| value.to_string_lossy().into_owned()))
    }

    #[test]
    fn 选了密钥的_连接时把保存的私钥交给_ssh() {
        let dir = std::env::temp_dir().join(format!("kuaid-plan-key-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let key = fr_core::store::Key {
            id: "k1".into(),
            public: "ssh-ed25519 AAAA".into(),
            ..Default::default()
        };
        vault::write(&dir, &key, "private\n").unwrap();
        vault::set_test_dir(Some(dir.clone()));
        let mut web = host("web", "root@web");
        web.key = Some("k1".into());
        // 分组、默认都没有的：ssh 照它默认的试
        let plain = host("db", "root@db");
        let mut store = Store::default();
        let ops = [
            Op::PutKey { key },
            Op::PutHost { host: web },
            Op::PutHost { host: plain },
        ];
        store.apply(&ops, false).unwrap();
        let dial = Dial {
            store,
            secrets: BTreeMap::new(),
            conn: 7,
            env: Vec::new(),
            helper: PathBuf::from("/home/me/.kuai/1.40.0-abc/kuaid"),
            run: PathBuf::from("."),
            native: Default::default(),
        };
        let askpass = vec![("SSH_ASKPASS".to_string(), "kuaid".to_string())];
        let file = vault::file_of(&dir, "k1").unwrap();
        let file = file.to_string_lossy().into_owned();
        let (cmd, tags) = build(&dial, ("web", "true"), &askpass, false).unwrap();
        let list = args(&cmd);
        let at = list.iter().position(|arg| *arg == "-i").expect("-i");
        assert_eq!(list[at + 1], file);
        assert!(list.contains(&"IdentitiesOnly=yes".into()));
        tags.iter().for_each(|tag| answers::forget(tag));
        let (cmd, tags) = build(&dial, ("db", "true"), &askpass, false).unwrap();
        assert!(!args(&cmd).contains(&"-i".into()));
        tags.iter().for_each(|tag| answers::forget(tag));
        vault::set_test_dir(None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 不带终端的命令_存着的密码自动回答_不许问人时也答但不问() {
        let askpass = vec![("SSH_ASKPASS".to_string(), "kuaid".to_string())];
        let password = "u@h's password: ";
        // 目标主机用密码登录、经跳板机；跳板机用私钥
        let mut web = host("web", "ssh://root@web:2222");
        web.password_auth = true;
        web.jump = Some("bastion".into());
        let mut bastion = host("bastion", "ssh://root@bastion:2222");
        bastion.key = Some("k-bastion".into());
        let mut store = Store::default();
        let ops = [Op::PutHost { host: bastion }, Op::PutHost { host: web }];
        store.apply(&ops, false).unwrap();
        let dial = |host: &str, secret: &str| Dial {
            store: store.clone(),
            secrets: BTreeMap::from([(host.to_string(), secret.to_string())]),
            conn: 7,
            env: vec![(fr_core::askpass::TAG_ENV.to_string(), "c7".to_string())],
            helper: PathBuf::from("/home/me/.kuai/1.40.0-abc/kuaid"),
            run: PathBuf::from("."),
            native: Default::default(),
        };
        // 目标主机存着密码，跳板机没存
        let saved = dial("web", "pw");
        let (cmd, tags) = build(&saved, ("web", "true"), &askpass, false).unwrap();
        let tag = env_of(&cmd, fr_core::askpass::TAG_ENV).unwrap();
        // 跳板机的在前，目标的在后
        assert_eq!(tags.len(), 2);
        assert_eq!(tags[1], tag);
        let list = args(&cmd);
        assert!(!list.contains(&"BatchMode=yes".into()));
        assert_eq!(
            list[list.len() - 3..],
            ["--", "ssh://root@web:2222", "true"]
        );
        // 没存密码的跳板机也另起标记：问发起的客户端（它答的先记在标记上）
        let hops = env_of(&cmd, hop::HOPS_ENV).unwrap();
        assert!(hops.contains(&format!("\"tag\":\"{}\"", tags[0])), "{hops}");
        let asks = |host: &str, retry: bool| {
            Some(answers::Reply::Ask(answers::Asked::new(7, 0, host, retry)))
        };
        assert_eq!(answers::reply(&tags[0], password), asks("bastion", false));
        answers::forget(&tags[0]);
        assert_eq!(
            answers::reply(&tag, password),
            Some(answers::Reply::Saved("pw".into()))
        );
        // 答错了再问、主机密钥：问发起的客户端
        assert_eq!(answers::reply(&tag, password), asks("web", true));
        answers::forget(&tag);

        // 不许问人：存着的照答，别的不答；没存密码的跳板机直接失败（用客户端的标记，不问）
        let (cmd, tags) = build(&saved, ("web", "true"), &askpass, true).unwrap();
        let tag = env_of(&cmd, fr_core::askpass::TAG_ENV).unwrap();
        assert_eq!(tags, std::slice::from_ref(&tag));
        assert!(!args(&cmd).contains(&"BatchMode=yes".into()));
        let hops = env_of(&cmd, hop::HOPS_ENV).unwrap();
        assert!(hops.contains("BatchMode=yes"), "{hops}");
        assert_eq!(
            answers::reply(&tag, "… (yes/no/[fingerprint])? "),
            Some(answers::Reply::Refuse)
        );
        assert_eq!(
            answers::reply(&tag, password),
            Some(answers::Reply::Saved("pw".into()))
        );
        answers::forget(&tag);
        assert_eq!(answers::reply(&tag, password), None);

        // 存着私钥口令的：自动回答的那一次只用公钥
        let phrase = dial("bastion", "phrase");
        let (cmd, tags) = build(&phrase, ("bastion", "true"), &askpass, false).unwrap();
        assert!(args(&cmd).contains(&"PreferredAuthentications=publickey".into()));
        tags.iter().for_each(|tag| answers::forget(tag));

        // 子系统：`--` 前面多一个 `-s`，别的一样
        let (sub, tags) = subsystem(&saved, "web", "sftp").unwrap();
        let list = args(&sub);
        let tail = ["-s", "--", "ssh://root@web:2222", "sftp"];
        assert_eq!(list[list.len() - 4..], tail);
        tags.iter().for_each(|tag| answers::forget(tag));
        // 管理的主机不在这张表里：连不了
        assert!(command(&saved, ("s1", "true"), false).is_err());
    }

    fn has(program: &[String], what: &str) -> bool {
        program.iter().any(|arg| arg == what)
    }

    /// 测试放日志的目录。
    fn run_in(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fr-sshx-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    const OK: &str = "Authenticated to 203.0.113.10 ([203.0.113.10]:22) using \"publickey\".\n";

    #[test]
    fn 直接连的主机_包着起_带初始目录() {
        let run = run_in("direct");
        let mut store = Store::default();
        let mut web = host("web", "deploy@203.0.113.10");
        web.start_dir = Some("~/app's".into());
        web.forward_agent = true;
        store.apply(&[Op::PutHost { host: web }], false).unwrap();
        let secrets = BTreeMap::new();
        let places = (Path::new("/k/kuaid"), run.as_path());
        let plan = plan(&store, "web", None, &secrets, 7, &[], places).unwrap();
        let program = &plan.program;
        // kuaid 包着起 ssh，标准错误接到日志
        assert_eq!(program[..2], ["/k/kuaid", RUN_FLAG]);
        let log = PathBuf::from(&program[2]);
        assert!(log.starts_with(&run) && log.exists());
        assert_eq!(program[3], path_text(&ssh::program()));
        assert!(has(program, "-t") && has(program, "-A") && !has(program, "-E"));
        assert!(has(program, "LogLevel=VERBOSE"));
        // 第一台由 kuaid 找路：不另设连接超时
        let via = r#"ProxyCommand="/k/kuaid" --ssh-via web %h %p"#;
        assert!(
            has(program, via) && !has(program, "ConnectTimeout=10"),
            "{program:?}"
        );
        let at = program.iter().position(|arg| arg == "--").unwrap();
        assert_eq!(program[at + 1], "deploy@203.0.113.10");
        assert_eq!(
            program[at + 2],
            r#"cd ~/'app'\''s' && exec "${SHELL:-sh}" -l"#
        );
        // 标记登记在发起的客户端名下，没存密码：问它
        let tag = &plan
            .env
            .iter()
            .find(|(key, _)| key == fr_core::askpass::TAG_ENV)
            .unwrap()
            .1;
        let ask = "deploy@203.0.113.10's password: ";
        assert!(matches!(
            answers::reply(tag, ask),
            Some(answers::Reply::Ask(asked)) if asked.conn == 7 && !asked.retry
        ));
        let brief = plan.link.brief();
        assert_eq!((brief.hops, brief.stage, brief.connected), (1, 0, false));
        // 没起来就结束：标记撤掉，日志不留
        plan.link.finish(None);
        assert!(answers::reply(tag, ask).is_none());
        assert!(!log.exists());
        let _ = std::fs::remove_dir_all(&run);
    }

    #[test]
    fn 经跳板机_各台各有标记_存着的密码自动回答一次() {
        let run = run_in("jump");
        let mut store = Store::default();
        let mut bastion = host("bastion", "ops@198.51.100.7");
        bastion.password_auth = true;
        let mut db = host("db", "dba@203.0.113.20");
        db.jump = Some("bastion".into());
        db.key = Some("k-db".into());
        store
            .apply(
                &[Op::PutHost { host: bastion }, Op::PutHost { host: db }],
                false,
            )
            .unwrap();
        let secrets = BTreeMap::from([
            ("bastion".to_string(), "pw".to_string()),
            ("db".to_string(), "pp".to_string()),
        ]);
        let places = (Path::new("/k/kuaid"), run.as_path());
        let plan = plan(&store, "db", None, &secrets, 3, &[], places).unwrap();
        assert!(
            plan.program
                .iter()
                .any(|arg| arg == r#"ProxyCommand="/k/kuaid" --ssh-hop 0 %h %p"#)
        );
        // 存着口令的只用公钥
        assert!(has(&plan.program, "PreferredAuthentications=publickey"));
        let hops = plan
            .env
            .iter()
            .find(|(key, _)| key == hop::HOPS_ENV)
            .map(|(_, value)| serde_json::from_str::<serde_json::Value>(value).unwrap())
            .unwrap();
        let jump_tag = hops[0]["tag"].as_str().unwrap().to_string();
        // 跳板机的 ssh 不另写日志：它的标准错误和目标主机的是同一个
        assert!(
            hops[0]["args"]
                .as_array()
                .unwrap()
                .iter()
                .all(|arg| arg != "-E")
        );
        // 跳板机存的是密码：答密码，只答一次，再问就交给客户端
        let ask = "ops@198.51.100.7's password: ";
        assert!(matches!(
            answers::reply(&jump_tag, ask),
            Some(answers::Reply::Saved(secret)) if secret == "pw"
        ));
        assert!(matches!(
            answers::reply(&jump_tag, ask),
            Some(answers::Reply::Ask(asked)) if asked.conn == 3 && asked.retry
        ));
        // 日志里跳板机登录上了、目标没有
        assert_eq!(plan.link.brief().hops, 2);
        let log = plan.link.log().to_path_buf();
        let jumped = "Authenticated to 198.51.100.7 ([198.51.100.7]:22) using \"password\".\n";
        std::fs::write(&log, jumped).unwrap();
        assert!(plan.link.refresh());
        assert_eq!(plan.link.brief().stage, 1);
        assert!(!plan.link.connected());
        // 结束：原因是目标主机报的（跳板机那层跟着断，不算），日志删掉
        let denied = format!(
            "{jumped}dba@203.0.113.20: Permission denied (publickey).\n\
             KUAI-HOP-FAILED 0\nConnection closed by UNKNOWN port 65535\n"
        );
        std::fs::write(&log, denied).unwrap();
        let reason = plan.link.finish(Some(255));
        assert_eq!(
            reason.as_deref(),
            Some("dba@203.0.113.20: Permission denied (publickey).")
        );
        assert!(!log.exists());
        assert_eq!(plan.link.brief().reason, reason);
        let _ = std::fs::remove_dir_all(&run);
    }

    #[test]
    fn 连上以后_只有_ssh_自己出错才有原因() {
        let run = run_in("lost");
        let link = |text: &str| {
            let log = log_path(&run).unwrap();
            std::fs::write(&log, text).unwrap();
            let kept = Kept {
                host: "web".into(),
                hops: 1,
                log,
                stage: 0,
                connected: false,
                ended: false,
                reason: None,
                since: None,
                record: None,
                plugged: false,
            };
            Link::adopt(kept, 80, None)
        };
        let lost = format!("{OK}Timeout, server 203.0.113.10 not responding.\n");
        // 远程的 shell 退出（最后一条命令的退出码）：不是断线
        let exited = link(&format!("{OK}Connection to 203.0.113.10 closed.\n"));
        assert!(exited.refresh() && exited.connected());
        assert_eq!(exited.finish(Some(1)), None);
        let dropped = link(&lost);
        assert_eq!(
            dropped.finish(Some(255)).as_deref(),
            Some("Timeout, server 203.0.113.10 not responding.")
        );
        // 升级换程序后带过去的样子
        let kept = dropped.kept();
        assert!(kept.connected && kept.ended && kept.reason.is_some());
        assert_eq!(Link::adopt(kept.clone(), 80, None).kept(), kept);
        let _ = std::fs::remove_dir_all(&run);
    }

    #[test]
    fn 插件连的_经跳板机_哪一段断的说哪一段的原因() {
        let run = run_in("tunnel");
        let link = |text: &str| {
            let log = log_path(&run).unwrap();
            std::fs::write(&log, text).unwrap();
            let kept = Kept {
                host: "switch".into(),
                hops: 2,
                log,
                stage: 0,
                connected: false,
                ended: false,
                reason: None,
                since: None,
                record: None,
                plugged: true,
            };
            Link::adopt(kept, 80, None)
        };
        let denied = link("ops@203.0.113.10: Permission denied (publickey).\n");
        assert_eq!(
            denied.finish(Some(255)).as_deref(),
            Some("ops@203.0.113.10: Permission denied (publickey).")
        );
        // 登录上跳板机不算连上
        let failed = link(&format!("{OK}无法连接 10.0.0.5:23：连接超时\n"));
        assert!(failed.refresh() && !failed.connected());
        assert_eq!(failed.kept().stage, 1);
        assert_eq!(
            failed.finish(Some(1)).as_deref(),
            Some("无法连接 10.0.0.5:23：连接超时")
        );
        let refused = "channel 2: open failed: connect failed: Connection refused\n";
        let refused = link(&format!(
            "{OK}{refused}无法连接 10.0.0.5:23：连接被对方关闭\n"
        ));
        assert_eq!(
            refused.finish(Some(1)).as_deref(),
            Some("跳板机无法连接该主机：Connection refused")
        );
        let _ = std::fs::remove_dir_all(&run);
    }

    /// 只在 Windows 上测：Linux 上是原地换程序，失败时测试进程自己的标准错误已经改接到日志了。
    #[cfg(windows)]
    #[test]
    fn 包着的程序起不来_原因写进日志() {
        let run = run_in("wrap");
        let log = log_path(&run).unwrap();
        let missing = path_text(&run.join("no-such-program"));
        assert!(super::run(&path_text(&log), &[missing.as_str()]).is_err());
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(!text.trim().is_empty());
        assert_eq!(ssh::failure(&text).as_deref(), Some(text.trim()));
        let _ = std::fs::remove_dir_all(&run);
    }

    #[test]
    fn 上一个程序留下的日志_启动时清掉() {
        let run = run_in("sweep");
        let log = log_path(&run).unwrap();
        // 留着的不动，别的 ssh 日志删掉，不相干的文件不动
        let stale = log_path(&run).unwrap();
        let other = run.join("other.txt");
        std::fs::write(&other, "x").unwrap();
        sweep(&run, std::slice::from_ref(&log));
        assert!(log.exists() && !stale.exists() && other.exists());
        let _ = std::fs::remove_dir_all(&run);
    }

    #[test]
    fn 初始目录_windows_路径用命令提示符的写法() {
        assert_eq!(enter_dir(r"C:\work\app"), r#"cmd /k cd /d "C:\work\app""#);
        assert_eq!(enter_dir("/C:/Users/me"), r#"cmd /k cd /d "C:\Users\me""#);
        assert_eq!(enter_dir("D:"), r#"cmd /k cd /d "D:""#);
        assert_eq!(
            enter_dir("/srv/app"),
            r#"cd '/srv/app' && exec "${SHELL:-sh}" -l"#
        );
        assert_eq!(
            enter_dir("C:abc"),
            r#"cd 'C:abc' && exec "${SHELL:-sh}" -l"#
        );
    }
}
