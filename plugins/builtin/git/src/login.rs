//! 登录托管平台：没填令牌的用平台自己的命令行工具（`gh`、`glab`）在这台主机上的登录。两家报的错也在这里。

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use fr_core::form::Values;
use fr_plugin::program::{self, How, Why};
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::Reply;
use serde_json::Value;

/// 从命令行工具取来的登录留多久
const KEPT: Duration = Duration::from_secs(5 * 60);

/// 填的一格，去掉两头的空白；没填是空的。
pub fn filled<'a>(values: &'a Values, id: &str) -> &'a str {
    (values.get(id).and_then(Value::as_str))
        .unwrap_or_default()
        .trim()
}

pub struct Logins {
    /// 平台的名字：GitHub
    name: &'static str,
    program: &'static str,
    /// 打出令牌的参数，后面接主机名
    args: &'static [&'static str],
    /// 主机名 → 令牌、什么时候取的
    kept: Mutex<HashMap<String, (String, Instant)>>,
    /// 照它找命令：测试里不碰这台主机上装着的
    #[cfg(test)]
    path: String,
}

impl Logins {
    pub fn new(name: &'static str, program: &'static str, args: &'static [&'static str]) -> Logins {
        Logins {
            name,
            program,
            args,
            kept: Mutex::default(),
            #[cfg(test)]
            path: String::new(),
        }
    }

    #[cfg(test)]
    pub fn at(self, path: String) -> Logins {
        Logins { path, ..self }
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, HashMap<String, (String, Instant)>> {
        self.kept.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 命令行工具在 `host` 上的登录；没装、没登录是 None，不记着：人这就去登录。
    pub fn get(&self, host: &str) -> Reply<Option<String>> {
        if let Some((token, at)) = self.kept().get(host)
            && at.elapsed() < KEPT
        {
            return Ok(Some(token.clone()));
        }
        let args: Vec<&str> = self.args.iter().copied().chain([host]).collect();
        let how = How::default();
        #[cfg(test)]
        let env = [("PATH", self.path.as_str())];
        #[cfg(test)]
        let how = How { env: &env, ..how };
        let ran = match program::run(self.program, &args, how) {
            Ok(ran) => ran,
            Err(err) if err.why == Why::Missing => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let token = String::from_utf8_lossy(&ran.stdout).trim().to_string();
        if ran.code != 0 || token.is_empty() {
            return Ok(None);
        }
        self.kept()
            .insert(host.to_string(), (token.clone(), Instant::now()));
        Ok(Some(token))
    }

    /// 平台不认这个登录了：下次重新取。
    pub fn forget(&self, host: &str) {
        self.kept().remove(host);
    }

    pub fn unset(&self) -> RpcError {
        let name = self.name;
        RpcError::new(
            RpcError::LOGIN,
            format!("未设置令牌，此主机上的 {name} CLI 也未登录"),
        )
        .en(format!(
            "No token set, and {name} CLI on this host is not signed in"
        ))
    }

    /// `host` 答的不是接口的样子。
    pub fn odd(&self, host: &str, status: u16) -> RpcError {
        let name = self.name;
        RpcError::other(format!(
            "{host} 的回答不是 {name} 接口的格式（HTTP {status}），请检查接口地址"
        ))
        .en(format!(
            "{host} did not answer like the {name} API (HTTP {status}). Check the API address"
        ))
    }
}

pub fn expired() -> RpcError {
    RpcError::new(RpcError::LOGIN, "令牌无效或已过期").en("The token is invalid or has expired")
}

pub fn refused(why: &str) -> RpcError {
    RpcError::new(RpcError::DENIED, format!("令牌的权限不足：{why}"))
        .en(format!("The token lacks permission: {why}"))
}
