//! 运行主机上的 git。没人在场：要账号、口令、确认主机密钥的马上失败，不弹窗，也不等。

use std::path::Path;
use std::time::Duration;

use fr_core::exec::{Bounds, Ended, unattended_with};
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Reply, Stop};

/// 输出最多多少字节
const MOST: usize = 64 << 20;

/// 怎么运行。
pub struct How<'a> {
    /// 写进标准输入的
    pub input: Option<&'a str>,
    pub env: &'a [(&'a str, &'a str)],
    pub limit: Duration,
}

impl Default for How<'_> {
    fn default() -> Self {
        How {
            input: None,
            env: &[],
            limit: Duration::from_secs(20),
        }
    }
}

/// 运行完了。
pub struct Said {
    /// 退出码；被别的程序结束的是 -1
    pub code: i32,
    pub out: String,
    pub err: String,
}

impl Said {
    pub fn ok(&self) -> bool {
        self.code == 0
    }
}

/// 在 `dir` 里运行一条 git，不管成不成都回它说的。没装 git、到时间了、kuaid 不等了的报错。
pub fn run(dir: &Path, args: &[&str], how: How) -> Reply<Said> {
    let env: Vec<_> = (how.env.iter())
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();
    let (stop, input) = (Stop::here(), how.input.map(|text| text.as_bytes().to_vec()));
    let bounds = Bounds {
        time: how.limit,
        output: MOST,
        stop: Some(&|| stop.asked()),
    };
    match unattended_with(dir, args, input, &env, bounds) {
        Ok(Ended::Done(out, done)) => Ok(Said {
            code: done.code.unwrap_or(-1),
            out: String::from_utf8_lossy(&out).into_owned(),
            err: done.stderr,
        }),
        Ok(Ended::Enough(_)) => {
            Err(RpcError::other("git 输出的内容过多").en("git printed too much"))
        }
        Ok(Ended::Late) => {
            Err(RpcError::new(RpcError::TIMEOUT, "git 没有响应").en("No response from git"))
        }
        Ok(Ended::Stopped) => Err(RpcError::cancelled()),
        Err(err) if fr_core::git::is_missing(&err) => {
            Err(RpcError::new(RpcError::MISSING, "未找到命令 git").en("Command not found: git"))
        }
        Err(err) => Err(RpcError::other(format!("无法运行 git：{err:#}"))
            .en(format!("Cannot run git: {err:#}"))),
    }
}
