//! 插件连的主机（[`super::plugged`]）经跳板机：在这台电脑起一个只做转发的 ssh（`-L`），清单里 `tunnel`
//! 写的两个字段换成本机的地址和端口，插件连它。
//!
//! 文件、网页视图的由 kuaid 起（[`super::forward::tunnel`]），断了在原来的端口上自己重连，跟着那条连接
//! 关。终端的由包着插件给的命令的那个程序起（[`run`]）：和终端一起结束，kuaid 升级时不断。

use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use fr_core::connect;
use fr_core::exec::Tree;
use fr_core::form::Kind;
use fr_core::store::Forward;
use fr_core::{ssh, tf};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::forward::{self, SETTLE};
use super::sftp::Dial;
use crate::native::connects::Dial as Plugged;

/// 交给包着命令的那个程序的（[`Spec`]）
pub const SPEC: &str = "KUAI_SSH_TUNNEL";
/// `kuaid --ssh-tether <程序> <参数…>`：起这个程序，标准输入到头了（起它的那个没了）就结束它
pub const TETHER_FLAG: &str = "--ssh-tether";
/// 隔这么久看一次日志
const POLL: Duration = Duration::from_millis(100);

/// 经跳板机的绕道：转发到主机的地址，插件连本机的那一头。
pub struct Detour {
    pub forward: Forward,
    /// 填地址、端口的两个字段
    fields: (String, String),
    /// 端口那个字段是数字
    number: bool,
}

impl Detour {
    /// 挑一个空着的端口，`ready` 里那两个字段换成它。被别的程序占走了就再挑一次。
    pub fn pick(&mut self, ready: &mut Plugged) -> Result<()> {
        self.forward.port = forward::free_port()?;
        let (host, port) = &self.fields;
        ready.values.insert(host.clone(), json!("127.0.0.1"));
        let value = match self.number {
            true => json!(self.forward.port),
            false => json!(self.forward.port.to_string()),
        };
        ready.values.insert(port.clone(), value);
        Ok(())
    }
}

/// 主机 `host`（设置见 [`fr_core::store::Store::resolve`]）经跳板机的怎么绕，端口已经挑好。不经跳板机、
/// 这种连接方式不支持的是 None。
pub fn divert(dial: &Dial, jump: Option<&str>, ready: &mut Plugged) -> Result<Option<Detour>> {
    let way = ready.way();
    let ([host, port], Some(jump)) = (way.tunnel.as_slice(), jump) else {
        return Ok(None);
    };
    dial.store.host_route(jump)?;
    let filled = |id: &str| {
        let label = (ready.offer.fields.iter())
            .find(|field| field.id == id)
            .map_or(id, |field| field.shown());
        (ready.values.get(id).and_then(connect::text))
            .ok_or_else(|| anyhow!(tf!("请填写「{name}」", name = label)))
    };
    let (to, at) = (filled(host)?, filled(port)?);
    let bare = to.trim_start_matches('[').trim_end_matches(']');
    let to = match bare.contains(':') {
        true => format!("[{bare}]"),
        false => bare.to_string(),
    };
    let number = (ready.offer.fields.iter())
        .any(|field| field.id == *port && matches!(field.kind, Kind::Number));
    let mut detour = Detour {
        forward: Forward {
            host: jump.to_string(),
            target: format!("{to}:{at}"),
            ..Forward::default()
        },
        fields: (host.clone(), port.clone()),
        number,
    };
    detour.pick(ready)?;
    Ok(Some(detour))
}

/// 起转发用的 ssh 要的：由包着命令的那个程序起。
#[derive(Debug, Serialize, Deserialize)]
struct Spec {
    /// 程序和参数
    argv: Vec<String>,
    /// 另加的环境变量，None 是去掉
    env: BTreeMap<String, Option<String>>,
    /// 登录上几台才算通
    hops: usize,
}

/// 终端视图的转发怎么起：写进环境变量 [`SPEC`] 的，要登录几台，askpass 的标记。
pub fn spec(dial: &Dial, forward: &Forward) -> Result<(String, usize, Vec<String>)> {
    let (cmd, tags, hops) = forward::command(dial, forward, forward.port, false)?;
    let text = |text: &std::ffi::OsStr| text.to_string_lossy().into_owned();
    let spec = Spec {
        argv: std::iter::once(cmd.get_program())
            .chain(cmd.get_args())
            .map(text)
            .collect(),
        env: cmd
            .get_envs()
            .map(|(name, value)| (text(name), value.map(text)))
            .collect(),
        hops,
    };
    Ok((serde_json::to_string(&spec)?, hops, tags))
}

/// 先把转发开起来，再运行 `cmd`（插件给的命令），等它结束，回退出码。转发没开起来的不运行，回 255，
/// 原因 ssh 已经写进日志。
pub fn run(spec: &str, log: &Path, mut cmd: Command) -> Result<i32> {
    let spec: Spec = serde_json::from_str(spec)?;
    let mut tether = tether(&spec, log)?;
    if !up(&mut tether, log, spec.hops) {
        return Ok(255);
    }
    let mut child = cmd.env_remove(SPEC).spawn()?;
    // Ctrl+C 是给它的，这边不跟着退出
    #[cfg(unix)]
    for signal in [libc::SIGINT, libc::SIGQUIT] {
        unsafe { libc::signal(signal, libc::SIG_IGN) };
    }
    let status = child.wait()?;
    // 标准输入一关，它就结束 ssh
    drop(tether.stdin.take());
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return Ok(128 + signal);
    }
    Ok(status.code().unwrap_or(255))
}

fn tether(spec: &Spec, log: &Path) -> Result<Child> {
    let mut cmd = Command::new(crate::exe()?);
    cmd.arg(TETHER_FLAG)
        .args(&spec.argv)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(super::open_log(log, false)?);
    for (name, value) in &spec.env {
        match value {
            Some(value) => cmd.env(name, value),
            None => cmd.env_remove(name),
        };
    }
    cmd.env_remove(SPEC);
    ssh::no_window(&mut cmd);
    // 终端里的 Ctrl+C 不给它
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    Ok(cmd.spawn()?)
}

/// 等转发开起来；ssh 退出了是 false。
fn up(tether: &mut Child, log: &Path, hops: usize) -> bool {
    let mut since: Option<Instant> = None;
    while since.is_none_or(|since| since.elapsed() < SETTLE) {
        if !matches!(tether.try_wait(), Ok(None)) {
            return false;
        }
        if since.is_none() {
            let text = std::fs::read(log).unwrap_or_default();
            since =
                (ssh::authenticated(&String::from_utf8_lossy(&text)) >= hops).then(Instant::now);
        }
        std::thread::sleep(POLL);
    }
    true
}

/// 见 [`TETHER_FLAG`]。
pub fn hold(program: &[&str]) -> Result<()> {
    let (exe, args) = program.split_first().context("--ssh-tether")?;
    let mut cmd = Command::new(exe);
    cmd.args(args).stdin(Stdio::null());
    ssh::no_window(&mut cmd);
    let tree = match Tree::spawn(&mut cmd) {
        Ok((tree, _)) => tree,
        Err(err) => {
            let reason = match err.kind() {
                std::io::ErrorKind::NotFound => ssh::missing().to_string(),
                _ => format!("{exe}: {err}"),
            };
            eprintln!("{reason}");
            bail!(reason);
        }
    };
    let killer = tree.killer();
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        killer.kill();
    });
    let code = tree.wait().ok().and_then(|status| status.code());
    std::process::exit(code.unwrap_or(255));
}
