//! 「管理此主机 → AI 程序」（`programs.status`，能力 `programs`）：主机上的 AI 程序（[`listed`]）装没装、
//! 哪一版、有没有新版、登录了没有。安装、更新、登录在主机的新终端里运行程序表里官方的命令
//! （[`crate::program::Setup`]），要输入的（登录的网页、验证码）由人在终端里完成。

use serde::{Deserialize, Serialize};

use crate::program::Program;

/// 列出的程序（程序表里写了怎么查登录状态的，[`crate::program::Setup::status`]），按表的先后。
pub fn listed() -> impl Iterator<Item = Program> {
    Program::all().filter(|program| program.setup.status.is_some())
}

/// 主机 `host` 上程序名 `bin` 的安装命令，和装的时候要不要 Node.js、npm（程序表的
/// [`crate::program::Setup::install`]）。终端里找不到程序的提示、对话会话开不起来的提示、「AI 程序」
/// 的安装按钮都用它。`windows`：装在 Windows 主机上；`proxied`：那台主机设了代理。认不出、没写的、只有别的主机上的插件写了的
/// 是 None。
pub fn install_for(host: &str, bin: &str, windows: bool, proxied: bool) -> Option<(String, bool)> {
    let name = crate::task::program_name(bin.trim());
    let program = Program::all_on(host).find(|program| program.bins.contains(&name.as_str()))?;
    let install = program.spec().setup.install.as_ref()?;
    let command = match windows {
        true if proxied => through_proxy(install.windows),
        true => install.windows.to_string(),
        false => install.unix.to_string(),
    };
    Some((command, install.node))
}

/// Windows PowerShell 的 `irm` 不看代理变量，脚本里面的下载也是：同一条命令里先照变量指定。不写 `$env:`，终端是 PowerShell、
/// Git Bash 时双引号里的 `$` 会先被换掉。
fn through_proxy(command: &str) -> String {
    const SET: &str = "[Net.WebRequest]::DefaultWebProxy=[Net.WebProxy][Environment]::GetEnvironmentVariable('HTTPS_PROXY'); ";
    command.replacen("\"irm ", &format!("\"{SET}irm "), 1)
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
    /// 主机设了代理（[`install_for`] 要知道）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub proxied: bool,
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
    /// 登录的账号（邮箱）；问不出来是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub account: String,
    /// 订阅（`Max 5x`、`Pro`）；问不出来是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub plan: String,
    /// 预设用的别的配置目录（[`crate::preset::Preset::home`]）各自的登录状态；默认目录的是上面几项
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub homes: Vec<Home>,
}

/// 一家程序的一个配置目录：同一个程序、不同的配置目录是不同的登录。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Home {
    /// 目录，主目录下的写成 `~/…`（预设里就这样填）
    pub dir: String,
    /// 这家程序默认的目录（预设的「配置目录」留空用它）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
    /// 目录在不在；不在的程序首次运行时创建
    #[serde(default)]
    pub exists: bool,
    #[serde(default)]
    pub login: Login,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub account: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub plan: String,
    /// 用这个目录的预设的名称（`programs.status` 里给）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub presets: Vec<String>,
}

/// `preset.homes` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomesAsk {
    pub program: Program,
    /// 另外要问的一个目录（界面上正在填的）：不在找到的里面就加在最后
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub home: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refresh: bool,
}

/// `preset.homes` 的结果：默认目录在最前，接着是主目录下找到的别的（名字以默认目录的名字开头、里面有
/// 这家程序的配置的），最后是另外问的。这家程序没有配置目录的变量是空的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Homes {
    pub items: Vec<Home>,
}

/// `preset.inspect` 的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InspectAsk {
    /// 预设的命令
    pub command: String,
}

/// `preset.inspect` 的结果：命令的程序那个词是主机上的脚本、别名时，从它的内容读出的。读不出、不是
/// 脚本的 `program` 是 None。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inspected {
    /// 脚本的文件名（`claude-work.cmd`）；别名是它的名字
    #[serde(default)]
    pub file: String,
    /// 它运行的程序表里的程序
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<Program>,
    /// 它设的配置目录（主目录下的写成 `~/…`）；没设、读不出是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub home: String,
}

/// 订阅的名字写成界面上的样子：`max_5x` 是 `Max 5x`，`pro` 是 `Pro`。
pub fn plan_label(raw: &str) -> String {
    let text = raw.trim().replace(['_', '-'], " ");
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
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
        let install_for = |bin: &str, windows: bool| install_for("", bin, windows, false);
        let (claude, npm) = install_for("claude", false).unwrap();
        assert!(claude.contains("install.sh") && !npm, "不要 Node.js");
        let (claude, npm) = install_for("Claude.exe", true).unwrap();
        assert!(claude.starts_with("powershell") && claude.contains("install.ps1") && !npm);
        let (through, _) = super::install_for("", "claude", true, true).unwrap();
        assert!(through.contains("DefaultWebProxy=") && !through.contains('$'));
        assert!(through.ends_with("; irm https://claude.ai/install.ps1 | iex\""));
        for program in [Program::CODEX, Program::OPENCODE, Program::PI] {
            let (command, npm) = install_for(program.bin(), false).unwrap();
            assert!(npm);
            assert!(command.ends_with(program.setup.npm.unwrap()), "{command}");
        }
        assert_eq!(install_for("agy", false), None);
        assert_eq!(install_for("vim", false), None);
        let listed: Vec<_> = listed().map(|program| program.id).collect();
        assert_eq!(listed, ["claude", "codex", "opencode", "agy", "pi"]);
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
