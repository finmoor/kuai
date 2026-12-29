//! 存保密的值的地方：一个名字一段字。SSH 主机的密码（[`crate::sshx::secrets`]）、插件的保密项
//! （[`crate::native`] 的 `secrets`）各用一套名字，存法是同一个。
//!
//! Windows 上（测试实例除外）存在凭据管理器里，由系统按登录用户加密；存不进去的（经 ssh 用密钥登录进来
//! 的会话用不了它、一条超过 2560 字节）存进 `~/.kuai` 下的文件，取的时候两处都看。别的系统、测试实例只用
//! 文件，只有当前用户能读（见 [`crate::private`]）。

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Result;
use fr_core::secrets::Entry;
use serde::{Deserialize, Serialize};

use crate::private;

/// 文件里的一条。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Kept {
    Bound {
        secret: String,
        /// 它对什么作数（SSH 主机的是哪种登录）；不分的是空的
        #[serde(default, skip_serializing_if = "String::is_empty")]
        binding: String,
    },
    /// 2.6 以前的 SSH 密码：没记对哪种登录作数，不用
    Legacy(String),
}

/// 文件里的各条，按名字。
pub type Kepts = BTreeMap<String, Kept>;

/// 一套名字。
#[derive(Debug, Clone, Copy)]
pub struct Keyring {
    /// 凭据管理器里的名字前面加的
    prefix: &'static str,
}

/// 用不用凭据管理器（见上）。
#[cfg(all(windows, not(test)))]
pub fn credman() -> bool {
    !crate::dirs::isolated()
}

#[cfg(not(all(windows, not(test))))]
pub fn credman() -> bool {
    false
}

/// 凭据管理器；别的系统上什么都没有。
#[cfg(windows)]
use fr_core::secrets::credman as cred;

#[cfg(not(windows))]
mod cred {
    use fr_core::secrets::Entry;

    pub fn read(_: &str) -> Result<Vec<Entry>, String> {
        Ok(Vec::new())
    }

    pub fn write(_: &str, _: &str, _: &str, _: &str) -> Result<(), String> {
        Err(String::new())
    }

    pub fn delete(_: &str) -> Result<(), String> {
        Ok(())
    }

    pub fn list(_: &str) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
}

impl Keyring {
    pub const fn new(prefix: &'static str) -> Keyring {
        Keyring { prefix }
    }

    /// 凭据管理器里叫什么。它的名字不分大小写，大写字母写成 `%xx`：`Token`、`token` 是两条。
    fn target(&self, name: &str) -> String {
        let mut out = self.prefix.to_string();
        for c in name.chars() {
            match c == '%' || c.is_uppercase() {
                true => (c.encode_utf8(&mut [0; 4]).bytes())
                    .for_each(|byte| out.push_str(&format!("%{byte:02x}"))),
                false => out.push(c),
            }
        }
        out
    }

    /// 凭据管理器里 `name` 那一条；不用它、没有是空的，读不了是 Err（原因）。
    pub fn stored(&self, name: &str) -> Result<Vec<Entry>, String> {
        match credman() {
            true => cred::read(&self.target(name)),
            false => Ok(Vec::new()),
        }
    }

    /// 存一条：凭据管理器收了就不留在文件里（`all`），不收的放进 `all`。`account` 是给人看的「用户名」一栏。
    /// 返回 `all` 变没变，变了由调用的人写回去。
    pub fn put(
        &self,
        all: &mut Kepts,
        name: &str,
        (account, binding): (&str, &str),
        secret: &str,
    ) -> bool {
        if credman() {
            match cred::write(&self.target(name), account, binding, secret) {
                Ok(()) => return all.remove(name).is_some(),
                Err(err) => crate::daemon::log(&format!(
                    "Could not save {}{name} in Credential Manager, using file storage: {err}",
                    self.prefix
                )),
            }
            // 凭据管理器里原来的那条排在前面：删得掉就删
            let _ = cred::delete(&self.target(name));
        }
        let kept = Kept::Bound {
            secret: secret.to_string(),
            binding: binding.to_string(),
        };
        all.insert(name.to_string(), kept.clone()) != Some(kept)
    }

    /// 删掉凭据管理器里的那条；本来就没有也算成。
    pub fn forget(&self, name: &str) -> Result<()> {
        match credman() {
            true => cred::delete(&self.target(name)).map_err(|err| anyhow::anyhow!("{err}")),
            false => Ok(()),
        }
    }

    /// 凭据管理器里以 `start` 开头的那些名字；读不了是 Err（原因）。
    pub fn names(&self, start: &str) -> Result<Vec<String>, String> {
        if !credman() {
            return Ok(Vec::new());
        }
        let targets = cred::list(&format!("{}*", self.target(start)))?;
        Ok((targets.iter())
            .filter_map(|target| target.strip_prefix(self.prefix))
            .map(fr_core::term_link::percent_decode)
            .collect())
    }

    /// 同 [`Self::names`]，读不了的记进日志，当作没有。
    pub fn readable(&self, start: &str) -> Vec<String> {
        self.names(start).unwrap_or_else(|err| {
            crate::daemon::log(&format!("Could not read Credential Manager: {err}"));
            Vec::new()
        })
    }
}

/// 整份换掉文件；一条都没有了，文件也不留。
pub fn save(path: &Path, all: &Kepts) -> Result<()> {
    private::save(path, (!all.is_empty()).then_some(all))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 名字只差大小写的不是一条_读得回来() {
        let ring = Keyring::new("kuai:test:");
        assert_eq!(ring.target("a.b/token-1"), "kuai:test:a.b/token-1");
        let names = [
            "Token", "token", "TOKEN", "100%", "100%25", "É", "é", "密钥",
        ];
        let mut seen = std::collections::HashSet::new();
        for name in names {
            let target = ring.target(name);
            assert!(!target.chars().any(char::is_uppercase), "{target}");
            assert!(seen.insert(target.clone()), "{target}");
            let back = target.strip_prefix("kuai:test:").unwrap();
            assert_eq!(fr_core::term_link::percent_decode(back), name);
        }
    }
}
