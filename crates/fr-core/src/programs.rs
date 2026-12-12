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

    /// 终端里运行的程序名 `bin` 是哪一家。
    pub fn of_bin(bin: &str) -> Option<Program> {
        ALL.into_iter().find(|program| program.bin() == bin)
    }

    /// 安装的命令，和装的时候要不要 Node.js、npm；没有的（Antigravity CLI）照它官网的说明装。终端里
    /// 找不到程序的提示、「AI 程序」的安装按钮都用它。`windows`：装在 Windows 主机上。
    ///
    /// Claude Code 用官方安装脚本：不要 Node.js，普通用户就能装（新开的 VPS 上常没有 npm，系统源的
    /// Node.js 又不够新，普通用户全局安装还没有权限）。Windows 上交给 `powershell` 跑：终端里可能是
    /// PowerShell、命令提示符或 Git Bash，哪种里都能直接运行。OpenCode 2 在 `@opencode/cli` 上
    /// （`opencode-ai` 还停在 1.x）。
    pub fn install(self, windows: bool) -> Option<(&'static str, bool)> {
        match (self, windows) {
            (Program::Claude, false) => {
                Some(("curl -fsSL https://claude.ai/install.sh | bash", false))
            }
            (Program::Claude, true) => Some((
                r#"powershell -NoProfile -Command "irm https://claude.ai/install.ps1 | iex""#,
                false,
            )),
            (Program::Codex, _) => Some(("npm install -g @openai/codex", true)),
            (Program::Opencode, _) => Some(("npm install -g @opencode/cli", true)),
            (Program::Agy, _) => None,
        }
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

/// 终端里的程序名 `bin` 的安装命令，和装的时候要不要 Node.js、npm：「AI 程序」里那四家照
/// [`Program::install`]，另外是内置了预设、开对话走 ACP 的几家（Qwen Code、Kimi Code CLI、GitHub
/// Copilot CLI，命令照各家官方文档）。终端里找不到程序的提示、对话会话开不起来的提示都用它。
/// `windows`：装在 Windows 主机上。认不出的是 None。
pub fn install_for(bin: &str, windows: bool) -> Option<(&'static str, bool)> {
    if let Some(program) = Program::of_bin(bin) {
        return program.install(windows);
    }
    match (bin, windows) {
        ("qwen", _) => Some(("npm install -g @qwen-code/qwen-code", true)),
        ("kimi", false) => Some((
            "curl -fsSL https://code.kimi.com/kimi-code/install.sh | bash",
            false,
        )),
        ("kimi", true) => Some((
            r#"powershell -NoProfile -Command "irm https://code.kimi.com/kimi-code/install.ps1 | iex""#,
            false,
        )),
        ("copilot", false) => Some(("curl -fsSL https://gh.io/copilot-install | bash", false)),
        ("copilot", true) => Some(("winget install GitHub.Copilot", false)),
        _ => None,
    }
}

/// 这一行是不是 shell 说找不到 `word` 这个命令。只认几种 shell 的固定说法，免得程序自己的输出里碰巧
/// 有这几个字也报。
pub fn not_found_line(line: &str, word: &str) -> bool {
    let lower = line.to_lowercase();
    let word = word.to_lowercase();
    lower.contains(&word)
        && (lower.contains("command not found")
            || lower.contains(": not found")
            || lower.contains("is not recognized as")
            || lower.contains("未找到命令")
            || lower.contains("无法将")
            || lower.contains("不会被识别为")
            || lower.contains("不是内部或外部命令"))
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
    fn 安装命令按系统给_npm_装的和查新版用同一个包() {
        assert_eq!(Program::of_bin("opencode"), Some(Program::Opencode));
        assert_eq!(Program::of_bin("vim"), None);
        let (claude, npm) = Program::Claude.install(false).unwrap();
        assert!(claude.contains("install.sh") && !npm, "不要 Node.js");
        let (claude, npm) = Program::Claude.install(true).unwrap();
        assert!(claude.starts_with("powershell") && claude.contains("install.ps1") && !npm);
        for program in [Program::Codex, Program::Opencode] {
            let (command, npm) = program.install(false).unwrap();
            assert!(npm);
            assert!(command.ends_with(program.package().unwrap()), "{command}");
        }
        assert_eq!(Program::Agy.install(false), None);
    }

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
