//! 不经 ssh 的主机（[`fr_core::store::Reach`]）：怎么进去由插件说（清单的 `[[reach]]`、
//! [`ReachCommand`]）。照它的命令起一个程序，标准输入输出当管子，装、启动、握手和经 ssh 的一样。

use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use fr_core::i18n::tr;
use fr_core::protocol::{ApiError, ErrorCode, HostReach, method as m};
use fr_core::store::Reach;
use fr_plugin::proto::{ReachCommand, ReachOs};
use serde_json::json;

use super::boot::Os;
use super::link::{Link, Streamed};
use super::{Front, Hosts};

/// 问插件一种接入方式怎么进去。第二个参数：没开着的可不可以开起来。
pub type Reacher = Box<dyn Fn(&Reach, bool) -> Result<ReachCommand> + Send + Sync>;

impl Hosts {
    /// 接上插件（建好以后设一次）。
    pub fn set_reacher(&self, reacher: Reacher) {
        let _ = self.reacher.set(reacher);
    }

    /// 怎么进到 `reach`。`wake`：没开着的可不可以开起来。
    pub fn reach(&self, reach: &Reach, wake: bool) -> Result<ReachCommand> {
        let missing = || ApiError::new(ErrorCode::Unsupported, tr("不支持此接入方式"));
        self.reacher.get().ok_or_else(missing)?(reach, wake)
    }
}

/// 在里面运行 `script`（一整行，sh 或 cmd 的写法，见 [`super::boot`]）的命令。
pub fn command(reached: &ReachCommand, script: &str) -> Command {
    let (program, args) = match reached.prefix.split_first() {
        Some((program, args)) => (program.as_str(), args),
        None => ("", &[][..]),
    };
    let mut cmd = Command::new(program);
    cmd.args(args);
    match reached.shell.is_empty() {
        false => cmd.args(&reached.shell),
        // cmd 的那一行经 PowerShell 传：直接给 `cmd /c` 的话，它不照别的程序的规矩去掉引号前的反斜杠
        true if script.starts_with("cmd ") => cmd.args(["powershell", "-NoProfile", "-Command"]),
        true => cmd.args(["sh", "-c"]),
    };
    cmd.arg(script).envs(&reached.env);
    cmd
}

/// 问 `via`（`link` 那头）：它名单里的 `server` 怎么进去。它那边的插件中途问人的转给 `front`。
pub(super) fn ask(
    link: &Arc<Link>,
    front: &Front,
    (via, server): (&str, &str),
) -> Result<HostReach> {
    let params = json!({ "server": server, "wake": !front.quiet });
    let stream = link.stream(m::HOST_REACH, params, front.relay_asker(via))?;
    loop {
        if front.abort.fired() {
            bail!(ApiError::new(ErrorCode::Cancelled, tr("已取消")));
        }
        match stream.next(Duration::from_millis(100)) {
            Ok(Streamed::Chunk(_)) | Err(RecvTimeoutError::Timeout) => {}
            Ok(Streamed::End(told)) => {
                return serde_json::from_value(told?).context(tr("常驻进程返回的结果格式错误"));
            }
            Err(RecvTimeoutError::Disconnected) => {
                bail!(ApiError::new(ErrorCode::Failed, stream.down().message()))
            }
        }
    }
}

pub(super) fn os(reached: &ReachCommand) -> Option<Os> {
    Some(match reached.os? {
        ReachOs::Linux => Os::Linux,
        ReachOs::Windows => Os::Windows,
    })
}

/// 告诉别的 kuaid 的（`host.reach`）。
pub fn told(reached: &ReachCommand) -> HostReach {
    HostReach {
        os: match reached.os {
            Some(ReachOs::Linux) => "linux".into(),
            Some(ReachOs::Windows) => "windows".into(),
            None => String::new(),
        },
        keep: reached.keep,
    }
}

/// [`told`] 说的是什么系统。
pub(super) fn told_os(told: &HostReach) -> Option<Os> {
    match told.os.as_str() {
        "linux" => Some(Os::Linux),
        "windows" => Some(Os::Windows),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 命令是前缀加_shell_加脚本() {
        let line = |reached: &ReachCommand, script: &str| -> Vec<String> {
            let cmd = command(reached, script);
            std::iter::once(cmd.get_program())
                .chain(cmd.get_args())
                .map(|word| word.to_string_lossy().into_owned())
                .collect()
        };
        let mut reached = ReachCommand {
            prefix: ["docker", "exec", "-i", "web"].map(String::from).into(),
            ..ReachCommand::default()
        };
        assert_eq!(
            line(&reached, "sh -c 'x'"),
            ["docker", "exec", "-i", "web", "sh", "-c", "sh -c 'x'"]
        );
        assert_eq!(
            line(&reached, r#"cmd /c "x""#)[4..],
            ["powershell", "-NoProfile", "-Command", r#"cmd /c "x""#]
        );
        reached.shell = ["bash", "-lc"].map(String::from).into();
        assert_eq!(
            line(&reached, "sh -c 'x'")[4..],
            ["bash", "-lc", "sh -c 'x'"]
        );
    }
}
