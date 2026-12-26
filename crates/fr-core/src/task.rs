//! 定时任务要运行的命令：在终端预设的命令后面加上模型、思考深度、「需要确认时」的参数。
//!
//! 各个命令行工具的写法不一样（程序表的 [`Args`]），都是在各工具的 `--help` 里核对过的，版本和出处见
//! `docs/design/scheduled-tasks/product-facts.md`。认不出是哪个工具的命令不加参数，提示词等程序
//! 启动以后粘贴进去。
//!
//! 命令里不直接写提示词：kuaid 开终端时把提示词放进环境变量 [`PROMPT_ENV`]，命令里引用它
//! （[`Launch::line`]）。提示词里的引号、换行不会把命令行弄坏，往回翻时命令那一行也不会很长。

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::program::{Args, EffortArg, ModelArg, Models, Program, PromptArg};
use crate::shell::Quote;

/// 提示词放在哪个环境变量里。
pub const PROMPT_ENV: &str = "KUAI_TASK_PROMPT";

/// 提示词超过这么多字节的不当参数传：Windows 上整条命令最多三万多字。
const ARG_MAX: usize = 20_000;
/// 放进环境变量的最多这么多字节：Linux 上一个变量最多 128 KB，超过的连 shell 都起不来。
const ENV_MAX: usize = if cfg!(windows) { 30_000 } else { 120_000 };

/// 开终端运行 `command` 时带着的提示词（[`PROMPT_ENV`]），太长的不带。运行 AI 程序的照 [`crate::keys::said`] 交。
pub fn prompt_env(command: &str, prompt: &str) -> Option<(String, String)> {
    let prompt = match Program::of_command(command) {
        Some(program) => crate::keys::said(prompt, program),
        None => prompt.into(),
    };
    (prompt.len() <= ENV_MAX).then(|| (PROMPT_ENV.to_string(), prompt.into_owned()))
}

/// 终端里的程序看这个环境变量知道自己是哪个定时任务运行的。
pub const TASK_ENV: &str = "KUAI_TASK";

/// 命令前面写 `KUAI_PROGRAM=<编号>` 指定它运行的是程序表里的哪家（`KUAI_PROGRAM=claude claude-work`）：
/// 包装脚本、别名的程序名认不出来。预设的「程序」选了的由 [`crate::preset::Preset::run`] 加上，认程序的
/// 地方（[`Program::of_command`]）先看它；kuaid 往终端里输入命令前去掉。
pub const PROGRAM_ENV: &str = "KUAI_PROGRAM";

/// [`PROGRAM_ENV`] 的值：哪家都不是，只当命令运行。
pub const PROGRAM_NONE: &str = "none";

/// 终端会话名字里仓库路径和序号之间的分隔符（客户端、kuaid 一样）。
pub const TERM_KEY_SEPARATOR: char = '\u{1f}';

/// 仓库的第 `number` 个终端的会话名字：第 1 个就是仓库路径，之后的在后面加分隔符和序号。
pub fn term_key(repo: &str, number: u32) -> String {
    match number {
        0 | 1 => repo.to_string(),
        n => format!("{repo}{TERM_KEY_SEPARATOR}{n}"),
    }
}

/// `dir` 里下一个空着的序号。`keys` 是已有会话的名字；Windows 路径不分大小写、两种斜杠一样。
pub fn next_number(keys: &[String], dir: &str) -> u32 {
    let windows = dir.as_bytes().get(1) == Some(&b':');
    let norm = |path: &str| {
        let path = path.replace('\\', "/");
        let path = path.trim_end_matches('/').to_string();
        match windows {
            true => path.to_lowercase(),
            false => path,
        }
    };
    let used: Vec<u32> = keys
        .iter()
        .map(|key| crate::session_name::split_key(key))
        .filter(|(path, _)| norm(path) == norm(dir))
        .map(|(_, number)| number)
        .collect();
    (1..).find(|n| !used.contains(n)).unwrap_or(1)
}

/// 程序停下来等人确认（改文件、运行命令）时怎么办。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confirm {
    /// 不加参数，按程序自己的设置
    #[default]
    Default,
    /// 只读，不修改文件
    ReadOnly,
    /// 自动接受文件修改
    AcceptEdits,
    /// 自动处理：由程序判断哪些可以直接做
    Auto,
    /// 全部跳过，不经确认执行任何命令
    SkipAll,
}

impl Confirm {
    /// 除了「按程序设置」以外的几种，界面列选项用。
    pub const CHOICES: [Confirm; 4] = [
        Confirm::ReadOnly,
        Confirm::AcceptEdits,
        Confirm::Auto,
        Confirm::SkipAll,
    ];
}

/// 思考深度的几档，从低到高。Claude Code、Antigravity CLI 的 `--effort` 认这五个；Codex 的
/// `model_reasoning_effort`、OpenCode 模型名后面的档位各家模型认的不全一样，原样传过去。
pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// 开成终端、定时任务里能选的思考深度（第一个是空的：不指定）。模型名里已经带着档位的（Antigravity
/// CLI）、程序没有这个参数的不能选，是空的。
pub fn term_efforts(program: Program, model: &str) -> Vec<String> {
    if !program.term_effort() || program.effort_in_model(model).is_some() {
        return Vec::new();
    }
    std::iter::once("")
        .chain(EFFORTS)
        .map(str::to_string)
        .collect()
}

/// 加了双引号也会被 bash、PowerShell、cmd 改写的符号。PowerShell 把弯双引号当成直双引号。
const UNQUOTABLE: [char; 9] = [
    '"', '`', '$', '%', '!', '\\', '\u{201c}', '\u{201d}', '\u{201e}',
];

/// 模型名有没有问题，有的是说明。四个程序的模型名、别名都不含空格：有空格的多半是照着程序显示的
/// 名字填的（「Haiku 5.5」），程序认不出；[`UNQUOTABLE`] 里的符号拼进命令会被 shell 改写。
pub fn model_problem(model: &str) -> Option<&'static str> {
    model
        .trim()
        .chars()
        .any(|c| c.is_whitespace() || UNQUOTABLE.contains(&c))
        .then(|| crate::i18n::tr("请填写模型名称或别名，不含空格、引号等字符。"))
}

/// 拼进命令的一个参数：只有字母、数字和 `-_./:@+=#` 的原样，别的加双引号，双引号在 bash、zsh、
/// PowerShell、cmd 里都认。不加引号时有空格的会拆成几段（「Haiku 5.5」的「5.5」被 Claude Code
/// 当成第一条消息，提示词丢了），`sonnet[1m]` 在 zsh 里被当成通配符报错。[`UNQUOTABLE`] 里的
/// 符号加了引号也不行，保存前由 [`model_problem`] 拦下。
pub fn shell_word(value: &str) -> String {
    let plain = value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_./:@+=#".contains(c))
        && !value.starts_with(['#', '@', '='])
        && !value.is_empty();
    match plain {
        true => value.to_string(),
        false => format!("\"{value}\""),
    }
}

/// 命令参数的写法（程序表的 [`Args`]）。
impl Program {
    /// 命令运行的、程序表里写了参数写法的程序：看程序那个词（跳过前面的 `名字=值`、`env`，去掉目录和
    /// `.exe` `.cmd` 这类后缀，不分大小写）。`CLAUDE_CONFIG_DIR=~/.claude-finn claude` 是 Claude Code。
    pub fn with_args(command: &str) -> Option<Program> {
        Program::of_command(command).filter(|program| program.term.args.is_some())
    }

    /// 同 [`Self::with_args`]，参数的写法照主机 `host` 上的（[`Program::on`]）：命令要到那台上运行。
    pub fn with_args_on(host: &str, command: &str) -> Option<Program> {
        let program = Program::of_command(command)?.on(host)?;
        program.term.args.is_some().then_some(program)
    }

    pub fn args(self) -> Option<&'static Args> {
        self.spec().term.args.as_ref()
    }

    /// 「需要确认时」选这一种要加的参数；这个程序没有对应的写法是 None（界面上灰着）。
    pub fn confirm_args(self, confirm: Confirm) -> Option<&'static str> {
        match Confirm::CHOICES
            .iter()
            .position(|choice| *choice == confirm)
        {
            None => Some(""),
            Some(index) => self.args()?.confirm[index],
        }
    }

    /// 这一种在对话里是哪种权限模式（[`Args::confirm_modes`]）；按程序设置、没有对应的是 None。
    pub fn mode_of(self, confirm: Confirm) -> Option<&'static str> {
        let index = (Confirm::CHOICES.iter()).position(|choice| *choice == confirm)?;
        self.args()?.confirm_modes[index]
    }

    /// 命令里决定「需要确认时」的参数：名字、后面跟不跟值。
    fn confirm_flags(self) -> Vec<(&'static str, bool)> {
        let Some(args) = self.args() else {
            return Vec::new();
        };
        let texts = args.confirm.iter().flatten().chain(args.confirm_more);
        texts
            .flat_map(|text| {
                let words: Vec<&'static str> = text.split_whitespace().collect();
                let valued =
                    |at: usize| words.get(at + 1).is_some_and(|next| !next.starts_with('-'));
                (words.iter().enumerate())
                    .filter(|(_, word)| word.starts_with('-'))
                    .map(|(at, word)| (*word, valued(at)))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// 这一种在这台主机上能不能用：这个程序有对应的写法，而且不是 root 上不许的「全部跳过」。
    pub fn confirm_usable(self, confirm: Confirm, root: bool) -> bool {
        let refused = root
            && confirm == Confirm::SkipAll
            && self.args().is_some_and(|args| args.no_root_skip);
        self.confirm_args(confirm).is_some() && !refused
    }

    /// 开成终端时能不能选模型、思考深度：交互界面有模型参数的（OpenCode 的没有，见 [`ModelArg::Run`]）。
    pub fn term_model(self) -> bool {
        self.args()
            .is_some_and(|args| matches!(args.model, ModelArg::Flags { .. }))
    }

    /// 命令里能不能指定思考深度：程序有这个参数（Qwen Code 没有）。
    pub fn term_effort(self) -> bool {
        self.args().is_some_and(|args| {
            !matches!(
                args.model,
                ModelArg::Flags {
                    effort: EffortArg::Flag(""),
                    ..
                }
            )
        })
    }

    /// 思考深度能不能单独指定：写在模型名后面的（`run -m 模型#深度`），没选模型就指定不了。
    pub fn effort_needs_model(self) -> bool {
        self.args().is_some_and(|args| args.model == ModelArg::Run)
    }

    /// 第一次在一个目录里运行时会不会问信任不信任它（没人在场就停在那里）。
    pub fn asks_trust(self) -> bool {
        self.trust.is_some()
    }

    /// 模型列表从哪来；不认参数写法的是 None。
    pub fn model_list(self) -> Option<Models> {
        self.args().map(|args| args.models)
    }

    /// 常用的几个模型（主机没连着时只列它们）。
    pub fn common_models(self) -> &'static [&'static str] {
        self.args().map_or(&[], |args| args.common)
    }

    /// 能不能去主机上读它的模型列表（`models.list`）。内置别名的不去问。
    pub fn lists_models(self) -> bool {
        self.args()
            .is_some_and(|args| args.models != Models::ClaudeAliases)
    }

    /// 模型名里已经带着的思考深度（`gemini-4-hydrogen-high`）：选了这种模型就不再单独加深度，免得两个
    /// 说法对不上。不这样写的程序是 None。
    pub fn effort_in_model(self, model: &str) -> Option<&'static str> {
        if !self.args().is_some_and(|args| args.effort_in_name) {
            return None;
        }
        let (_, tail) = model.trim().rsplit_once('-')?;
        EFFORTS
            .iter()
            .copied()
            .find(|effort| tail.eq_ignore_ascii_case(effort))
    }

    /// 提示词前面跟的参数（[`Launch::prompt_flag`]）：`-- 提示词` 的是空的。
    fn prompt_flag(self) -> &'static str {
        match self.args().map(|args| args.prompt) {
            Some(PromptArg::Equals(flag) | PromptArg::Flag(flag)) => flag,
            Some(PromptArg::Dashes) | None => "",
        }
    }
}

/// 命令里程序那个词从哪到哪（字节位置）：跳过前面的环境变量赋值和 `env`。带引号的路径连引号一起算。
pub fn program_span(command: &str) -> Option<(usize, usize)> {
    let mut at = 0;
    loop {
        let rest = &command[at..];
        let start = at + (rest.len() - rest.trim_start().len());
        let word = &command[start..];
        if word.is_empty() {
            return None;
        }
        let end = start + word_len(word);
        let text = &command[start..end];
        let assignment = text.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty()
                && !name.starts_with(|c: char| c.is_ascii_digit())
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
        if assignment || text == "env" {
            at = end;
            continue;
        }
        return Some((start, end));
    }
}

/// 命令前面用 [`PROGRAM_ENV`] 指定的程序：`Some(None)` 是指定了哪家都不是。没写、写的编号不认得（更新
/// 的版本加的）是 None，照程序那个词认。
pub fn marked_program(command: &str) -> Option<Option<Program>> {
    let (_, id) = (leading_env(command).into_iter()).find(|(name, _)| name == PROGRAM_ENV)?;
    match id.as_str() {
        PROGRAM_NONE => Some(None),
        id => Program::by_id(id)
            .filter(|program| *program != Program::OTHER)
            .map(Some),
    }
}

/// 命令前面的一个 `名字=值`：值里没有空白、引号的原样写；有的加引号（值里有双引号的用单引号），开头的
/// `~` 写成 `$HOME`（引号里的 `~` shell 不展开；kuaid 自己展开时两种都认）。
pub fn env_word(name: &str, value: &str) -> String {
    let plain = !value.is_empty()
        && !value
            .chars()
            .any(|c| c.is_whitespace() || c == '"' || c == '\'');
    if plain {
        return format!("{name}={value}");
    }
    let value = match value.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => format!("$HOME{rest}"),
        _ => value.to_string(),
    };
    let quote = match value.contains('"') {
        true => '\'',
        false => '"',
    };
    format!("{name}={quote}{value}{quote}")
}

/// 界面上显示的命令：去掉前面指定程序的那个标记（[`PROGRAM_ENV`]，Kuai 自己认程序用的，不是给人看的）。
pub fn shown_command(command: &str) -> String {
    match marked_program(command) {
        Some(_) => without_env(command, &[PROGRAM_ENV]),
        None => command.to_string(),
    }
}

/// 去掉命令前面那一段里名字在 `names` 里的 `名字=值`，别的原样留着（`env`、别的变量、后面的命令）。
pub fn without_env(command: &str, names: &[&str]) -> String {
    let mut out = String::with_capacity(command.len());
    let mut at = 0;
    loop {
        let rest = &command[at..];
        let start = at + (rest.len() - rest.trim_start().len());
        let word = &command[start..];
        let end = start + word_len(word);
        let text = &command[start..end];
        let name = text.split_once('=').map(|(name, _)| name);
        let assignment = name.is_some_and(|name| {
            !name.is_empty()
                && !name.starts_with(|c: char| c.is_ascii_digit())
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
        if word.is_empty() || !(assignment || text == "env") {
            out.push_str(command[start..].trim_start());
            return out;
        }
        if !name.is_some_and(|name| names.contains(&name)) || text == "env" {
            out.push_str(text);
            out.push(' ');
        }
        at = end;
    }
}

/// 命令里的程序那个词（`CLAUDE_CONFIG_DIR=~/x claude --x` 的 `claude`），带引号的连引号。
pub fn program_word(command: &str) -> Option<&str> {
    let (start, end) = program_span(command)?;
    Some(&command[start..end])
}

/// 命令到程序那个词为止（连同前面的环境变量）：后面跟别的参数就是运行同一个程序的另一条命令
/// （`CLAUDE_CONFIG_DIR=~/x claude --x` 是 `CLAUDE_CONFIG_DIR=~/x claude`）。
pub fn program_prefix(command: &str) -> Option<&str> {
    let (_, end) = program_span(command)?;
    Some(command[..end].trim_start())
}

/// 命令前面给程序设的环境变量（`CLAUDE_CONFIG_DIR=~/.claude-finn claude` 的那一段），值去掉外面的
/// 引号，`~` 不展开。kuaid 看它找程序的配置目录（信任记在哪），在 Windows 上读模型列表时设上它们
/// （shell 不认这种写法）。[`PROGRAM_ENV`] 不是给程序的，不算。
pub fn command_env(command: &str) -> Vec<(String, String)> {
    let mut env = leading_env(command);
    env.retain(|(name, _)| name != PROGRAM_ENV);
    env
}

/// 命令前面那一段 `名字=值`，全部（含 [`PROGRAM_ENV`]）。
fn leading_env(command: &str) -> Vec<(String, String)> {
    let mut env = Vec::new();
    let mut at = 0;
    loop {
        let rest = &command[at..];
        let start = at + (rest.len() - rest.trim_start().len());
        let word = &command[start..];
        if word.is_empty() {
            return env;
        }
        let end = start + word_len(word);
        let text = &command[start..end];
        if text == "env" {
            at = end;
            continue;
        }
        let Some((name, value)) = text.split_once('=') else {
            return env;
        };
        if !is_env_name(name) {
            return env;
        }
        env.push((name.to_string(), unquote(value)));
        at = end;
    }
}

/// `name` 能当环境变量的名字。
pub fn is_env_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Claude Code 的 `--settings` 里设的环境变量（`--settings '{"env":{"CLAUDE_CONFIG_DIR":"…"}}'`：
/// Windows 的 shell 不认 `名字=值 命令`，换配置目录常这样写）。值是 JSON 的直接解析，是文件的读文件；
/// 写了几次取最后一次。`args` 是拆好的参数（kuaid 读进程的命令行）。没有、读不了、解析不了是空的。
///
/// 文件路径是相对的按 `cwd`（那个进程的工作目录）解析；`cwd` 是 None（取不到）时不按 kuaid 自己的
/// 目录猜，当作读不了。只读不超过 [`SETTINGS_MAX`] 字节的普通文件。
pub fn settings_env(args: &[String], cwd: Option<&Path>) -> Vec<(String, String)> {
    settings_lookup(args, cwd).unwrap_or_default()
}

/// 同 [`settings_env`]；写了 `--settings` 却读不出来（相对路径而不知道目录、文件读不了、不是 JSON）是
/// Err：不知道它设了什么，配置目录这些推不出来。
fn settings_lookup(args: &[String], cwd: Option<&Path>) -> Result<Vec<(String, String)>, ()> {
    let value = args.iter().enumerate().rev().find_map(|(index, arg)| {
        match arg.strip_prefix("--settings")? {
            "" => args.get(index + 1).map(String::as_str),
            rest => rest.strip_prefix('='),
        }
    });
    let Some(value) = value.map(str::trim) else {
        return Ok(Vec::new());
    };
    let text = match value.starts_with('{') {
        true => value.to_string(),
        false => {
            let path = Path::new(value);
            let path = match (path.is_absolute(), cwd) {
                (true, _) => path.to_path_buf(),
                (false, Some(cwd)) => cwd.join(path),
                (false, None) => return Err(()),
            };
            read_small(&path).ok_or(())?
        }
    };
    let settings = serde_json::from_str::<serde_json::Value>(&text).map_err(|_| ())?;
    Ok(settings
        .get("env")
        .and_then(serde_json::Value::as_object)
        .map(|env| {
            env.iter()
                .filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default())
}

/// 预设命令里 `--settings` 设的环境变量（见 [`settings_env`]）：对话会话不带命令的参数，kuaid 把这些
/// 直接设给程序。
pub fn command_settings_env(command: &str, cwd: Option<&Path>) -> Vec<(String, String)> {
    settings_env(&words(command), cwd)
}

/// 预设命令写了 `--settings`、却读不出来（见 [`settings_lookup`]）：不在终端里、不知道目录时的相对
/// 路径也是。主机级的事（装技能）遇到它说明原因，不当作没写去猜默认目录。
pub fn command_settings_unreadable(command: &str, cwd: Option<&Path>) -> bool {
    settings_lookup(&words(command), cwd).is_err()
}

/// 命令拆成词，带每个词在命令里从哪到哪（字节位置），引号去掉（同 [`words`]）。
pub fn word_spans(command: &str) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    let mut at = 0;
    loop {
        let rest = &command[at..];
        let start = at + (rest.len() - rest.trim_start().len());
        if start >= command.len() {
            return out;
        }
        let end = start + word_len(&command[start..]);
        out.push((start, end, unquote(&command[start..end])));
        at = end;
    }
}

/// 命令 `command` 去掉几个词，连同前面的空白，别的写法原样留着。`words` 是 [`word_spans`] 拆的，
/// `drop` 和它一样长。
pub fn drop_words(command: &str, words: &[(usize, usize, String)], drop: &[bool]) -> String {
    let mut out = String::new();
    let mut from = 0;
    for (index, (start, end, _)) in words.iter().enumerate() {
        if drop[index] {
            let before = index.checked_sub(1).map_or(*start, |prev| words[prev].1);
            out.push_str(&command[from..before]);
            from = *end;
        }
    }
    out.push_str(&command[from..]);
    out
}

/// 命令运行时的参数表：去掉前面那一段 `名字=值`，第一个是程序。
pub fn argv(command: &str) -> Vec<String> {
    let names = leading_env(command);
    let names: Vec<&str> = names.iter().map(|(name, _)| name.as_str()).collect();
    let mut words = words(&without_env(command, &names));
    if words.first().is_some_and(|word| word == "env") {
        words.remove(0);
    }
    words
}

/// 命令拆成词：空白分开，引号里的不分，引号去掉（不认反斜杠转义）。
pub fn words(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = command.trim_start();
    while !rest.is_empty() {
        let len = word_len(rest);
        out.push(unquote(&rest[..len]));
        rest = rest[len..].trim_start();
    }
    out
}

/// `--settings` 文件最大读多少字节。
const SETTINGS_MAX: u64 = 1 << 20;

/// 读一个不超过 [`SETTINGS_MAX`] 字节的普通文件（不是目录、设备、管道）。
fn read_small(path: &Path) -> Option<String> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > SETTINGS_MAX {
        return None;
    }
    let mut text = String::new();
    file.take(SETTINGS_MAX).read_to_string(&mut text).ok()?;
    Some(text)
}

/// 去掉引号：`"x y"`、`'x y'`，也认 `a"b c"` 这种中间带引号的（照 shell 的规矩拼起来）。
fn unquote(text: &str) -> String {
    let mut out = String::new();
    let mut quote: Option<char> = None;
    for c in text.chars() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(open), c) if c == open => quote = None,
            _ => out.push(c),
        }
    }
    out
}

/// 开头这个词有多长：到下一个空白为止，引号里的空白不算。
fn word_len(text: &str) -> usize {
    let mut quote: Option<char> = None;
    for (index, c) in text.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(open), c) if c == open => quote = None,
            (None, c) if c.is_whitespace() => return index,
            _ => {}
        }
    }
    text.len()
}

/// 程序的名字：去掉引号、目录、`.exe` `.cmd` `.bat` `.ps1`，小写。客户端认终端里跑的是哪家
/// （图标、待查看的提醒）也用它，两边认法一样。
pub fn program_name(word: &str) -> String {
    let word = word.trim_matches(['"', '\'']);
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    let lower = name.to_ascii_lowercase();
    for suffix in [".exe", ".cmd", ".bat", ".ps1"] {
        if let Some(stem) = lower.strip_suffix(suffix) {
            return stem.to_string();
        }
    }
    lower
}

/// 提示词怎么交给程序。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptVia {
    /// 作为命令的参数（引用 [`PROMPT_ENV`]）
    Arg,
    /// 等程序启动以后粘贴进去、回车
    Paste,
}

/// 拼好的命令。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Launch {
    /// 不含提示词的那一段，界面上「将运行」显示它
    pub command: String,
    pub prompt: PromptVia,
    /// 提示词前面要跟的参数（程序表的 [`PromptArg`]，或插件的启动计划写的）：`-i`、`--prompt`、`--` 这样
    /// 的；空的是提示词直接跟在最后（[`PromptArg::Dashes`] 的跟在 `--` 后面）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt_flag: String,
    /// 运行结束程序自己退出（OpenCode 指定了模型时），不留在会话里
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exits: bool,
}

/// 命令在哪种 shell 里输入：引用环境变量的写法不一样。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    /// bash、zsh、sh、fish
    Posix,
    PowerShell,
    /// `cmd.exe`：先展开 `%变量%` 再解析，提示词里的引号、`&` 会被当成命令，不拼进命令行
    Cmd,
    /// 插件带来的（清单 `[[shell]]`）
    Other(&'static crate::shell::Rule),
}

impl Shell {
    /// Windows 上的 shell 程序 `program` 按哪种规则引用参数。空（不知道）按 PowerShell：kuaid 找不到
    /// sshd 配的就先找它。
    pub fn of_windows_program(host: &str, program: &str) -> Shell {
        match program {
            "" => Shell::PowerShell,
            program => Shell::of_program(host, program).unwrap_or(Shell::Posix),
        }
    }

    /// 主机 `host` 上新开的终端用哪种 shell：看握手里 kuaid 说的默认 shell（[`crate::protocol::Hello`] 的
    /// `machine`、`os`、`shell`）。旧版 kuaid 不说：Windows 按 PowerShell，别的按 sh 一类。
    pub fn of_host(host: &str, os: &str, shell: &str) -> Shell {
        match os {
            "windows" => Shell::of_windows_program(host, shell),
            _ => Shell::of_program(host, shell).unwrap_or(Shell::Posix),
        }
    }

    /// 引用提示词的那一段。没有写法的（插件没写 `var`）是空的，提示词改成粘贴（[`Launch::prompt_via`]）。
    pub fn prompt_ref(self) -> String {
        self.def().var.replace("{name}", PROMPT_ENV)
    }

    /// 程序和参数（`argv`）拼成在这种 shell 里输入的一行，每个词按它的规矩加引号：PowerShell 里程序
    /// 要加引号时前面加调用运算符 `&`（不然引号里的只是一个字符串，不运行）；cmd 用双引号。没有可靠
    /// 写法的词返回 Err(那个词)：换行（会提前回车），PowerShell、cmd 里的 `"`（Windows PowerShell 5.1
    /// 传给原生程序时不转义），cmd 里的 `%`（会被展开）。
    pub fn argv_line(self, argv: &[String]) -> Result<String, String> {
        self.words_line(argv, true)
    }

    /// 同 [`Self::argv_line`]，只有参数（跟在已经写好的程序后面）：第一个词不是程序，PowerShell 里
    /// 不加 `&`。
    pub fn args_line(self, args: &[String]) -> Result<String, String> {
        self.words_line(args, false)
    }

    /// 命令里的程序那个词加了引号（路径里有空格）时换成这种 shell 运行它的写法：PowerShell 里引号里的只是一个
    /// 字符串，前面要有 `&`。只动认得的程序和写着 `.exe` 这类后缀的，`"文字" | clip` 不动。
    fn callable(self, command: &str) -> String {
        let def = self.def();
        let quoted = program_span(command).filter(|(start, _)| {
            !def.call.is_empty() && command[*start..].starts_with(['"', '\''])
        });
        let Some((start, end)) = quoted else {
            return command.to_string();
        };
        let word = &command[start..end];
        let inner = unquote(word);
        let runs = Program::of_command(command).is_some()
            || [".exe", ".cmd", ".bat", ".ps1", ".com"]
                .iter()
                .any(|ext| inner.to_ascii_lowercase().ends_with(ext));
        if !runs {
            return command.to_string();
        }
        // 引用着变量的照原样；别的照这种 shell 的规矩重新加引号（Nushell 的双引号里反斜杠要转义）
        let word = match inner.contains(['$', '`']) {
            true => word.to_string(),
            false => def.quote.word(&inner).unwrap_or_else(|| word.to_string()),
        };
        let called = def.call.replacen("{word}", &word, 1);
        format!("{}{called}{}", &command[..start], &command[end..])
    }

    fn words_line(self, words: &[String], program_first: bool) -> Result<String, String> {
        let def = self.def();
        let mut out = Vec::new();
        for (index, word) in words.iter().enumerate() {
            if def.quote.plain(word) {
                out.push(word.clone());
                continue;
            }
            let refused = word.contains(['\n', '\r'])
                || (def.quote == Quote::PowerShell && word.contains('"'));
            let quoted = (def.quote.word(word))
                .filter(|_| !refused)
                .ok_or_else(|| word.clone())?;
            out.push(match index == 0 && program_first && !def.call.is_empty() {
                true => def.call.replacen("{word}", &quoted, 1),
                false => quoted,
            });
        }
        Ok(out.join(" "))
    }
}

impl Launch {
    /// 提示词在这种 shell 里实际怎么交给程序：PowerShell、cmd 里作为参数传，要经过 PowerShell 的
    /// 原生传参、`.cmd` 垫片的 cmd 解析，引号、`&`、`%` 没法保证原样到达，一律改成程序起来以后
    /// 粘贴。只有运行结束即退出的 `opencode run`（必须带消息）在 PowerShell 里仍作为参数传。
    pub fn prompt_via(&self, shell: Shell) -> PromptVia {
        match (self.prompt, shell) {
            (PromptVia::Arg, Shell::Cmd) => PromptVia::Paste,
            (PromptVia::Arg, Shell::PowerShell) if !self.exits => PromptVia::Paste,
            // Windows 上 npm 装的程序是 `.cmd`，还要过一遍 cmd
            (PromptVia::Arg, Shell::Other(_)) if cfg!(windows) => PromptVia::Paste,
            (PromptVia::Arg, Shell::Other(rule)) => {
                let written = match self.prompt_place() {
                    Place::Dashes | Place::Equals(_) => &rule.def.var,
                    Place::Flag(_) | Place::Last => &rule.def.spaced,
                };
                match written.is_empty() {
                    true => PromptVia::Paste,
                    false => PromptVia::Arg,
                }
            }
            (via, _) => via,
        }
    }

    /// 带着提示词 `prompt` 时用的：没写的不留位置（`agy -i " "` 会当成说了一句空的），太长的不当参数传、等程序起来
    /// 以后粘贴。运行完就退出的没法粘贴，照旧。
    pub fn carrying(mut self, prompt: &str) -> Launch {
        if (prompt.trim().is_empty() || prompt.len() > ARG_MAX) && !self.exits {
            self.prompt = PromptVia::Paste;
        }
        self
    }

    /// 在这种 shell 里送不到提示词：运行结束即退出的程序（`opencode run`）只能在命令行里带上提示词，
    /// cmd 里作为参数传不安全（见 [`Launch::prompt_via`]），粘贴又来不及（程序已经带着空消息运行了）。
    pub fn unreachable_in(&self, shell: Shell) -> bool {
        self.exits && self.prompt == PromptVia::Arg && self.prompt_via(shell) == PromptVia::Paste
    }

    /// kuaid 替用户输入的整行：[`Launch::line`] 之外再加程序表里界面上不写的参数（[`Args::typed`]）。
    pub fn typed_line(&self, shell: Shell) -> String {
        self.typed().line(shell)
    }

    /// 命令加上程序表里界面上不写的参数（[`Args::typed`]）。
    pub fn typed(&self) -> Launch {
        let mut launch = self.clone();
        let typed = Program::with_args(&launch.command).and_then(|program| program.args());
        if let Some(typed) = typed
            .map(|args| args.typed)
            .filter(|typed| !typed.is_empty())
        {
            launch.command.push(' ');
            launch.command.push_str(typed);
        }
        launch
    }

    /// 换成运行环境包好的命令 `outer`：看不出里面是哪家了，提示词怎么传照原来的写。`last`：里面的参数在最后，
    /// 提示词能接着写；不能的改成粘贴。
    pub fn wrapped(&self, outer: String, last: bool) -> Launch {
        Launch {
            command: outer,
            prompt: match last {
                true => self.prompt,
                false => PromptVia::Paste,
            },
            prompt_flag: match self.prompt_place() {
                Place::Dashes => "--".to_string(),
                Place::Equals(flag) | Place::Flag(flag) => flag.to_string(),
                Place::Last => String::new(),
            },
            exits: self.exits,
        }
    }

    /// 在 shell 里输入的整行。提示词是粘贴的（含 [`Launch::prompt_via`] 改成粘贴的）就只有命令。
    ///
    /// 提示词以 `-` 开头（Markdown 列表）时不能被程序当成选项：照程序表的 [`PromptArg`]，`--` 后面跟、
    /// 用等号连着，别的在前面补一个空格。
    pub fn line(&self, shell: Shell) -> String {
        let command = shell.callable(&self.command);
        if self.prompt_via(shell) == PromptVia::Paste {
            return command;
        }
        let reference = shell.prompt_ref();
        let spaced = shell.def().spaced.replace("{name}", PROMPT_ENV);
        match self.prompt_place() {
            Place::Dashes => format!("{command} -- {reference}"),
            Place::Equals(flag) => format!("{command} {flag}={reference}"),
            Place::Flag(flag) => format!("{command} {flag} {spaced}"),
            Place::Last => format!("{command} {spaced}"),
        }
    }

    fn prompt_place(&self) -> Place<'_> {
        let prompt = Program::with_args(&self.command)
            .and_then(|program| program.args())
            .map(|args| args.prompt);
        match (self.prompt_flag.as_str(), prompt) {
            ("--", _) | ("", Some(PromptArg::Dashes)) => Place::Dashes,
            ("", _) => Place::Last,
            (flag, Some(PromptArg::Equals(equals))) if flag == equals => Place::Equals(flag),
            (flag, _) => Place::Flag(flag),
        }
    }
}

/// 提示词写在命令的哪里。
enum Place<'a> {
    /// `--` 后面
    Dashes,
    /// `--prompt=…`
    Equals(&'a str),
    /// 选项后面，前面补空格
    Flag(&'a str),
    /// 最后，前面补空格
    Last,
}

/// `words` 里决定「需要确认时」的参数（`flags` 见 [`Program::confirm_flags`]）：从第几个词起、占几个词、
/// 名字、值。`--` 后面的不看。
fn confirm_at<'a>(
    words: &[&'a str],
    flags: &[(&str, bool)],
) -> Vec<(usize, usize, &'a str, &'a str)> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(word) = words.get(at).copied().filter(|word| *word != "--") {
        let (name, given) = match word.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (word, None),
        };
        let valued = (flags.iter()).find_map(|(flag, valued)| (*flag == name).then_some(*valued));
        let one = match (valued, given) {
            (Some(true), None) => words.get(at + 1).map(|value| (2, *value)),
            (Some(true), Some(value)) => Some((1, value)),
            (Some(false), None) => Some((1, "")),
            _ => None,
        };
        if let Some((len, value)) = one {
            found.push((at, len, name, value));
        }
        at += one.map_or(1, |(len, _)| len);
    }
    found
}

/// 命令的各个词（[`word_spans`]），和程序后面的第一个是第几个。
fn after_program(command: &str) -> (Vec<(usize, usize, String)>, usize) {
    let words = word_spans(command);
    let from = program_span(command)
        .and_then(|(_, end)| words.iter().position(|(_, at, _)| *at == end))
        .map_or(0, |at| at + 1);
    (words, from)
}

/// 命令 `command` 自己写着「需要确认时」怎么办：是哪一种，对不上的是里面的 None。没写的是 None。
pub fn own_confirm(program: Program, command: &str) -> Option<Option<Confirm>> {
    let flags = program.confirm_flags();
    let set = |words: &[&str]| -> Vec<(String, String)> {
        let mut set: Vec<_> = (confirm_at(words, &flags).into_iter())
            .map(|(_, _, name, value)| (name.to_string(), value.to_string()))
            .collect();
        set.sort_unstable();
        set.dedup();
        set
    };
    let (words, from) = after_program(command);
    let words: Vec<&str> = (words[from..].iter())
        .map(|(_, _, word)| word.as_str())
        .collect();
    let own = set(&words);
    if own.is_empty() {
        return None;
    }
    Some(Confirm::CHOICES.into_iter().find(|choice| {
        let args = program.confirm_args(*choice);
        args.is_some_and(|args| set(&args.split_whitespace().collect::<Vec<_>>()) == own)
    }))
}

/// 命令 `command` 里自己写着的「需要确认时」的参数去掉。要换一种的先去掉：两条都写着，Claude Code 只认
/// `--dangerously-skip-permissions`（2.1.357 实测），Codex 报错退出。
pub fn without_confirm(program: Program, command: &str) -> String {
    let (words, from) = after_program(command);
    let list: Vec<&str> = (words[from..].iter())
        .map(|(_, _, word)| word.as_str())
        .collect();
    let mut drop = vec![false; words.len()];
    for (at, len, ..) in confirm_at(&list, &program.confirm_flags()) {
        drop[from + at..from + at + len].fill(true);
    }
    drop_words(command, &words, &drop)
}

/// 命令 `command` 换成「需要确认时」选 `confirm`；按程序设置、这家没有这一种的原样。
pub fn with_confirm(program: Program, command: &str, confirm: Confirm) -> String {
    match program.confirm_args(confirm) {
        None | Some("") => command.to_string(),
        Some(args) => format!("{} {args}", without_confirm(program, command)),
    }
}

/// 在预设的命令 `base` 后面加上模型、思考深度、「需要确认时」的参数，照程序表里这家的写法
/// （[`Args`]）。选了确认方式的，`base` 里自己写着的去掉。
///
/// `program` 是 None（认不出、没写参数写法的程序）时什么都不加，提示词用粘贴的。`model`、`effort` 空着
/// 是不指定。这个程序没有对应写法的 `confirm`（[`Program::confirm_args`] 是 None）当成「按程序设置」。
pub fn compose(
    base: &str,
    program: Option<Program>,
    model: &str,
    effort: &str,
    confirm: Confirm,
) -> Launch {
    let base = base.trim();
    let (model, effort) = (model.trim(), effort.trim());
    let Some((program, args)) = program.and_then(|program| Some((program, program.args()?))) else {
        return Launch {
            command: base.to_string(),
            prompt: PromptVia::Paste,
            prompt_flag: String::new(),
            exits: false,
        };
    };
    let confirm = program.confirm_args(confirm).unwrap_or("");
    let bare = match confirm.is_empty() {
        true => base.to_string(),
        false => without_confirm(program, base),
    };
    let base = bare.as_str();
    let mut command = base.to_string();
    let mut prompt_flag = program.prompt_flag();
    let mut exits = false;
    fn add(command: &mut String, text: &str) {
        if !text.is_empty() {
            command.push(' ');
            command.push_str(text);
        }
    }
    match args.model {
        ModelArg::Flags {
            model: model_flag,
            effort: effort_arg,
        } => {
            if !model.is_empty() {
                add(&mut command, &format!("{model_flag} {}", shell_word(model)));
            }
            // 程序没有思考深度的参数（插件带来的程序没写）：选了也不加
            let has_flag = effort_arg != EffortArg::Flag("");
            if !effort.is_empty() && has_flag && program.effort_in_model(model).is_none() {
                let arg = match effort_arg {
                    EffortArg::Flag(flag) => format!("{flag} {}", shell_word(effort)),
                    EffortArg::Config(key) => {
                        format!("-c {}", shell_word(&format!("{key}={effort}")))
                    }
                };
                add(&mut command, &arg);
            }
        }
        // 交互界面没有模型参数：指定了模型只能用 `run`（运行结束即退出），思考深度写在模型名后面。
        // 预设的命令里程序名后面的参数是给交互界面的，`run` 不一定认，不带过去
        ModelArg::Run if !model.is_empty() => {
            let end = program_span(base).map_or(base.len(), |(_, end)| end);
            command = base[..end].to_string();
            let variant = match effort.is_empty() {
                true => String::new(),
                false => format!("#{effort}"),
            };
            let model = shell_word(&format!("{model}{variant}"));
            add(&mut command, &format!("run -m {model}"));
            // 预设选了哪个服务照带：列模型、交互界面用的也是它
            command.push_str(&server_args(base));
            prompt_flag = "";
            exits = true;
        }
        ModelArg::Run => {}
    }
    add(&mut command, confirm);
    Launch {
        command,
        prompt: PromptVia::Arg,
        prompt_flag: prompt_flag.to_string(),
        exits,
    }
}

/// [`compose`] 反过来：`command` 是预设的命令 `base` 原样、或加上模型和思考深度拼出来的（新建会话页
/// 开的终端），认出加的模型、思考深度（没加的是空的）。照认出的再拼一遍和 `command` 一字不差才算；
/// 不是这样拼出来的是 None。
pub fn model_in(base: &str, command: &str) -> Option<(String, String)> {
    let command = command.trim();
    if command == base.trim() {
        return Some((String::new(), String::new()));
    }
    let program = Program::with_args(base)?;
    // 只看预设命令后面加的：预设里原有的 `--model`、`-c` 不算
    let all = words(command.strip_prefix(base.trim()).unwrap_or(command));
    let after = |flag: &str| {
        let at = all.iter().position(|word| word == flag)?;
        all.get(at + 1).cloned()
    };
    let (model, effort) = match program.args()?.model {
        ModelArg::Flags {
            model,
            effort: EffortArg::Flag(effort),
        } => (after(model), after(effort)),
        ModelArg::Flags {
            model,
            effort: EffortArg::Config(key),
        } => {
            let key = format!("{key}=");
            let effort = (all.windows(2))
                .filter(|pair| pair[0] == "-c")
                .find_map(|pair| pair[1].strip_prefix(key.as_str()))
                .map(str::to_string);
            (after(model), effort)
        }
        ModelArg::Run => match after("-m") {
            Some(spec) => match spec.split_once('#') {
                Some((model, effort)) => (Some(model.to_string()), Some(effort.to_string())),
                None => (Some(spec), None),
            },
            None => (None, None),
        },
    };
    let (model, effort) = (model.unwrap_or_default(), effort.unwrap_or_default());
    let again = compose(base, Some(program), &model, &effort, Confirm::default()).command;
    (again == command).then_some((model, effort))
}

/// 人写的命令（任务的「将运行」切到「自定义」）：原样运行，不加模型、思考深度、「需要确认时」的
/// 参数，只按运行的是哪个程序决定提示词怎么给，和 [`compose`] 一样（[`PromptArg`]）：`opencode run`
/// 直接跟在最后、运行结束即退出，认不出的程序启动以后粘贴进去。换行当成空格（命令是一行输入的）。
pub fn custom_launch(text: &str) -> Launch {
    let command = text.replace(['\r', '\n'], " ").trim().to_string();
    let Some(program) = Program::with_args(&command) else {
        return Launch {
            command,
            prompt: PromptVia::Paste,
            prompt_flag: String::new(),
            exits: false,
        };
    };
    let run = program.effort_needs_model() && subcommand(&command) == Some("run");
    let (prompt_flag, exits) = match run {
        true => ("", true),
        false => (program.prompt_flag(), false),
    };
    Launch {
        command,
        prompt: PromptVia::Arg,
        prompt_flag: prompt_flag.to_string(),
        exits,
    }
}

/// 程序名后面的第一个词（`opencode run -m …` 的 `run`）。
fn subcommand(command: &str) -> Option<&str> {
    let (_, end) = program_span(command)?;
    let rest = command[end..].trim_start();
    let word = &rest[..word_len(rest)];
    (!word.is_empty()).then_some(word)
}

/// 命令里选服务的参数（程序表的 [`crate::program::Server`]，` --standalone`、` --server <网址>`，带前面的
/// 空格、原样）：列模型、运行任务都照带，连的是同一个服务。程序没有服务、没写的是空的。
pub fn server_args(command: &str) -> String {
    let mut out = String::new();
    let Some(server) =
        Program::of_command(command).and_then(|program| program.spec().term.server.as_ref())
    else {
        return out;
    };
    let Some((_, end)) = program_span(command) else {
        return out;
    };
    let words = word_spans(command);
    let mut i = (words.iter())
        .position(|(_, word_end, _)| *word_end == end)
        .map_or(words.len(), |at| at + 1);
    let url_eq = format!("{}=", server.url);
    while let Some((start, stop, word)) = words.get(i) {
        let text = &command[*start..*stop];
        if word == server.standalone || word.starts_with(&url_eq) {
            out.push(' ');
            out.push_str(text);
        } else if word == server.url
            && let Some((from, to, _)) = words.get(i + 1)
        {
            out.push(' ');
            out.push_str(text);
            out.push(' ');
            out.push_str(&command[*from..*to]);
            i += 1;
        }
        i += 1;
    }
    out
}

/// 命令加上自己起服务的参数（[`crate::program::Server::standalone`]）：不连这台电脑上已在运行的后台
/// 服务（主机设了代理、选了以 `--standalone` 启动时 kuaid 输入前加，见 `Store::opencode_standalone`）。
/// 程序没有服务、不连服务的子命令、已选了服务的原样返回。
pub fn standalone(command: &str) -> String {
    let Some(server) =
        Program::of_command(command).and_then(|program| program.spec().term.server.as_ref())
    else {
        return command.to_string();
    };
    let url_eq = format!("{}=", server.url);
    let keep = subcommand(command).is_some_and(|word| server.skip.contains(&word))
        || command.split_whitespace().any(|word| {
            word == server.standalone || word == server.url || word.starts_with(&url_eq)
        });
    match keep {
        true => command.to_string(),
        false => format!("{} {}", command.trim_end(), server.standalone),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 序号_取没用过的最小的() {
        let keys = vec![
            term_key("/srv/app", 1),
            term_key("/srv/app", 3),
            term_key("/srv/other", 2),
        ];
        assert_eq!(next_number(&keys, "/srv/app"), 2);
        assert_eq!(next_number(&keys, "/srv/app/"), 2);
        assert_eq!(next_number(&keys, "/srv/new"), 1);
        let keys = vec![term_key("C:/Work/App", 1)];
        assert_eq!(next_number(&keys, "c:\\work\\app"), 2, "Windows 不分大小写");
    }

    #[test]
    fn 按主机实际的_shell_引用() {
        assert_eq!(
            Shell::of_windows_program("", r"C:\Windows\System32\cmd.exe"),
            Shell::Cmd
        );
        assert_eq!(
            Shell::of_windows_program("", r"C:\Program Files\Git\bin\bash.exe"),
            Shell::Posix
        );
        assert_eq!(
            Shell::of_windows_program("", r"C:\Program Files\PowerShell\7\pwsh.exe"),
            Shell::PowerShell
        );
        // 旧版 kuaid 不说：照它默认的 PowerShell
        assert_eq!(Shell::of_host("", "windows", ""), Shell::PowerShell);
        assert_eq!(Shell::of_host("", "linux", ""), Shell::Posix);
        assert_eq!(
            Shell::of_host("", "linux", "/usr/bin/pwsh"),
            Shell::PowerShell
        );
        assert_eq!(Shell::of_host("", "linux", "/opt/xonsh"), Shell::Posix);
    }

    #[test]
    fn 插件带来的_shell_照它的写法() {
        let nu = crate::shell::tests::install(crate::shell::tests::nu());
        assert_eq!(Shell::of_host("", "linux", "/usr/bin/nu"), nu);
        let argv = |list: &[&str]| -> Vec<String> { list.iter().map(|w| w.to_string()).collect() };
        let words = argv(&["/opt/my tool/x", "a b", "it's \"q\"", "-n=1", "a/b:1", ""]);
        assert_eq!(
            nu.argv_line(&words).unwrap(),
            r#"^'/opt/my tool/x' 'a b' "it's \"q\"" '-n=1' a/b:1 ''"#
        );
        assert_eq!(nu.args_line(&argv(&["a b"])).unwrap(), "'a b'");
        assert_eq!(nu.argv_line(&argv(&["x", "a\nb"])), Err("a\nb".into()));
        // 第一句话：Windows 上还要过一遍 cmd，一律粘贴
        let line = |command: &str, flag: &str| {
            let launch = Launch {
                command: command.into(),
                prompt: PromptVia::Arg,
                prompt_flag: flag.into(),
                exits: false,
            };
            (launch.line(nu), launch.prompt_via(nu))
        };
        for (command, flag, tail) in [
            ("claude", "", " -- ($env.KUAI_TASK_PROMPT)"),
            ("opencode", "--prompt", " --prompt=($env.KUAI_TASK_PROMPT)"),
            ("bot", "-p", " -p $\" ($env.KUAI_TASK_PROMPT)\""),
            ("bot", "", " $\" ($env.KUAI_TASK_PROMPT)\""),
        ] {
            let expected = match cfg!(windows) {
                true => (command.to_string(), PromptVia::Paste),
                false => (format!("{command}{tail}"), PromptVia::Arg),
            };
            assert_eq!(line(command, flag), expected);
        }
        // 没写怎么补空格的，要补的地方改成粘贴
        let nu = crate::shell::tests::install(crate::shell::Def {
            spaced: String::new(),
            ..crate::shell::tests::nu()
        });
        let launch = Launch {
            command: "bot".into(),
            prompt: PromptVia::Arg,
            prompt_flag: "-p".into(),
            exits: false,
        };
        assert_eq!(launch.prompt_via(nu), PromptVia::Paste);
    }

    #[test]
    fn 程序和参数按各家_shell_加引号() {
        let argv = |list: &[&str]| list.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        let words = argv(&[r"C:\Program Files\Tool\x.exe", "a b", "it's", "--n=1"]);
        assert_eq!(
            Shell::PowerShell.argv_line(&words).unwrap(),
            r"& 'C:\Program Files\Tool\x.exe' 'a b' 'it''s' --n=1"
        );
        assert_eq!(
            Shell::Cmd.argv_line(&words).unwrap(),
            r#""C:\Program Files\Tool\x.exe" "a b" "it's" --n=1"#
        );
        assert_eq!(
            Shell::Posix
                .argv_line(&argv(&["/opt/my tool/x", "a b", "it's"]))
                .unwrap(),
            r"'/opt/my tool/x' 'a b' 'it'\''s'"
        );
        // 不用加引号的照原样；PowerShell 里程序不加引号时不加 &
        assert_eq!(
            Shell::PowerShell
                .argv_line(&argv(&["npm", "run", "dev"]))
                .unwrap(),
            "npm run dev"
        );
        // 没有可靠写法的拒绝
        assert!(Shell::Cmd.argv_line(&argv(&["echo", "100%"])).is_err());
        assert!(
            Shell::PowerShell
                .argv_line(&argv(&["echo", r#"a"b"#]))
                .is_err()
        );
        assert!(Shell::Posix.argv_line(&argv(&["echo", "a\nb"])).is_err());
        assert!(Shell::Posix.argv_line(&argv(&["echo", r#"a"b"#])).is_ok());
        // 只有参数：第一个词不是程序，PowerShell 里不加 &
        assert_eq!(
            Shell::PowerShell.args_line(&argv(&["a b", "c"])).unwrap(),
            "'a b' c"
        );
    }

    #[test]
    fn 命令里程序的路径加了引号_照各家_shell_的写法运行() {
        let typed = |shell: Shell, command: &str| {
            Launch {
                command: command.into(),
                prompt: PromptVia::Paste,
                prompt_flag: String::new(),
                exits: false,
            }
            .line(shell)
        };
        let nu = crate::shell::tests::install(crate::shell::tests::nu());
        let command = r#""C:/my bin/claude.exe" --model opus"#;
        assert_eq!(
            typed(Shell::PowerShell, command),
            "& 'C:/my bin/claude.exe' --model opus"
        );
        assert_eq!(typed(nu, command), "^'C:/my bin/claude.exe' --model opus");
        assert_eq!(typed(Shell::Posix, command), command);
        assert_eq!(typed(Shell::Cmd, command), command);
        // 前面设着变量的（输入前会提出来）、写着 .exe 的别的程序
        assert_eq!(
            typed(Shell::PowerShell, "CODEX_HOME=~/b 'D:/a b/codex'"),
            "CODEX_HOME=~/b & 'D:/a b/codex'"
        );
        assert_eq!(
            typed(Shell::PowerShell, r"'D:\a b\tool.exe' x"),
            r"& 'D:\a b\tool.exe' x"
        );
        // 一句文字、已经写着调用运算符的、不加引号的原样
        for kept in ["\"看改动\" | clip", "& 'D:/a b/claude.exe'", "claude 'a b'"] {
            assert_eq!(typed(Shell::PowerShell, kept), kept);
        }
    }

    fn line(base: &str, model: &str, effort: &str, confirm: Confirm) -> String {
        compose(base, Program::with_args(base), model, effort, confirm).line(Shell::Posix)
    }

    #[test]
    fn 从拼好的命令认出加的模型和思考深度() {
        let pair = |model: &str, effort: &str| Some((model.to_string(), effort.to_string()));
        for (base, model, effort) in [
            ("claude --settings x.json", "opus", "high"),
            ("codex --no-alt-screen", "gpt-6", "xhigh"),
            ("codex -c x=1", "gpt-6", "high"),
            ("claude --model sonnet", "opus", "high"),
            ("opencode", "openai/gpt-6", "high"),
            ("agy", "gemini-4", ""),
            ("claude", "my model", ""),
        ] {
            let command = compose(
                base,
                Program::with_args(base),
                model,
                effort,
                Confirm::default(),
            );
            assert_eq!(
                model_in(base, &command.command),
                pair(model, effort),
                "{base}"
            );
        }
        assert_eq!(model_in("claude", "claude"), pair("", ""), "原样的");
        assert_eq!(model_in("claude", "codex -m x"), None, "别的预设");
        assert_eq!(
            model_in("claude", "claude --model x --verbose"),
            None,
            "后面又加了别的"
        );
    }

    #[test]
    fn opencode_选的服务_列模型和运行任务照带() {
        assert_eq!(server_args("opencode --standalone"), " --standalone");
        assert_eq!(
            server_args("X=1 opencode --server http://h:4096 --x"),
            " --server http://h:4096"
        );
        assert_eq!(
            server_args("opencode --server=http://h"),
            " --server=http://h"
        );
        assert_eq!(server_args("claude --server x"), "");
        let run = compose(
            "opencode --server http://h:4096",
            Some(Program::OPENCODE),
            "a/b",
            "",
            Confirm::ReadOnly,
        );
        assert!(run.exits);
        assert!(run.command.starts_with("opencode run -m a/b"));
        assert!(run.command.ends_with(" --server http://h:4096"));
    }

    #[test]
    fn 命令提示符里送不到_opencode_run_的提示词() {
        let run = compose(
            "opencode",
            Some(Program::OPENCODE),
            "a/b",
            "",
            Confirm::ReadOnly,
        );
        assert!(run.unreachable_in(Shell::Cmd));
        assert!(!run.unreachable_in(Shell::PowerShell));
        assert!(!run.unreachable_in(Shell::Posix));
        let tui = compose(
            "opencode",
            Some(Program::OPENCODE),
            "",
            "",
            Confirm::ReadOnly,
        );
        assert!(!tui.unreachable_in(Shell::Cmd));
    }

    #[test]
    fn 认出是哪个工具() {
        assert_eq!(Program::with_args("claude"), Some(Program::CLAUDE));
        assert_eq!(Program::with_args("claude -c"), Some(Program::CLAUDE));
        assert_eq!(
            Program::with_args("codex --no-alt-screen"),
            Some(Program::CODEX)
        );
        assert_eq!(Program::with_args("opencode"), Some(Program::OPENCODE));
        assert_eq!(Program::with_args("agy"), Some(Program::AGY));
        // 前面的环境变量、env 跳过
        assert_eq!(
            Program::with_args("CLAUDE_CONFIG_DIR=~/.claude-finn claude"),
            Some(Program::CLAUDE)
        );
        assert_eq!(
            Program::with_args("env A=1 B=\"x y\" codex"),
            Some(Program::CODEX)
        );
        // 带目录、带后缀、带引号、大小写
        assert_eq!(
            Program::with_args("~/.local/bin/claude"),
            Some(Program::CLAUDE)
        );
        assert_eq!(
            Program::with_args(r#""C:\Program Files\nodejs\Codex.CMD" --no-alt-screen"#),
            Some(Program::CODEX)
        );
        assert_eq!(Program::with_args("claude.exe"), Some(Program::CLAUDE));
        // 认不出的
        assert_eq!(Program::with_args("npm run dev"), None);
        assert_eq!(Program::with_args("devbot chat"), None);
        assert_eq!(Program::with_args("claude-wrapper"), None);
        assert_eq!(Program::with_args(""), None);
        assert_eq!(Program::with_args("A=1"), None);
        // 参数里出现的不算
        assert_eq!(Program::with_args("echo claude"), None);
    }

    #[test]
    fn 命令前面的环境变量和程序那个词() {
        let pair = |name: &str, value: &str| (name.to_string(), value.to_string());
        assert_eq!(
            command_env("CLAUDE_CONFIG_DIR=~/.claude-finn claude --x"),
            vec![pair("CLAUDE_CONFIG_DIR", "~/.claude-finn")]
        );
        assert_eq!(
            command_env("env A=1 B=\"x y\" C='z' codex A=2"),
            vec![pair("A", "1"), pair("B", "x y"), pair("C", "z")]
        );
        assert_eq!(command_env("claude --settings '{\"env\":{}}'"), vec![]);
        assert_eq!(command_env(""), vec![]);
        assert_eq!(program_word("A=1 env opencode --x"), Some("opencode"));
        assert_eq!(
            program_word(r#""C:\Program Files\agy\agy.exe" -i"#),
            Some(r#""C:\Program Files\agy\agy.exe""#)
        );
        assert_eq!(program_word("A=1"), None);
        assert_eq!(
            program_prefix(" A=1 env opencode --x"),
            Some("A=1 env opencode")
        );
        // 会问信任的、能读模型列表的
        assert!(Program::CLAUDE.asks_trust() && !Program::OPENCODE.asks_trust());
        assert!(!Program::CLAUDE.lists_models() && Program::AGY.lists_models());
    }

    fn settings_env_in(args: &[String]) -> Vec<(String, String)> {
        settings_env(args, None)
    }

    #[test]
    fn 相对路径的_settings_按进程的工作目录读() {
        let dir = std::env::temp_dir().join(format!("fr-settings-rel-{}", std::process::id()));
        let other = dir.join("other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(
            dir.join("x.json"),
            r#"{"env":{"CLAUDE_CONFIG_DIR":"/mine"}}"#,
        )
        .unwrap();
        // kuaid 自己的目录里同名的别的文件不能被读到
        std::fs::write(
            other.join("x.json"),
            r#"{"env":{"CLAUDE_CONFIG_DIR":"/wrong"}}"#,
        )
        .unwrap();
        let args = ["claude", "--settings", "./x.json"].map(String::from);
        let pair = ("CLAUDE_CONFIG_DIR".to_string(), "/mine".to_string());
        assert_eq!(settings_env(&args, Some(&dir)), [pair]);
        // 取不到工作目录：不猜
        assert!(settings_env(&args, None).is_empty());
        // 目录不是普通文件
        let args = ["claude", "--settings", "other"].map(String::from);
        assert!(settings_env(&args, Some(&dir)).is_empty());
        // 太大的不读
        let big = format!(
            r#"{{"env":{{"A":"{}"}}}}"#,
            "x".repeat(SETTINGS_MAX as usize)
        );
        std::fs::write(dir.join("big.json"), big).unwrap();
        let args = ["claude", "--settings", "big.json"].map(String::from);
        assert!(settings_env(&args, Some(&dir)).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn claude_code_的_settings_里设的环境变量() {
        let pair = |name: &str, value: &str| (name.to_string(), value.to_string());
        let args = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // 不是字符串的值不要
        assert_eq!(
            settings_env_in(&args(&[
                "claude",
                "--settings",
                r#"{"env":{"CLAUDE_CONFIG_DIR":"C:\\Users\\u\\.claude-x","N":1}}"#,
                "-c"
            ])),
            [pair("CLAUDE_CONFIG_DIR", r"C:\Users\u\.claude-x")]
        );
        assert_eq!(
            settings_env_in(&args(&[
                "claude",
                "--settings",
                r#"{"env":{"A":"1"}}"#,
                r#"--settings={"env":{"A":"2"}}"#
            ])),
            [pair("A", "2")]
        );
        // 给的是文件
        let dir = std::env::temp_dir().join(format!("fr-settings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        std::fs::write(
            &file,
            r#"{"model":"opus","env":{"CLAUDE_CONFIG_DIR":"/c"}}"#,
        )
        .unwrap();
        let found = settings_env_in(&args(&["claude", "--settings", &file.to_string_lossy()]));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(found, [pair("CLAUDE_CONFIG_DIR", "/c")]);
        // 没有、读不了、不是 JSON、没有值
        assert!(settings_env_in(&args(&["claude", "-c"])).is_empty());
        assert!(settings_env_in(&args(&["claude", "--settings", "/没有这个文件"])).is_empty());
        assert!(settings_env_in(&args(&["claude", "--settings", "{x"])).is_empty());
        assert!(settings_env_in(&args(&["claude", "--settings"])).is_empty());
        assert!(
            settings_env_in(&args(&["claude", "--settingsx", r#"{"env":{"A":"1"}}"#])).is_empty()
        );
    }

    #[test]
    fn 预设命令里_settings_设的环境变量() {
        let pair = |name: &str, value: &str| (name.to_string(), value.to_string());
        assert_eq!(
            command_settings_env(
                r#"claude --settings '{"env":{"CLAUDE_CONFIG_DIR":"C:\\Users\\u\\.claude-x"}}' -c"#,
                None
            ),
            [pair("CLAUDE_CONFIG_DIR", r"C:\Users\u\.claude-x")]
        );
        assert_eq!(
            command_settings_env(r#"claude --settings='{"env":{"A":"1"}}'"#, None),
            [pair("A", "1")]
        );
        assert!(command_settings_env("CLAUDE_CONFIG_DIR=/x claude", None).is_empty());
        assert!(command_settings_env("", None).is_empty());
    }

    #[test]
    fn 各个工具的写法() {
        // 和原型里「将运行」那一行一样
        assert_eq!(
            line("claude", "fable", "high", Confirm::ReadOnly),
            r#"claude --model fable --effort high --permission-mode plan -- "$KUAI_TASK_PROMPT""#
        );
        assert_eq!(
            line(
                "codex --no-alt-screen",
                "gpt-6.2-sol",
                "xhigh",
                Confirm::Default
            ),
            r#"codex --no-alt-screen -m gpt-6.2-sol -c model_reasoning_effort=xhigh -- "$KUAI_TASK_PROMPT""#
        );
        assert_eq!(
            line("agy", "", "", Confirm::AcceptEdits),
            r#"agy --mode accept-edits -i " $KUAI_TASK_PROMPT""#
        );
        assert_eq!(
            line("agy", "gemini-4", "max", Confirm::Auto),
            r#"agy --model gemini-4 --effort max --mode auto -i " $KUAI_TASK_PROMPT""#
        );
        assert_eq!(
            line(
                "CLAUDE_CONFIG_DIR=~/.claude-finn claude",
                "opus",
                "medium",
                Confirm::AcceptEdits
            ),
            r#"CLAUDE_CONFIG_DIR=~/.claude-finn claude --model opus --effort medium --permission-mode acceptEdits -- "$KUAI_TASK_PROMPT""#
        );
        // 什么都不指定：只多一个提示词
        assert_eq!(
            line("claude", "", "", Confirm::Default),
            r#"claude -- "$KUAI_TASK_PROMPT""#
        );
        assert_eq!(
            line("codex --no-alt-screen", " ", "", Confirm::SkipAll),
            r#"codex --no-alt-screen --dangerously-bypass-approvals-and-sandbox -- "$KUAI_TASK_PROMPT""#
        );
    }

    #[test]
    fn 替用户输入时_codex_不问更新() {
        let codex = compose(
            "codex --no-alt-screen",
            Some(Program::CODEX),
            "",
            "",
            Confirm::Default,
        );
        assert_eq!(
            codex.typed_line(Shell::Posix),
            r#"codex --no-alt-screen -c check_for_update_on_startup=false -- "$KUAI_TASK_PROMPT""#
        );
        // PowerShell 里提示词起来以后粘贴：命令里只多这个参数
        assert_eq!(
            codex.typed_line(Shell::PowerShell),
            "codex --no-alt-screen -c check_for_update_on_startup=false"
        );
        // 界面上「将运行」那一行不变；别的程序不加
        assert!(!codex.line(Shell::Posix).contains("check_for_update"));
        let claude = compose("claude", Some(Program::CLAUDE), "", "", Confirm::Default);
        assert_eq!(claude.typed_line(Shell::Posix), claude.line(Shell::Posix));
    }

    #[test]
    fn 参数里有空格和特殊符号时加引号() {
        // 模型填成「Haiku 5.5」时拼成 `--model Haiku 5.5`，Claude Code 把「5.5」当成第一条消息，
        // 提示词没送到。加了引号是一个参数（程序认不认这个名字另说）
        assert_eq!(
            line("claude", "Haiku 5.5", "low", Confirm::Default),
            r#"claude --model "Haiku 5.5" --effort low -- "$KUAI_TASK_PROMPT""#
        );
        assert_eq!(
            compose(
                "claude",
                Some(Program::CLAUDE),
                "Haiku 5.5",
                "low",
                Confirm::Default
            )
            .line(Shell::PowerShell),
            // PowerShell 里提示词起来以后粘贴
            r#"claude --model "Haiku 5.5" --effort low"#
        );
        // zsh 里不加引号是通配符；别的少见符号也一律加引号
        assert_eq!(
            line("claude", "sonnet[1m]", "", Confirm::Default),
            r#"claude --model "sonnet[1m]" -- "$KUAI_TASK_PROMPT""#
        );
        assert_eq!(
            line("codex", "a,b", "", Confirm::Default),
            r#"codex -m "a,b" -- "$KUAI_TASK_PROMPT""#
        );
        assert_eq!(
            line("agy", "Gemini 4", "max", Confirm::Default),
            r#"agy --model "Gemini 4" --effort max -i " $KUAI_TASK_PROMPT""#
        );
        assert_eq!(
            line("opencode", "openai/gpt 6", "high", Confirm::Default),
            r#"opencode run -m "openai/gpt 6#high" " $KUAI_TASK_PROMPT""#
        );
        // 常见的名字原样
        for model in [
            "haiku",
            "claude-haiku-5-5",
            "gpt-6.2-sol",
            "openai/gpt-6.2-sol#xhigh",
            "provider/@cf/model:free",
        ] {
            assert_eq!(shell_word(model), model);
        }
        // 开头是注释、展开符号的加引号
        assert_eq!(shell_word("#x"), r##""#x""##);
        assert_eq!(shell_word("@x"), r#""@x""#);
        assert_eq!(shell_word("~/x"), r#""~/x""#);
    }

    #[test]
    fn antigravity_模型名里带了思考深度就不再加_effort() {
        // 选了 gemini-4-hydrogen-high、思考深度「低」时，原来拼出两个对不上的说法
        assert_eq!(
            line("agy", "gemini-4-hydrogen-high", "low", Confirm::Default),
            r#"agy --model gemini-4-hydrogen-high -i " $KUAI_TASK_PROMPT""#
        );
        let agy = Program::AGY;
        assert_eq!(agy.effort_in_model("gemini-4-hydrogen-high"), Some("high"));
        assert_eq!(
            agy.effort_in_model("gemini-4-hydrogen-xhigh"),
            Some("xhigh")
        );
        assert_eq!(agy.effort_in_model(" claude-sonnet-5-5-MAX "), Some("max"));
        assert_eq!(agy.effort_in_model("gemini-4-hydrogen"), None);
        assert_eq!(agy.effort_in_model("highest"), None);
        assert_eq!(agy.effort_in_model(""), None);
        // 没选模型、模型名不带档位：照常加 --effort
        assert_eq!(
            line("agy", "", "low", Confirm::Default),
            r#"agy --effort low -i " $KUAI_TASK_PROMPT""#
        );
        // 别的程序不按名字认
        assert_eq!(Program::CLAUDE.effort_in_model("claude-opus-high"), None);
        assert_eq!(
            line("claude", "x-high", "low", Confirm::Default),
            r#"claude --model x-high --effort low -- "$KUAI_TASK_PROMPT""#
        );
    }

    #[test]
    fn 模型名不能有空格和改写的符号() {
        for model in [
            "",
            "haiku",
            "claude-haiku-5-5",
            "sonnet[1m]",
            "  opus  ",
            "it's",
        ] {
            assert_eq!(model_problem(model), None, "{model}");
        }
        for model in [
            "Haiku 5.5",
            "a\tb",
            "\"opus\"",
            "$MODEL",
            "%M%",
            "a!b",
            "a\\b",
            "`x`",
        ] {
            assert!(model_problem(model).is_some(), "{model}");
        }
    }

    #[test]
    fn opencode_选了模型用_run() {
        let launch = compose(
            "opencode",
            Some(Program::OPENCODE),
            "openai/gpt-6-astra",
            "high",
            Confirm::Auto,
        );
        assert_eq!(
            launch.command,
            "opencode run -m openai/gpt-6-astra#high --auto"
        );
        assert!(launch.exits);
        assert_eq!(
            launch.line(Shell::Posix),
            r#"opencode run -m openai/gpt-6-astra#high --auto " $KUAI_TASK_PROMPT""#
        );
        // 没选思考深度：模型名后面不带档位
        assert_eq!(
            line("opencode", "openai/gpt-6-astra", "", Confirm::Default),
            r#"opencode run -m openai/gpt-6-astra " $KUAI_TASK_PROMPT""#
        );
        // 没选模型：交互界面，提示词用 --prompt；思考深度指定不了，不写
        let launch = compose(
            "opencode",
            Some(Program::OPENCODE),
            "",
            "high",
            Confirm::Auto,
        );
        assert_eq!(launch.command, "opencode --auto");
        assert!(!launch.exits);
        assert_eq!(
            launch.line(Shell::Posix),
            r#"opencode --auto --prompt="$KUAI_TASK_PROMPT""#
        );
        // 预设里给交互界面的参数不带到 run 上，选服务的（--standalone、--server）带上
        assert_eq!(
            line(
                "XDG_CONFIG_HOME=~/alt opencode --print-logs --standalone",
                "openai/gpt-6.2-sol",
                "xhigh",
                Confirm::Default
            ),
            r#"XDG_CONFIG_HOME=~/alt opencode run -m openai/gpt-6.2-sol#xhigh --standalone " $KUAI_TASK_PROMPT""#
        );
        assert!(Program::OPENCODE.effort_needs_model());
        assert!(!Program::CLAUDE.effort_needs_model());
    }

    #[test]
    fn opencode_加_standalone_管理命令和已指定服务的不加() {
        assert_eq!(standalone("opencode"), "opencode --standalone");
        assert_eq!(
            standalone("XDG_CONFIG_HOME=~/alt opencode mini "),
            "XDG_CONFIG_HOME=~/alt opencode mini --standalone"
        );
        // 加在提示词前面
        let mut launch = compose(
            "opencode",
            Some(Program::OPENCODE),
            "openai/gpt-6-astra",
            "high",
            Confirm::Default,
        );
        launch.command = standalone(&launch.command);
        assert_eq!(
            launch.line(Shell::Posix),
            r#"opencode run -m openai/gpt-6-astra#high --standalone " $KUAI_TASK_PROMPT""#
        );
        for same in [
            "opencode --standalone",
            "opencode --server http://127.0.0.1:4096",
            "opencode --server=http://127.0.0.1:4096",
            "opencode models",
            "opencode serve",
            "claude",
            "codex --yolo",
        ] {
            assert_eq!(standalone(same), same);
        }
    }

    #[test]
    fn 认不出的工具不加参数_提示词粘贴() {
        let launch = compose("devbot chat", None, "some-model", "high", Confirm::SkipAll);
        assert_eq!(launch.command, "devbot chat");
        assert_eq!(launch.prompt, PromptVia::Paste);
        assert_eq!(launch.line(Shell::Posix), "devbot chat");
        assert_eq!(launch.line(Shell::PowerShell), "devbot chat");
    }

    #[test]
    fn 自定义的命令原样运行_只定提示词怎么给() {
        let posix = |text: &str| custom_launch(text).line(Shell::Posix);
        // 不加任何参数，提示词跟在最后
        assert_eq!(
            posix("claude --model opus --add-dir ../shared"),
            r#"claude --model opus --add-dir ../shared -- "$KUAI_TASK_PROMPT""#
        );
        assert_eq!(
            posix("  CODEX_HOME=~/.codex-b codex --no-alt-screen  "),
            r#"CODEX_HOME=~/.codex-b codex --no-alt-screen -- "$KUAI_TASK_PROMPT""#
        );
        // Antigravity CLI 跟在 -i 后面
        assert_eq!(
            posix("agy --model gemini-4-hydrogen-high"),
            r#"agy --model gemini-4-hydrogen-high -i " $KUAI_TASK_PROMPT""#
        );
        // OpenCode：交互界面用 --prompt；写了 run 的直接跟在最后，运行结束即退出
        let launch = custom_launch("opencode --standalone");
        assert_eq!(launch.prompt_flag, "--prompt");
        assert!(!launch.exits);
        let launch =
            custom_launch("XDG_CONFIG_HOME=~/alt opencode run -m openai/gpt-6.2-sol#xhigh");
        assert_eq!(launch.prompt_flag, "");
        assert!(launch.exits);
        // `opencode run` 必须带消息：PowerShell 里仍作为参数传，cmd 里改成粘贴
        assert!(launch.line(Shell::PowerShell).starts_with(
            "XDG_CONFIG_HOME=~/alt opencode run -m openai/gpt-6.2-sol#xhigh \" $(if($PSNativeCommandArgumentPassing"
        ));
        assert_eq!(
            launch.line(Shell::Cmd),
            "XDG_CONFIG_HOME=~/alt opencode run -m openai/gpt-6.2-sol#xhigh"
        );
        // 认不出的程序启动以后粘贴
        let launch = custom_launch("npx devbot@2 chat --fast");
        assert_eq!(launch.prompt, PromptVia::Paste);
        assert_eq!(launch.line(Shell::Posix), "npx devbot@2 chat --fast");
        // 粘贴进来的换行当成空格
        assert_eq!(
            custom_launch("claude\n--model opus\r\n").command,
            "claude --model opus"
        );
        assert_eq!(custom_launch("   ").command, "");
        assert_eq!(subcommand("opencode"), None);
        assert_eq!(subcommand(r#""C:\bin\opencode.exe" run"#), Some("run"));
    }

    #[test]
    fn 命令里自己写着的确认方式_换一种的先去掉() {
        let (claude, codex) = (Program::CLAUDE, Program::CODEX);
        let own = |program, command| own_confirm(program, command);
        assert_eq!(own(claude, "claude --model opus"), None);
        assert_eq!(
            own(claude, "claude --dangerously-skip-permissions --verbose"),
            Some(Some(Confirm::SkipAll))
        );
        assert_eq!(
            own(
                claude,
                r#"CLAUDE_CONFIG_DIR="~/a b" claude --permission-mode=plan"#
            ),
            Some(Some(Confirm::ReadOnly))
        );
        // 写了、对不上哪一种；`--` 后面的是第一句话
        assert_eq!(own(claude, "claude --permission-mode dontAsk"), Some(None));
        assert_eq!(own(claude, "claude -- --permission-mode plan"), None);
        assert_eq!(
            own(codex, "codex -a never -s workspace-write"),
            Some(Some(Confirm::AcceptEdits))
        );
        assert_eq!(own(codex, "codex --yolo"), Some(None));

        let line =
            |base: &str, program, confirm| compose(base, Some(program), "", "", confirm).command;
        assert_eq!(
            line(
                "claude --dangerously-skip-permissions --verbose",
                claude,
                Confirm::ReadOnly
            ),
            "claude --verbose --permission-mode plan"
        );
        assert_eq!(
            line("claude --permission-mode plan", claude, Confirm::SkipAll),
            "claude --dangerously-skip-permissions"
        );
        assert_eq!(
            line(
                "codex --sandbox danger-full-access -a=never --search",
                codex,
                Confirm::Auto
            ),
            "codex --search --approve-for-me"
        );
        // 按程序设置的原样
        let skip = "claude --dangerously-skip-permissions";
        assert_eq!(line(skip, claude, Confirm::Default), skip);
        assert_eq!(with_confirm(claude, skip, Confirm::Default), skip);
        assert_eq!(
            with_confirm(claude, "claude --resume x", Confirm::AcceptEdits),
            "claude --resume x --permission-mode acceptEdits"
        );
        assert_eq!(
            without_confirm(claude, "claude  --verbose"),
            "claude  --verbose"
        );
    }

    #[test]
    fn 这个工具没有的确认方式当成按程序设置() {
        assert_eq!(Program::OPENCODE.confirm_args(Confirm::ReadOnly), None);
        assert_eq!(Program::OPENCODE.confirm_args(Confirm::SkipAll), None);
        assert_eq!(Program::OPENCODE.confirm_args(Confirm::Default), Some(""));
        assert_eq!(
            line("opencode", "", "", Confirm::ReadOnly),
            r#"opencode --prompt="$KUAI_TASK_PROMPT""#
        );
        // 别的三个工具四种都有
        for style in [Program::CLAUDE, Program::CODEX, Program::AGY] {
            for confirm in Confirm::CHOICES {
                assert!(
                    style
                        .confirm_args(confirm)
                        .is_some_and(|args| !args.is_empty()),
                    "{style:?} {confirm:?}"
                );
                assert!(style.confirm_usable(confirm, false));
            }
        }
        // root 上 Claude Code 不能「全部跳过」，别的照常
        assert!(!Program::CLAUDE.confirm_usable(Confirm::SkipAll, true));
        assert!(Program::CLAUDE.confirm_usable(Confirm::AcceptEdits, true));
        assert!(Program::CODEX.confirm_usable(Confirm::SkipAll, true));
        assert!(!Program::OPENCODE.confirm_usable(Confirm::ReadOnly, false));
    }

    #[test]
    fn 各种_shell_里引用提示词() {
        let launch = compose(
            "claude",
            Some(Program::CLAUDE),
            "fable",
            "",
            Confirm::Default,
        );
        assert_eq!(
            launch.line(Shell::Posix),
            r#"claude --model fable -- "$KUAI_TASK_PROMPT""#
        );
        // PowerShell、cmd：提示词不进命令行，起来以后粘贴（cmd 先展开 %变量% 再解析，引号和 &
        // 会被当成命令；PowerShell 5.1 和 .cmd 垫片会拆开含引号的参数）
        for shell in [Shell::PowerShell, Shell::Cmd] {
            assert_eq!(launch.prompt_via(shell), PromptVia::Paste);
            assert_eq!(launch.line(shell), "claude --model fable");
        }
        assert_eq!(launch.prompt_via(Shell::Posix), PromptVia::Arg);
        // 太长的一律粘贴；答完就退出的只能写在命令里
        let long = "字".repeat(ARG_MAX / 3 + 1);
        assert_eq!(
            launch.clone().carrying("短的").line(Shell::Posix),
            launch.line(Shell::Posix)
        );
        assert_eq!(
            launch.carrying(&long).line(Shell::Posix),
            "claude --model fable"
        );
        let once = compose(
            "opencode",
            Some(Program::OPENCODE),
            "a/b",
            "",
            Confirm::Default,
        );
        assert!(once.exits && once.clone().carrying(&long) == once);
        // 没写提示词的只有命令，不留一个空的
        let agy = compose("agy", Some(Program::AGY), "", "", Confirm::Default);
        for none in ["", " \n"] {
            assert_eq!(agy.clone().carrying(none).line(Shell::Posix), "agy");
        }
        let carried = |command: &str, text: &str| prompt_env(command, text).map(|(_, text)| text);
        assert!(carried("claude", &long).is_some());
        assert!(carried("claude", &"a".repeat(ENV_MAX + 1)).is_none());
        // 说给 AI 的话不当命令运行；别的命令照原样
        assert_ne!(carried("codex", "!123 看看").unwrap(), "!123 看看");
        assert_eq!(carried("./notes.sh", "!123 看看").unwrap(), "!123 看看");
        let launch = compose("agy", Some(Program::AGY), "", "", Confirm::Default);
        assert_eq!(launch.line(Shell::PowerShell), "agy");
        assert_eq!(launch.line(Shell::Cmd), "agy");
    }

    #[test]
    fn 减号开头的提示词不会被当成选项() {
        // 值在环境变量里，双引号引用不会再被解析；前面补 `--`、空格或等号
        let posix = |base: &str| {
            let launch = compose(base, Program::with_args(base), "", "", Confirm::Default);
            launch.line(Shell::Posix)
        };
        assert_eq!(posix("claude"), r#"claude -- "$KUAI_TASK_PROMPT""#);
        assert_eq!(posix("codex"), r#"codex -- "$KUAI_TASK_PROMPT""#);
        assert_eq!(posix("agy"), r#"agy -i " $KUAI_TASK_PROMPT""#);
        assert_eq!(
            posix("opencode"),
            r#"opencode --prompt="$KUAI_TASK_PROMPT""#
        );
        // 启动计划写明的照它，不管命令认不认得出是哪家
        let planned = |command: &str, flag: &str| {
            let launch = Launch {
                command: command.into(),
                prompt: PromptVia::Arg,
                prompt_flag: flag.into(),
                exits: false,
            };
            launch.line(Shell::Posix)
        };
        assert_eq!(planned("claude", "--"), posix("claude"));
        assert_eq!(planned("mine", "--"), r#"mine -- "$KUAI_TASK_PROMPT""#);
        assert_eq!(planned("mine", "-p"), r#"mine -p " $KUAI_TASK_PROMPT""#);
    }

    #[test]
    fn 弯双引号的模型名被拦下() {
        for model in ["a\u{201c}b", "a\u{201d}", "\u{201e}x"] {
            assert!(model_problem(model).is_some(), "{model}");
        }
        assert!(model_problem("sonnet[1m]").is_none());
    }

    #[test]
    fn 存成的样子() {
        let launch = compose(
            "claude",
            Some(Program::CLAUDE),
            "fable",
            "",
            Confirm::Default,
        );
        assert_eq!(
            serde_json::to_string(&launch).unwrap(),
            r#"{"command":"claude --model fable","prompt":"arg"}"#
        );
        let launch = compose(
            "opencode",
            Some(Program::OPENCODE),
            "openai/gpt-6-astra",
            "",
            Confirm::Default,
        );
        let json = serde_json::to_string(&launch).unwrap();
        assert_eq!(
            json,
            r#"{"command":"opencode run -m openai/gpt-6-astra","prompt":"arg","exits":true}"#
        );
        assert_eq!(serde_json::from_str::<Launch>(&json).unwrap(), launch);
        assert_eq!(
            serde_json::to_string(&(Program::OPENCODE, Confirm::AcceptEdits)).unwrap(),
            r#"["opencode","accept_edits"]"#
        );
    }
}
