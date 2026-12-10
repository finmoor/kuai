//! 「管理此主机 → AI 程序」（`programs.status`，能力 `programs`）：主机上四家 AI 程序装没装、哪一版、
//! 有没有新版、登录了没有。安装、更新、登录在主机的新终端里运行官方的命令（[`Program::install`]
//! 等），要输入的（登录的网页、验证码）由人在终端里完成。

use serde::{Deserialize, Serialize};

/// 列出的程序，按这个先后。
pub const ALL: [Program; 4] = [
    Program::Claude,
    Program::Codex,
    Program::Opencode,
    Program::Agy,
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Program {
    #[default]
    Claude,
    Codex,
    Opencode,
    /// Antigravity CLI
    Agy,
}

impl Program {
    pub fn label(self) -> &'static str {
        match self {
            Program::Claude => "Claude Code",
            Program::Codex => "Codex",
            Program::Opencode => "OpenCode",
            Program::Agy => "Antigravity CLI",
        }
    }

    /// 在终端里运行的程序名。
    pub fn bin(self) -> &'static str {
        match self {
            Program::Claude => "claude",
            Program::Codex => "codex",
            Program::Opencode => "opencode",
            Program::Agy => "agy",
        }
    }

    /// npm 上的包：查最新的版本、安装。Antigravity CLI 不在 npm 上。
    pub fn package(self) -> Option<&'static str> {
        match self {
            Program::Claude => Some("@anthropic-ai/claude-code"),
            Program::Codex => Some("@openai/codex"),
            Program::Opencode => Some("@opencode/cli"),
            Program::Agy => None,
        }
    }

    /// 安装的命令；没有的（Antigravity CLI）照它官网的说明装。
    pub fn install(self) -> Option<String> {
        self.package().map(|package| format!("npm i -g {package}"))
    }

    /// 更新的命令：程序自己的（Claude Code 不论用什么装的都认 `claude update`），没有的用 npm。
    pub fn update(self) -> String {
        match self {
            Program::Claude => "claude update".into(),
            Program::Codex => "npm i -g @openai/codex@latest".into(),
            Program::Opencode => "opencode upgrade".into(),
            Program::Agy => "agy update".into(),
        }
    }

    /// 登录的命令。Antigravity CLI 没有单独的登录命令，启动时没登录就让人登录。
    pub fn login(self) -> String {
        match self {
            Program::Claude => "claude auth login".into(),
            Program::Codex => "codex login".into(),
            Program::Opencode => "opencode auth login".into(),
            Program::Agy => "agy".into(),
        }
    }
}

/// `programs.status` 的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramsAsk {
    /// 不用存着的，都重新问（装完、登录完点「刷新」）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refresh: bool,
}

/// `programs.status` 的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Programs {
    /// `node --version`（npm 装的程序要它）；没有 node 是空的
    #[serde(default)]
    pub node: String,
    pub items: Vec<State>,
}

/// 一个程序的情况。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub program: Program,
    /// 装的版本；没装是空的
    #[serde(default)]
    pub version: String,
    /// npm 上最新的版本；不知道（不在 npm 上、查不了）是空的
    #[serde(default)]
    pub latest: String,
    #[serde(default)]
    pub login: Login,
}

impl State {
    /// 有比装的新的版本。
    pub fn outdated(&self) -> bool {
        !self.version.is_empty() && newer(&self.latest, &self.version)
    }
}

/// 登录了没有。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Login {
    /// 问不出来（没装、程序出错）
    #[default]
    Unknown,
    Yes,
    No,
}

/// 程序的 `--version` 输出里的版本号：头一个像 `1.2.3` 的词（去掉开头的 `v`）。
pub fn version_in(text: &str) -> String {
    (text.split_whitespace())
        .map(|word| word.trim_start_matches(['v', 'V']))
        .find(|word| {
            let mut parts = word.split('.');
            parts
                .next()
                .is_some_and(|first| first.parse::<u32>().is_ok())
                && parts.next().is_some_and(|second| {
                    (second.chars().next()).is_some_and(|c| c.is_ascii_digit())
                })
        })
        .unwrap_or_default()
        .to_string()
}

/// 版本号 `a` 比 `b` 新：按点分开的数一节一节比（`-` 后面的预发布标记不算）。空的不比。
pub fn newer(a: &str, b: &str) -> bool {
    let parts = |text: &str| -> Vec<u64> {
        let core = text.split(['-', '+']).next().unwrap_or_default();
        (core.split('.'))
            .map(|part| {
                let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
                digits.parse().unwrap_or(0)
            })
            .collect()
    };
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let (a, b) = (parts(a), parts(b));
    for at in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(at).copied().unwrap_or(0),
            b.get(at).copied().unwrap_or(0),
        );
        if x != y {
            return x > y;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 版本号_从输出里认_比新旧() {
        assert_eq!(version_in("2.1.341 (Claude Code)"), "2.1.341");
        assert_eq!(version_in("codex-cli 0.174.0"), "0.174.0");
        assert_eq!(version_in("opencode v2.3.2"), "2.3.2");
        assert_eq!(version_in("1.5.27\n"), "1.5.27");
        assert_eq!(version_in("command not found"), "");
        assert!(newer("2.1.5", "2.1.3"));
        assert!(newer("0.175.0", "0.174.0"));
        assert!(newer("2.10.0", "2.9.9"));
        assert!(!newer("2.1.337", "2.1.341"));
        assert!(!newer("1.0.0", "1.0"));
        assert!(!newer("", "1.0.0"));
        assert!(!newer("1.2.0-beta.1", "1.2.0"));
        let state = State {
            version: "0.174.0".into(),
            latest: "0.175.0".into(),
            ..State::default()
        };
        assert!(state.outdated());
    }
}
