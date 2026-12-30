//! 对话页右侧栏里「环境」「MCP 服务」要的：这个会话的程序读哪几份指令、有没有记忆、连着哪些 MCP 服务。
//! 内容照 `fs.*` 读写，这里只说在哪。

use serde::{Deserialize, Serialize};

use crate::i18n::tr;

/// `{ id }`（会话）→ [`About`]
pub const ABOUT: &str = "chat.about";
/// `{ id }` → [`Memories`]
pub const MEMORY: &str = "chat.memory";
/// [`MemoryAsk`]：删一条记忆，索引里指着它的那一行一起去掉
pub const MEMORY_DELETE: &str = "chat.memory.delete";
/// [`ServerAsk`]：重新连接一个 MCP 服务
pub const RECONNECT: &str = "chat.mcp.reconnect";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct About {
    /// 各个范围的指令，还没有的也列（可以新建）；这家没有这回事的是空的
    pub rules: Vec<Rule>,
    /// 程序自己记的；没有的是 None
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory: Option<MemoryPlace>,
    pub servers: Vec<Server>,
    /// 能替人重新连接 MCP 服务
    pub reconnect: bool,
}

/// 一份指令。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    /// `project`、`own`（只管自己，不提交）、`all`（所有项目）
    pub scope: String,
    /// 放在哪个目录、叫什么
    pub dir: String,
    pub name: String,
    /// 有这个文件
    pub exists: bool,
}

impl Rule {
    /// 范围怎么说。
    pub fn label(&self) -> String {
        match self.scope.as_str() {
            "project" => tr("此项目").to_string(),
            "own" => tr("仅自己").to_string(),
            "override" => tr("覆盖").to_string(),
            "all" => tr("所有项目").to_string(),
            other => other.to_string(),
        }
    }

    /// 一句说明。
    pub fn note(&self) -> &'static str {
        match self.scope.as_str() {
            "project" => tr("随仓库提交，参与的人都按它执行。"),
            "own" => tr("只在这台主机上有效，不提交。"),
            "override" => tr("有这份时，不读同目录的 AGENTS.md。"),
            _ => tr("这台主机上的所有项目都按它执行。"),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryPlace {
    pub dir: String,
    pub count: usize,
}

/// 一个 MCP 服务。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Server {
    pub name: String,
    /// 写在哪个配置文件里；程序的插件、账号带来的是空的
    pub from: String,
    /// 有几个工具；程序不说的没有
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<usize>,
    /// 停用了
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
    /// Kuai 带上的（[`crate::mcp`]），`from` 空着
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub kuai: bool,
    /// 没带上的原因
    #[serde(skip_serializing_if = "String::is_empty")]
    pub why: String,
    /// 清单里它改过了（新加的、删了的也算），这个会话还是旧的那份：重启会话后生效
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub late: bool,
}

impl Server {
    /// 名字后面写的：几个工具、没连上、停用；不知道是空的。
    pub fn state(&self) -> String {
        match self.tools {
            _ if self.off => tr("已停用").to_string(),
            _ if !self.why.is_empty() => self.why.clone(),
            Some(0) => tr("未连接").to_string(),
            Some(tools) => crate::tf!("{tools} 个工具", tools = tools),
            None => String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerAsk {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Memories {
    pub dir: String,
    /// 新的在前，索引在最后
    pub items: Vec<Memory>,
}

/// 一条记忆。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    /// 文件名
    pub file: String,
    /// 头上写的名字、说明、种类
    pub name: String,
    pub about: String,
    pub kind: String,
    /// 毫秒数
    pub updated: u64,
    /// 是索引（`MEMORY.md`）
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub index: bool,
}

impl Memory {
    /// 一个记忆文件的头：`---` 之间的 `name`、`description`、`metadata.type`。没写的用文件名。
    pub fn read(file: &str, text: &str, updated: u64) -> Memory {
        let mut memory = Memory {
            file: file.to_string(),
            name: file.trim_end_matches(".md").to_string(),
            updated,
            index: file.eq_ignore_ascii_case("MEMORY.md"),
            ..Memory::default()
        };
        let mut lines = text.trim_start_matches('\u{feff}').lines();
        if lines.next().map(str::trim) != Some("---") {
            return memory;
        }
        for line in lines.take_while(|line| line.trim() != "---") {
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim();
            let value = (value
                .strip_prefix('"')
                .and_then(|rest| rest.strip_suffix('"')))
            .or_else(|| value.strip_prefix('\'')?.strip_suffix('\''))
            .unwrap_or(value);
            match key.trim() {
                _ if value.is_empty() => {}
                "name" => memory.name = value.to_string(),
                "description" => memory.about = value.to_string(),
                "type" => memory.kind = value.to_string(),
                _ => {}
            }
        }
        memory
    }

    /// 种类怎么说；不认识的不写。
    pub fn kind_label(&self) -> &'static str {
        match self.kind.as_str() {
            _ if self.index => tr("索引"),
            "user" => tr("关于你"),
            "feedback" => tr("你的要求"),
            "project" => tr("项目"),
            "reference" => tr("资料"),
            _ => "",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryAsk {
    pub id: String,
    pub file: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 记忆的头() {
        let text = "---\nname: build-speed\ndescription: \"编译慢: 拆包\"\nmetadata:\n  type: feedback\n---\n\nname: 不是头\n";
        let memory = Memory::read("a-b.md", text, 7);
        assert_eq!(
            (&*memory.name, &*memory.about, &*memory.kind, memory.updated),
            ("build-speed", "编译慢: 拆包", "feedback", 7)
        );
        let bare = Memory::read("a-b.md", "# 没有头\n", 0);
        assert_eq!((&*bare.name, &*bare.about, bare.index), ("a-b", "", false));
        assert!(Memory::read("MEMORY.md", "- x\n", 0).index);
    }
}
