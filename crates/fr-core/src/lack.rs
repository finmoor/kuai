//! 某台主机上用不了的几条预设、插件、MCP 服务，缺什么。各台自己看、自己报（[`crate::replica::Member::lacks`]）：那台上
//! 不列、不启动，别的主机照它写明，补上以后自动就有。
//!
//! 只报拿得准的：命令是自己写的（别名、函数）不查。配置目录没登录过，别的主机上登录过才算缺（[`on`]）：哪台都没有的是刚加的账号，
//! 藏起来就没法打开它去登录。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use crate::replica::Member;
use crate::store::Store;
use crate::tf;

/// 账上的键（[`crate::ledger::key`]）→ 缺什么。
pub type Lacks = BTreeMap<String, Lack>;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// 程序没装：`what` 是它的名称
    Program,
    /// 配置目录没登录过：`what` 是目录；MCP 服务没登录的是空的
    Login,
    /// 找不到要运行的命令：`what` 是它
    Command,
    /// 不支持这台的系统
    System,
    /// 必填的设置没填：`what` 是那一项的名称
    Setting,
    /// 新版本报的别的原因
    #[default]
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lack {
    pub why: Why,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub what: String,
}

/// 主机 `machine` 上用不了 `key`（账上的键）的原因。
pub fn on<'a>(store: &'a Store, machine: &str, key: &str) -> Option<&'a Lack> {
    let members = &store.replica.members;
    let lack = members.get(machine)?.lacks.get(key)?;
    let has = |member: &Member| !member.is_gone() && !member.lacks.contains_key(key);
    (lack.why != Why::Login || members.values().any(has)).then_some(lack)
}

impl Lack {
    pub fn new(why: Why, what: impl Into<String>) -> Lack {
        Lack {
            why,
            what: what.into(),
        }
    }

    /// 主机的名称后面的几个字。
    pub fn short(&self) -> String {
        match self.why {
            Why::Program => tr("未安装").into(),
            Why::Login => tr("未登录").into(),
            Why::Command => tr("未找到命令").into(),
            Why::System => tr("系统不支持").into(),
            Why::Setting => tf!("未设置{name}", name = self.what),
            Why::Other => tr("不可用").into(),
        }
    }

    /// 单独一句，写明是什么。
    pub fn full(&self) -> String {
        let what = self.what.as_str();
        match self.why {
            _ if what.is_empty() => self.short(),
            Why::Program => tf!("未安装 {name}", name = what),
            Why::Login => tf!("未登录 {dir}", dir = what),
            Why::Command => tf!("未找到 {name}", name = what),
            _ => self.short(),
        }
    }

    /// 写在这一行的开关旁边的。没填设置的不写：插件的名称旁边已经写着。
    pub fn aside(&self) -> String {
        match self.why {
            Why::Setting => String::new(),
            _ => self.full(),
        }
    }

    /// 在「AI 程序」页能补上：安装、登录。
    pub fn in_programs(&self, key: &str) -> bool {
        matches!(self.why, Why::Program | Why::Login) && key.starts_with("pre:")
    }

    /// 选了也没用，不让选。
    pub fn never(&self) -> bool {
        self.why == Why::System
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 不认识的原因写不可用() {
        let lack: Lack = serde_json::from_str(r#"{"why":"license","what":"x"}"#).unwrap();
        assert_eq!((lack.why, lack.full()), (Why::Other, tr("不可用").into()));
        let unset = Lack::new(Why::Setting, "目录");
        assert!(!unset.full().is_empty() && unset.aside().is_empty());
        let lack = Lack::new(Why::Login, "~/.claude-work");
        assert_eq!(
            serde_json::to_string(&lack).unwrap(),
            r#"{"why":"login","what":"~/.claude-work"}"#
        );
    }
}
