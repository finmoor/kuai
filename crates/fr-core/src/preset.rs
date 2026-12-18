//! 新建终端的预设：开一个终端替人输入的一条命令（Claude Code、Codex，或者自己加的 `npm run dev`）。
//!
//! 存在主机上（[`crate::store::Store::presets`]）：命令是在主机上运行的，装没装、怎么写都
//! 随主机；连着这台主机的电脑、手机看到、改的是同一份。内置的那几个和界面在客户端（fr-ui 的
//! `presets.rs`）；主机上没改过时不存列表，各客户端用自己内置的。

use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use crate::program::{Driver, Place as ResumePlace, Program};
use crate::task::{PROGRAM_ENV, PROGRAM_NONE, Shell};
use crate::tf;

/// 一个预设。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preset {
    /// 认它用的：内置的是 `claude` 这些，自己加的是 `custom-` 开头的。复制到别的主机时不变：
    /// 给它设的快捷键、记住的模型在两台主机上都认
    pub id: String,
    pub name: String,
    /// 在 shell 里输入的命令
    pub command: String,
    /// 「继续上次的对话」输入的命令；空着是没有
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub resume: String,
    /// 图标的名字（客户端认）
    #[serde(default)]
    pub icon: String,
    /// 颜色：工作区那一组里的第几种；None 是默认的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hue: Option<usize>,
    /// 在新建终端的菜单里列出来
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub shown: bool,
    /// 还出现在哪些右键菜单里（提交、分支、文件）：命令里可以用 `$sha`、`$branch`、`$file`、`$repo`、
    /// `$remote`，点的时候换成点的那个对象
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<Place>,
    /// 从右键菜单运行时不开终端，在后台运行、输出显示在底部的「输出」里
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
    /// 开对话会话时运行的 ACP 命令（`qwen --acp`）：程序表里走 ACP 的空着用表里的参数
    /// （[`crate::program::Chat::acp`]）；表里没有的程序填了它就能开成对话会话（[`Program::ACP`]）。
    /// 终端照旧运行 [`Self::command`]
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub acp: String,
    /// 运行的是程序表里的哪家：空着按命令认（[`Program::of_command`]）；填了编号（`claude`）是指定的，
    /// 包装脚本、别名的程序名认不出来时用；[`PROGRAM_NONE`] 是只当命令运行
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub program: String,
    /// 程序的配置目录（程序表的 [`crate::program::Spec::config_env`]：`CLAUDE_CONFIG_DIR`、`CODEX_HOME`）；
    /// 空着用程序默认的。同一个程序、不同的配置目录是不同的登录
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub home: String,
}

impl Preset {
    /// 运行的是程序表里的哪家：指定了的照指定的，没指定的按命令认。都不是的是 None。
    pub fn program(&self) -> Option<Program> {
        match self.program.trim() {
            PROGRAM_NONE => None,
            id => Program::by_id(id)
                .filter(|program| *program != Program::ACP)
                .or_else(|| Program::of_command(&self.command)),
        }
    }

    /// 配置目录的环境变量和填的目录；这家程序没有这个变量、没填的是 None。
    pub fn home_env(&self) -> Option<(&'static str, &str)> {
        let var = self.program()?.config_env?;
        let home = self.home.trim();
        (!home.is_empty()).then_some((var, home))
    }

    /// 运行、认程序用的命令：[`Self::command`] 前面加上指定的程序（[`PROGRAM_ENV`]，按命令认得出同一家的
    /// 不加）、配置目录的变量。kuaid 照它认程序、找配置目录；输入终端前把这两样设成终端的环境变量，
    /// 输入的还是 [`Self::command`]。界面上显示命令用 [`Self::command`]。
    pub fn run(&self) -> String {
        self.wrap(&self.command)
    }

    /// 「继续上次的对话」运行的命令（同 [`Self::run`] 加了前面那一段）：填了的照填的，空着的照程序表得出
    /// （[`default_resume`]）。这个预设没有是 None。
    pub fn run_resume(&self) -> Option<String> {
        self.resume_command().map(|resume| self.wrap(&resume))
    }

    /// 「继续上次的对话」的命令，不带前面那一段：界面上显示它。
    pub fn resume_command(&self) -> Option<String> {
        match self.resume.trim() {
            "" => default_resume(self.program()?, &self.command),
            resume => Some(resume.to_string()),
        }
    }

    fn wrap(&self, command: &str) -> String {
        let command = command.trim();
        let program = self.program();
        let mut out = String::new();
        if !self.program.trim().is_empty() && Program::of_command(command) != program {
            let id = program.map_or(PROGRAM_NONE, |program| program.id);
            out.push_str(&crate::task::env_word(PROGRAM_ENV, id));
            out.push(' ');
        }
        if let Some((var, home)) = self.home_env() {
            out.push_str(&crate::task::env_word(var, home));
            out.push(' ');
        }
        out.push_str(command);
        out
    }

    /// 内置的预设（程序表里有的）：内容照程序表，不能改、不能删，只能开关「显示」、挪位置。
    pub fn builtin(&self) -> bool {
        builtin_of(&self.id).is_some()
    }

    /// 开成对话会话的话是哪家：程序表里能开对话的照表；别的填了 ACP 命令的走 ACP（ACP 命令里的程序表里
    /// 有的照表，没有的是 [`Program::ACP`]）。都不是的只能开终端。
    pub fn chat_program(&self) -> Option<Program> {
        if let Some(program) = self.program().filter(|p| p.chat.is_some()) {
            return Some(program);
        }
        if program_of(&self.acp).is_empty() {
            return None;
        }
        let acp = Program::of_command(&self.acp).filter(|p| p.driver().is_some_and(Driver::acp));
        Some(acp.unwrap_or(Program::ACP))
    }

    /// 弹层、按钮上写的程序名：开成对话时内置的那几家写程序的名字（Kuai 驱动的会话不叫「Claude Code」），
    /// 自己起了名字的、表里没有的 ACP 程序照写预设名。
    pub fn shown_name(&self, chat: bool) -> String {
        let builtin = || {
            builtins()
                .iter()
                .any(|own| own.id == self.id && own.name == self.name)
        };
        match self.chat_program() {
            Some(program) if chat && program != Program::ACP && builtin() => {
                program.label("").to_string()
            }
            _ => self.name.clone(),
        }
    }

    /// 开对话会话时交给 kuaid 的命令：走 ACP 的是 ACP 命令（空着的照表拼：程序那个词连同前面的环境变量，
    /// 加表里的参数），别的是整条预设命令（kuaid 只用其中的程序、前面设的环境变量，终端界面的参数不带）。
    pub fn chat_command(&self) -> String {
        let program = self.chat_program();
        if program.and_then(Program::driver) != Some(Driver::Acp) {
            return self.run();
        }
        if !self.acp.trim().is_empty() {
            return self.acp.trim().to_string();
        }
        let args = program
            .and_then(|p| p.spec().chat.as_ref())
            .map_or(&[][..], |chat| chat.acp);
        let run = self.run();
        let prefix = crate::task::program_prefix(&run).unwrap_or_default();
        std::iter::once(prefix)
            .chain(args.iter().copied())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

fn yes() -> bool {
    true
}

fn is_yes(value: &bool) -> bool {
    *value
}

/// 一条命令还出现在哪种对象的右键菜单里。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Place {
    #[serde(rename = "commit")]
    Commit,
    #[serde(rename = "branch")]
    Branch,
    #[serde(rename = "file")]
    File,
}

impl Place {
    pub const ALL: [Place; 3] = [Place::Commit, Place::Branch, Place::File];

    pub fn label(self) -> &'static str {
        match self {
            Place::Commit => tr("提交"),
            Place::Branch => tr("分支"),
            Place::File => tr("文件"),
        }
    }
}

/// 内置的预设：程序表里有内置预设的那几家，按表的先后（[`crate::program::Spec::preset`]）。
pub fn builtins() -> Vec<Preset> {
    Program::all().filter_map(builtin_preset).collect()
}

/// 程序表里这家的内置预设；没有内置预设的是 None。
fn builtin_preset(program: Program) -> Option<Preset> {
    let builtin = program.preset.as_ref()?;
    Some(Preset {
        id: program.id.to_string(),
        name: program.name.to_string(),
        command: builtin.command.to_string(),
        resume: builtin.resume.to_string(),
        icon: program.logo.unwrap_or_default().to_string(),
        hue: None,
        shown: true,
        places: Vec::new(),
        background: false,
        acp: String::new(),
        program: String::new(),
        home: String::new(),
    })
}

/// 编号是 `id` 的内置预设；不是内置的是 None。
pub fn builtin_of(id: &str) -> Option<Preset> {
    Program::by_id(id).and_then(builtin_preset)
}

/// 主机上存的预设 `saved`（没改过是 None）加上内置的，就是界面上列的。
///
/// 内置预设始终都在：内容照程序表（存的只有 id 和「显示」，命令那些空着），位置、「显示」照存的；
/// 程序表里新增的插在表里它前面那个内置预设后面，默认显示。各台主机因此一样，不会因为存得早而少几个。
///
/// 2.18 以前内置预设能改、能删，存的是整条（命令不空）。那样的一份：改过的变成自己加的预设（id 是
/// `custom-` 加原来的 id，内容不变），内置的那个关掉「显示」，免得出现两个同名的；删掉的加回来，关着。
pub fn arrange(saved: Option<&[Preset]>) -> Vec<Preset> {
    let Some(saved) = saved else {
        return builtins();
    };
    let old = !saved
        .iter()
        .any(|preset| preset.command.is_empty() && preset.builtin());
    complete(saved, old)
}

/// `saved` 加上内置的。`old`：是 2.18 以前存的一份（见 [`arrange`]）；不是的，内置预设的内容一律照程序表
/// （给的不算），漏了的补上、照常显示。
fn complete(saved: &[Preset], old: bool) -> Vec<Preset> {
    let mut list: Vec<Preset> = Vec::with_capacity(saved.len() + 4);
    for preset in saved {
        let Some(mut builtin) = builtin_of(&preset.id) else {
            list.push(preset.clone());
            continue;
        };
        builtin.shown = preset.shown;
        let edited = old
            && !preset.command.is_empty()
            && Preset {
                shown: true,
                ..preset.clone()
            } != Preset {
                shown: true,
                ..builtin.clone()
            };
        if edited {
            let id = format!("{CUSTOM}{}", preset.id);
            if !saved.iter().any(|other| other.id == id) {
                list.push(Preset {
                    id,
                    ..preset.clone()
                });
            }
            builtin.shown = false;
        }
        list.push(builtin);
    }
    let all = builtins();
    for (order, mut builtin) in all.iter().cloned().enumerate() {
        if list.iter().any(|preset| preset.id == builtin.id) {
            continue;
        }
        builtin.shown = !old;
        // 插在表里它前面那个内置预设后面；前面的一个都不在就放最前
        let at = all[..order]
            .iter()
            .rev()
            .find_map(|before| list.iter().position(|preset| preset.id == before.id))
            .map_or(0, |at| at + 1);
        list.insert(at, builtin);
    }
    list
}

/// [`arrange`] 反过来：界面上列的 `list` 存进主机的写法。内置的只存 id 和「显示」；和内置的全部一样
/// （一个没加、都显示、先后没动）就不存，是 None。
pub fn stored(list: &[Preset]) -> Option<Vec<Preset>> {
    let list = complete(list, false);
    if list == builtins() {
        return None;
    }
    Some(
        (list.into_iter())
            .map(|preset| match preset.builtin() {
                true => Preset {
                    name: String::new(),
                    command: String::new(),
                    resume: String::new(),
                    icon: String::new(),
                    ..preset
                },
                false => preset,
            })
            .collect(),
    )
}

/// 命令运行的程序：程序那个词（跳过前面的环境变量赋值和 `env`；带空格的路径加了引号的，是引号里的）
/// 去掉目录、`.exe` `.cmd` 这类后缀，小写，和定时任务、kuaid 认程序的规则一样
/// （[`crate::task::program_word`]、[`crate::task::program_name`]）。`npm run dev` 是 `npm`，
/// `C:\bin\claude.cmd` 是 `claude`，`CLAUDE_CONFIG_DIR=~/x claude` 是 `claude`。前面用
/// [`PROGRAM_ENV`] 指定了程序表里哪家的（`KUAI_PROGRAM=claude claude-work`）是那家的命令名。
pub fn program_of(command: &str) -> String {
    if let Some(Some(program)) = crate::task::marked_program(command) {
        return program.bin().to_string();
    }
    crate::task::program_word(command)
        .map(crate::task::program_name)
        .unwrap_or_default()
}

/// 接着 `program`（`claude` 这样）的会话 `id` 运行的命令：`command` 是平时启动它的命令，里面原来的
/// 「继续」参数先去掉（[`without_resume`]），照程序表的 [`crate::program::Resume`] 加上会话号。程序表里
/// 没写的是 None。归档的「继续」、定时任务的「继续对话」、休眠的终端恢复都用它。
pub fn resume_command(program: &str, command: &str, id: &str) -> Option<String> {
    let resume = Program::by_bin(program)?.spec().term.resume.as_ref()?;
    let command = without_resume(program, command.trim());
    let command = command.trim();
    Some(match resume.place {
        ResumePlace::Flag(flag) => format!("{command} {flag} {id}"),
        // 紧跟程序那个词（前面的环境变量、带引号的路径不拆开），后面照带预设里的参数（`--no-alt-screen`）
        ResumePlace::Subcommand(sub) => {
            let end = crate::task::program_span(command).map_or(command.len(), |(_, end)| end);
            let (exe, rest) = command.split_at(end);
            match rest.trim() {
                "" => format!("{exe} {sub} {id}"),
                rest => format!("{exe} {sub} {id} {rest}"),
            }
        }
    })
}

/// 去掉命令里原来的「继续」参数（`claude -c`、`codex resume --last`、`--session <会话号>` 这些，见
/// [`crate::program::Resume`]）：继续时换成指名会话号的。别的参数、写法原样留着。
pub fn without_resume(program: &str, command: &str) -> String {
    let Some(resume) = Program::by_bin(program).and_then(|p| p.spec().term.resume.as_ref()) else {
        return command.to_string();
    };
    let words = crate::task::word_spans(command);
    let Some((_, end)) = crate::task::program_span(command) else {
        return command.to_string();
    };
    let Some(at) = (words.iter()).position(|(_, word_end, _)| *word_end == end) else {
        return command.to_string();
    };
    let mut drop = vec![false; words.len()];
    let mut i = at + 1;
    // 子命令：`codex resume [会话号 | --last]`、`codex fork …`
    if let Some((_, _, sub)) = words.get(i)
        && resume.subcommands.contains(&sub.as_str())
    {
        drop[i] = true;
        i += 1;
        while let Some((_, _, word)) = words.get(i) {
            if word == "--last" || word == "--all" {
                drop[i] = true;
            } else if !word.starts_with('-') && crate::claude_code::valid_session(word) {
                drop[i] = true;
                break;
            } else if !word.starts_with('-') {
                break;
            }
            i += 1;
        }
    }
    while let Some((_, _, word)) = words.get(i) {
        let name = word.split_once('=').map_or(word.as_str(), |(name, _)| name);
        if resume.flags.contains(&word.as_str()) {
            drop[i] = true;
        } else if resume.optional.contains(&name) {
            // 会话号可以不写
            drop[i] = true;
            if !word.contains('=')
                && let Some((_, _, next)) = words.get(i + 1)
                && !next.starts_with('-')
                && crate::claude_code::valid_session(next)
            {
                drop[i + 1] = true;
                i += 1;
            }
        } else if resume.valued.contains(&name) {
            drop[i] = true;
            if !word.contains('=') && words.get(i + 1).is_some() {
                drop[i + 1] = true;
                i += 1;
            }
        }
        i += 1;
    }
    // 去掉一个词连同它前面的空白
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

/// 主机上现在的预设：存的加上内置的（[`arrange`]）。
/// 照开终端时的预设（名字 `name`、命令 `command`）认回是哪个预设，和命令里带的模型、思考深度（「设为
/// 定时任务…」带入；电脑版、网页共用）。同名的先认，认不出命令的退回同名的那个。
pub fn started_with(all: &[Preset], name: &str, command: &str) -> Option<(String, String, String)> {
    let named = |preset: &&Preset| preset.name == name;
    let first = all.iter().filter(named);
    let rest = all.iter().filter(|preset| !named(preset));
    first
        .chain(rest)
        .find_map(|preset| {
            let (model, effort) = crate::task::model_in(&preset.run(), command)?;
            Some((preset.id.clone(), model, effort))
        })
        .or_else(|| {
            (all.iter().find(named))
                .filter(|_| !name.is_empty())
                .map(|preset| (preset.id.clone(), String::new(), String::new()))
        })
}

pub fn resolved(store: &crate::store::Store) -> Vec<Preset> {
    arrange(store.presets.as_deref())
}

/// 存之前查一遍：名称、命令不能空着（菜单里成了没名字、点了只开 shell 的一项）；配置目录要是绝对路径
/// 或以 `~` 开头（程序在仓库里运行，相对路径相对哪里说不准）。返回原因。
pub fn check(preset: &Preset) -> Result<(), &'static str> {
    if preset.name.trim().is_empty() {
        return Err(tr("名称不能为空"));
    }
    if preset.command.trim().is_empty() {
        return Err(tr("命令不能为空"));
    }
    if !home_ok(&preset.home) {
        return Err(tr("配置目录须为绝对路径，或以 ~ 开头。"));
    }
    Ok(())
}

/// 配置目录的写法行不行：空着（用默认的）、`~`、`~/…`、`/…`、`C:\…`、`\\主机\…`。
pub fn home_ok(home: &str) -> bool {
    let home = home.trim();
    let sep = |c: char| c == '/' || c == '\\';
    let mut chars = home.chars();
    match (chars.next(), chars.next(), chars.next()) {
        (None, ..) | (Some('~'), None, _) | (Some('/'), ..) => true,
        (Some('~'), Some(c), _) => sep(c),
        (Some('\\'), Some('\\'), Some(_)) => true,
        (Some(drive), Some(':'), Some(c)) => drive.is_ascii_alphabetic() && sep(c),
        _ => false,
    }
}

/// 「继续上次的对话」留空时照程序表得出：这家内置预设的继续命令比它的命令多出来的那几个词（`-c`、
/// `resume --last`、`--continue`），加到 `command` 上，子命令紧跟程序那个词、参数放最后；`command` 里
/// 原来的继续参数先去掉。这家没有内置预设（不知道怎么继续）的是 None。
pub fn default_resume(program: Program, command: &str) -> Option<String> {
    let builtin = program.preset.as_ref()?;
    let own: Vec<&str> = builtin.command.split_whitespace().skip(1).collect();
    let extra: Vec<&str> = (builtin.resume.split_whitespace().skip(1))
        .filter(|word| !own.contains(word))
        .collect();
    if extra.is_empty() || command.trim().is_empty() {
        return None;
    }
    let extra = extra.join(" ");
    let command = without_resume(program.bin(), command.trim());
    let command = command.trim();
    let sub = program
        .spec()
        .term
        .resume
        .as_ref()
        .is_some_and(|resume| matches!(resume.place, ResumePlace::Subcommand(_)));
    Some(match sub {
        false => format!("{command} {extra}"),
        true => {
            let end = crate::task::program_span(command).map_or(command.len(), |(_, end)| end);
            let (exe, rest) = command.split_at(end);
            match rest.trim() {
                "" => format!("{exe} {extra}"),
                rest => format!("{exe} {extra} {rest}"),
            }
        }
    })
}

/// 自己加的预设的 id 的开头。
pub const CUSTOM: &str = "custom-";

/// 新加的预设的 id：`custom-` 加六个随机的字。不按序号起：各台主机各起各的，复制到别的主机时会和
/// 那边的撞上（复制过去的要留着原来的 id，快捷键、记住的模型两边都认）。
pub fn new_id(list: &[Preset]) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let nanos = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos() as u64);
    // 网页（WebAssembly）里没有进程号，问了会直接崩：用调用次数代替；时钟也只到毫秒
    #[cfg(not(target_arch = "wasm32"))]
    let pid = u64::from(std::process::id());
    #[cfg(target_arch = "wasm32")]
    let pid = 0;
    static CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let calls = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut seed = (nanos ^ (pid << 32) ^ calls.wrapping_mul(0x9e37_79b9_7f4a_7c15)) | 1;
    loop {
        // xorshift
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let mut rest = seed;
        let tail: String = (0..6)
            .map(|_| {
                let digit = DIGITS[(rest % 36) as usize] as char;
                rest /= 36;
                digit
            })
            .collect();
        let id = format!("{CUSTOM}{tail}");
        if !list.iter().any(|preset| preset.id == id) {
            return id;
        }
    }
}

/// 命令里的变量换成什么。没有的（比如在提交上点的没有 `$file`）换成空的。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Vars {
    pub sha: String,
    pub branch: String,
    pub file: String,
    pub repo: String,
    pub remote: String,
}

/// 命令里有没有 [`expand`] 认的变量（`$sha`、`$branch`、`$file`、`$repo`、`$remote`）。
pub fn repo_vars_in(command: &str) -> bool {
    command.match_indices('$').any(|(at, _)| {
        let name: String = (command[at + 1..].chars())
            .take_while(|c| c.is_ascii_lowercase())
            .collect();
        matches!(name.as_str(), "sha" | "branch" | "file" | "repo" | "remote")
    })
}

/// 把命令里的 `$sha`、`$branch`、`$file`、`$repo`、`$remote` 换成值，按命令所在的 `shell` 引用：
/// 值里有空格、引号、`$` 这些字符时，Posix 用单引号（里面的 `'` 写成 `'\''`），PowerShell 用单引号
/// （里面的 `'` 写两遍），cmd 用双引号；已经写在引号里的按那种引号转义，不再加引号。值是别人推送的
/// 分支名、仓库里的文件名，不能让它在 shell 里被执行。cmd 里的 `"`、`%`、换行没有可靠的引用写法，
/// 返回说明、不运行。认不得的 `$名字`（shell 自己的变量）原样留着。
pub fn expand(command: &str, vars: &Vars, shell: Shell) -> Result<String, String> {
    let mut out = String::with_capacity(command.len() + 32);
    // 现在在哪种引号里：值要不要自己加引号看它
    let mut quote: Option<char> = None;
    let mut rest = command;
    while let Some(c) = rest.chars().next() {
        if c != '$' {
            let escape = match shell {
                Shell::Posix => '\\',
                Shell::PowerShell => '`',
                Shell::Cmd => '^',
            };
            // 转义符后面那个字符是字面的，不改变引号状态（单引号里没有转义）
            if c == escape && quote != Some('\'') && shell != Shell::Cmd {
                out.push(c);
                rest = &rest[c.len_utf8()..];
                if let Some(next) = rest.chars().next() {
                    out.push(next);
                    rest = &rest[next.len_utf8()..];
                }
                continue;
            }
            match (quote, c) {
                (None, '"') => quote = Some(c),
                (None, '\'') if shell != Shell::Cmd => quote = Some(c),
                (Some(open), c) if c == open => quote = None,
                _ => {}
            }
            out.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let name: String = rest[1..]
            .chars()
            .take_while(|c| c.is_ascii_lowercase())
            .collect();
        let value = match name.as_str() {
            "sha" => Some(&vars.sha),
            "branch" => Some(&vars.branch),
            "file" => Some(&vars.file),
            "repo" => Some(&vars.repo),
            "remote" => Some(&vars.remote),
            _ => None,
        };
        match value {
            Some(value) => {
                out.push_str(&quote_value(value, shell, quote, &name)?);
                rest = &rest[1 + name.len()..];
            }
            None => {
                out.push('$');
                rest = &rest[1..];
            }
        }
    }
    Ok(out)
}

/// 一个值在 `quote` 这种引号里（None 是不在引号里）怎样写进 `shell` 的命令。
fn quote_value(
    value: &str,
    shell: Shell,
    quote: Option<char>,
    name: &str,
) -> Result<String, String> {
    // 不加引号也不会被 shell 改写：开头的 `-`、`~`、`=`、`@` 另算（选项、主目录、命令展开、展开参数）
    let safe = !value.is_empty()
        && !value.starts_with(['-', '~', '=', '@'])
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || "_./:+-=@".contains(c));
    let mut out = String::with_capacity(value.len() + 2);
    match shell {
        Shell::Posix => match quote {
            Some('\'') => out.push_str(&value.replace('\'', "'\\''")),
            Some(_) => {
                for c in value.chars() {
                    match c {
                        '"' | '\\' | '$' | '`' => {
                            out.push('\\');
                            out.push(c);
                        }
                        // 交互的 bash 在双引号里也做历史展开
                        '!' => out.push_str("\"'!'\""),
                        _ => out.push(c),
                    }
                }
            }
            None if safe => out.push_str(value),
            None => {
                out.push('\'');
                out.push_str(&value.replace('\'', "'\\''"));
                out.push('\'');
            }
        },
        Shell::PowerShell => {
            // PowerShell 把弯引号当成直引号
            let single =
                |c: char| matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}');
            let double = |c: char| matches!(c, '"' | '\u{201c}' | '\u{201d}' | '\u{201e}');
            match quote {
                Some('\'') => {
                    for c in value.chars() {
                        out.push(c);
                        if single(c) {
                            out.push(c);
                        }
                    }
                }
                Some(_) => {
                    for c in value.chars() {
                        if double(c) || c == '`' || c == '$' {
                            out.push('`');
                        }
                        out.push(c);
                    }
                }
                None if safe => out.push_str(value),
                None => {
                    out.push('\'');
                    for c in value.chars() {
                        out.push(c);
                        if single(c) {
                            out.push(c);
                        }
                    }
                    out.push('\'');
                }
            }
        }
        Shell::Cmd => {
            // `%变量%` 在引号里也会展开，`"` 无法转义，换行会截断命令
            if value.contains(['"', '%', '\r', '\n']) {
                return Err(tf!(
                    "命令提示符无法安全引用 ${name} 中的引号、百分号或换行，已取消运行。",
                    name = name
                ));
            }
            match quote {
                Some(_) => out.push_str(value),
                None if safe => out.push_str(value),
                None => {
                    out.push('"');
                    out.push_str(value);
                    out.push('"');
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 继续命令_环境变量和带引号的路径不拆开_原来的继续参数换掉() {
        let id = "0199a2b3-c4d5";
        assert_eq!(
            resume_command("codex", "CODEX_HOME=~/.codex2 codex --no-alt-screen", id).unwrap(),
            format!("CODEX_HOME=~/.codex2 codex resume {id} --no-alt-screen")
        );
        assert_eq!(
            resume_command("codex", r#""C:\Program Files\codex.cmd" -m gpt"#, id).unwrap(),
            format!(r#""C:\Program Files\codex.cmd" resume {id} -m gpt"#)
        );
        // 预设里本来带着继续参数：换成这个会话号，不叠加
        assert_eq!(
            resume_command("codex", "codex resume --last --no-alt-screen", id).unwrap(),
            format!("codex resume {id} --no-alt-screen")
        );
        assert_eq!(
            resume_command("claude", "claude -c --model opus", id).unwrap(),
            format!("claude --model opus --resume {id}")
        );
        assert_eq!(
            resume_command("opencode", "opencode --session abc", id).unwrap(),
            format!("opencode --session {id}")
        );
    }

    fn preset(id: &str, name: &str, command: &str) -> Preset {
        Preset {
            id: id.into(),
            name: name.into(),
            command: command.into(),
            resume: String::new(),
            icon: String::new(),
            hue: None,
            shown: true,
            places: Vec::new(),
            background: false,
            acp: String::new(),
            program: String::new(),
            home: String::new(),
        }
    }

    #[test]
    fn 名称命令空着的预设不能存() {
        assert!(check(&preset("custom-1", "开发服务器", "npm run dev")).is_ok());
        assert!(check(&preset("custom-1", " ", "npm run dev")).is_err());
        assert!(check(&preset("custom-1", "开发服务器", "")).is_err());
    }

    #[test]
    fn 配置目录要是绝对路径或以波浪号开头() {
        for ok in [
            "",
            " ",
            "~",
            "~/.claude-work",
            r"~\.claude-work",
            "/opt/c",
            r"C:\Users\u\.c",
            "d:/c",
            r"\\nas\share\c",
        ] {
            assert!(home_ok(ok), "{ok}");
        }
        for bad in [
            "relative/dir",
            ".claude-work",
            "~user/.c",
            "C:",
            "c:x",
            r"\\",
        ] {
            assert!(!home_ok(bad), "{bad}");
        }
        let mut second = preset("custom-1", "Claude Work", "claude");
        second.home = "x/y".into();
        assert!(check(&second).is_err());
        second.home = "~/.claude-work".into();
        assert!(check(&second).is_ok());
    }

    #[test]
    fn 运行的命令带上指定的程序和配置目录() {
        // 按命令认得出：只带配置目录
        let mut second = preset("custom-1", "Claude Work", "claude --verbose");
        second.home = " ~/.claude-work ".into();
        assert_eq!(second.program(), Some(Program::CLAUDE));
        assert_eq!(
            second.home_env(),
            Some(("CLAUDE_CONFIG_DIR", "~/.claude-work"))
        );
        assert_eq!(
            second.run(),
            "CLAUDE_CONFIG_DIR=~/.claude-work claude --verbose"
        );
        assert_eq!(
            second.run_resume().unwrap(),
            "CLAUDE_CONFIG_DIR=~/.claude-work claude --verbose -c"
        );
        assert_eq!(second.chat_command(), second.run());
        // 指定的和按命令认的是同一家：不加
        second.program = "claude".into();
        assert_eq!(
            second.run(),
            "CLAUDE_CONFIG_DIR=~/.claude-work claude --verbose"
        );
        // 包装脚本：认不出，指定了才是 Claude Code
        let mut wrapped = preset("custom-2", "Claude Work", "claude-work");
        assert_eq!(wrapped.program(), None);
        assert_eq!(wrapped.chat_program(), None);
        assert_eq!(
            (wrapped.run(), wrapped.run_resume()),
            ("claude-work".into(), None)
        );
        wrapped.program = "claude".into();
        wrapped.home = r"C:\Users\a b\.claude-work".into();
        assert_eq!(wrapped.program(), Some(Program::CLAUDE));
        assert_eq!(wrapped.chat_program(), Some(Program::CLAUDE));
        let run = wrapped.run();
        assert_eq!(
            run,
            r#"KUAI_PROGRAM=claude CLAUDE_CONFIG_DIR="C:\Users\a b\.claude-work" claude-work"#
        );
        // 运行的命令别处照旧认：哪家、命令名、程序那个词、前面的变量（不含指定程序的那个）
        assert_eq!(Program::of_command(&run), Some(Program::CLAUDE));
        assert_eq!(Program::with_args(&run), Some(Program::CLAUDE));
        assert_eq!(program_of(&run), "claude");
        assert_eq!(crate::task::program_word(&run), Some("claude-work"));
        assert_eq!(
            crate::task::command_env(&run),
            [(
                "CLAUDE_CONFIG_DIR".to_string(),
                r"C:\Users\a b\.claude-work".to_string()
            )]
        );
        assert_eq!(
            wrapped.run_resume().unwrap(),
            r#"KUAI_PROGRAM=claude CLAUDE_CONFIG_DIR="C:\Users\a b\.claude-work" claude-work -c"#
        );
        // 填了「继续」的照填的
        wrapped.resume = "claude-work --continue".into();
        assert!(
            wrapped
                .run_resume()
                .unwrap()
                .ends_with(" claude-work --continue")
        );
        // Codex：变量是 CODEX_HOME，继续是子命令、紧跟程序那个词
        let mut team = preset("custom-3", "Codex 团队", "cx-team --no-alt-screen");
        team.program = "codex".into();
        team.home = "~/my codex".into();
        assert_eq!(
            team.run(),
            r#"KUAI_PROGRAM=codex CODEX_HOME="$HOME/my codex" cx-team --no-alt-screen"#
        );
        assert_eq!(
            team.resume_command().unwrap(),
            "cx-team resume --last --no-alt-screen"
        );
        // 没有配置目录变量的程序：填了也不带
        let mut open = preset("custom-4", "OpenCode", "opencode");
        open.home = "~/x".into();
        assert_eq!((open.home_env(), open.run()), (None, "opencode".into()));
        assert_eq!(open.resume_command().unwrap(), "opencode -c");
        // 指定「无」：认得出的命令也只当命令运行
        let mut plain = preset("custom-5", "claude", "claude");
        plain.program = "none".into();
        plain.home = "~/x".into();
        assert_eq!(plain.program(), None);
        assert_eq!(plain.run(), "KUAI_PROGRAM=none claude");
        assert_eq!(Program::of_command(&plain.run()), None);
        assert_eq!(program_of(&plain.run()), "claude");
        assert_eq!(plain.run_resume(), None);
        // 不认得的编号（更新的版本加的）：按命令认
        plain.program = "future-tool".into();
        assert_eq!(plain.program(), Some(Program::CLAUDE));
        assert_eq!(
            Program::of_command("KUAI_PROGRAM=future-tool codex"),
            Some(Program::CODEX)
        );
        // 内置的 ACP 程序留空也有「继续」
        let qwen = builtin_of("qwen").unwrap();
        assert_eq!(
            default_resume(qwen.program().unwrap(), "qwen-x -y").unwrap(),
            "qwen-x -y --continue"
        );
    }

    #[test]
    fn 去掉命令前面的变量_别的原样() {
        use crate::task::without_env;
        let names = ["KUAI_PROGRAM", "CLAUDE_CONFIG_DIR"];
        assert_eq!(
            without_env(
                r#"KUAI_PROGRAM=claude CLAUDE_CONFIG_DIR="C:\a b" claude-work --model "x y""#,
                &names
            ),
            r#"claude-work --model "x y""#
        );
        assert_eq!(
            without_env(
                "env A=1 CLAUDE_CONFIG_DIR=~/x B=2 claude CLAUDE_CONFIG_DIR=y",
                &names
            ),
            "env A=1 B=2 claude CLAUDE_CONFIG_DIR=y"
        );
        assert_eq!(without_env("npm run dev", &names), "npm run dev");
        assert_eq!(without_env("  CLAUDE_CONFIG_DIR=x  ", &names), "");
        assert_eq!(without_env("", &names), "");
    }

    #[test]
    fn 内置预设始终都在_存的只有显示和位置() {
        let all = builtins();
        assert!(all.iter().all(Preset::builtin) && all.len() >= 7);
        assert_eq!(arrange(None), all);
        assert_eq!(stored(&all), None);
        // 关一个、挪一个、加一个
        let mut list = all.clone();
        list[0].shown = false;
        list.swap(1, 2);
        list.insert(1, preset("custom-x", "开发服务器", "npm run dev"));
        let saved = stored(&list).unwrap();
        assert!(
            saved
                .iter()
                .filter(|p| p.builtin())
                .all(|p| p.command.is_empty())
        );
        assert_eq!(arrange(Some(&saved)), list);
        assert_eq!(stored(&arrange(Some(&saved))).unwrap(), saved);
        // 程序表里新增的（存的时候还没有）：插在表里它前面那个后面，默认显示
        let mut fewer = saved.clone();
        fewer.retain(|p| p.id != all[3].id && p.id != all[all.len() - 1].id);
        let back = arrange(Some(&fewer));
        assert_eq!(back.len(), list.len());
        let at = |id: &str| back.iter().position(|p| p.id == id).unwrap();
        assert_eq!(at(&all[3].id), at(&all[2].id) + 1);
        assert_eq!(at(&all[all.len() - 1].id), at(&all[all.len() - 2].id) + 1);
        assert!(back[at(&all[3].id)].shown);
        // 只剩自己加的也算新的一份吗？不算：一个内置的都没存是以前的写法，见下一条
    }

    #[test]
    fn 以前存的整条内置预设_改过的变成自己的_删掉的加回来关着() {
        let all = builtins();
        // 以前的一份：Claude Code 改了命令、Codex 原样但关着、别的删了，另有一个自己加的
        let mut claude = all[0].clone();
        claude.command = "claude --dangerously-skip-permissions".into();
        let mut codex = all[1].clone();
        codex.shown = false;
        let old = vec![
            claude.clone(),
            preset("custom-1", "Claude Work", "claude-work"),
            codex,
        ];
        let list = arrange(Some(&old));
        let ids: Vec<&str> = list.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(&ids[..4], ["custom-claude", "claude", "custom-1", "codex"]);
        assert_eq!(list.len(), all.len() + 2);
        // 改过的：内容留在自己加的那个上，内置的照程序表、关着
        assert_eq!(list[0].command, claude.command);
        assert!(list[0].shown && !list[0].builtin());
        assert_eq!((list[1].command.as_str(), list[1].shown), ("claude", false));
        // 原样的：照旧，只留「显示」
        assert_eq!(
            (list[3].command.as_str(), list[3].shown),
            (all[1].command.as_str(), false)
        );
        // 删掉的：加回来，关着
        assert!(list[4..].iter().all(|p| p.builtin() && !p.shown));
        // 存一次以后就是现在的写法，再读不变
        let saved = stored(&list).unwrap();
        assert_eq!(arrange(Some(&saved)), list);
        // 一个内置的都没存（以前全删了）：也算以前的写法，加回来的关着
        let none = arrange(Some(&[preset("custom-1", "开发服务器", "npm run dev")]));
        assert!(none.iter().filter(|p| p.builtin()).all(|p| !p.shown));
        assert_eq!(none.len(), all.len() + 1);
    }

    #[test]
    fn 存下的写法和原来设置里的一样() {
        let text = r#"{"id":"custom-1","name":"评审","command":"claude $sha","icon":"play","shown":false,"places":["commit"]}"#;
        let preset: Preset = serde_json::from_str(text).unwrap();
        assert_eq!(preset.places, vec![Place::Commit]);
        assert!(!preset.shown && !preset.background);
        assert_eq!(serde_json::to_string(&preset).unwrap(), text);
        // 程序、配置目录填了才写
        let text = r#"{"id":"custom-2","name":"Claude Work","command":"claude-work","icon":"claude-code","program":"claude","home":"~/.claude-work"}"#;
        let preset: Preset = serde_json::from_str(text).unwrap();
        assert_eq!(
            (preset.program.as_str(), preset.home.as_str()),
            ("claude", "~/.claude-work")
        );
        assert_eq!(serde_json::to_string(&preset).unwrap(), text);
    }

    fn vars(branch: &str) -> Vars {
        Vars {
            branch: branch.to_string(),
            file: branch.to_string(),
            ..Default::default()
        }
    }

    const NASTY: [&str; 6] = [
        "a$(calc)b",
        "x`calc`y",
        "it's;rm -rf",
        "a\"b & c",
        "-rf",
        "100%done !x",
    ];

    #[test]
    fn 变量按_posix_引用_值里的符号不被执行() {
        let one = |command: &str, value: &str| expand(command, &vars(value), Shell::Posix).unwrap();
        assert_eq!(one("git switch $branch", "main"), "git switch main");
        assert_eq!(
            one("git switch $branch", "a$(calc)b"),
            "git switch 'a$(calc)b'"
        );
        assert_eq!(one("echo $file", "it's;x"), r"echo 'it'\''s;x'");
        // 已在引号里：按那种引号转义
        assert_eq!(
            one(r#"echo "$file""#, "a$(c)`d`\"e\\"),
            r#"echo "a\$(c)\`d\`\"e\\""#
        );
        assert_eq!(one("echo '$file'", "it's"), r"echo 'it'\''s'");
        // 开头是减号、空值也加引号；认不得的变量原样
        assert_eq!(one("rm $file", "-rf"), "rm '-rf'");
        assert_eq!(one("rm $file", ""), "rm ''");
        assert_eq!(one("echo $HOME $branch", "x"), "echo $HOME x");
        // 命令里反斜杠转义的引号不改变引号状态
        assert_eq!(one(r#"echo \" $file"#, "a b"), r#"echo \" 'a b'"#);
    }

    #[test]
    fn 变量按_powershell_引用_值里的符号不被执行() {
        let one =
            |command: &str, value: &str| expand(command, &vars(value), Shell::PowerShell).unwrap();
        assert_eq!(one("git switch $branch", "main"), "git switch main");
        // 单引号里 $() 不展开；值里的单引号写两遍，弯单引号一样
        assert_eq!(
            one("git switch $branch", "a$(calc)b"),
            "git switch 'a$(calc)b'"
        );
        assert_eq!(one("echo $file", "it's"), "echo 'it''s'");
        assert_eq!(one("echo $file", "a\u{2019}b"), "echo 'a\u{2019}\u{2019}b'");
        // 双引号里：反引号转义 $、反引号、直弯双引号
        assert_eq!(
            one(r#"echo "$file""#, "a$(c)`d`\"\u{201c}"),
            "echo \"a`$(c)``d```\"`\u{201c}\""
        );
        assert_eq!(one("echo '$file'", "it's"), "echo 'it''s'");
        assert_eq!(one("echo $file", "a,b"), "echo 'a,b'");
    }

    #[test]
    fn 变量按_cmd_引用_没法安全引用的拒绝() {
        let one = |command: &str, value: &str| expand(command, &vars(value), Shell::Cmd);
        assert_eq!(
            one("git switch $branch", "main").unwrap(),
            "git switch main"
        );
        assert_eq!(one("echo $file", "a b&c").unwrap(), "echo \"a b&c\"");
        assert_eq!(one(r#"echo "$file""#, "a&b").unwrap(), "echo \"a&b\"");
        for bad in ["a\"&calc", "%PATH%", "a\nb"] {
            assert!(one("echo $file", bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn 值里的变量名不会被再展开() {
        // 值里写着 `$file`：当成普通文字，不是占位符
        let vars = Vars {
            branch: "$file".into(),
            file: "SECRET".into(),
            ..Default::default()
        };
        for shell in [Shell::Posix, Shell::PowerShell, Shell::Cmd] {
            let out = expand("echo $branch", &vars, shell).unwrap();
            assert!(!out.contains("SECRET"), "{shell:?}: {out}");
        }
    }

    #[test]
    fn 各种值在_posix_和_powershell_里都被单引号括起来() {
        for shell in [Shell::Posix, Shell::PowerShell] {
            for value in NASTY {
                let out = expand("echo $file", &vars(value), shell).unwrap();
                assert!(
                    out.starts_with("echo '") && out.ends_with('\''),
                    "{shell:?} {out}"
                );
            }
        }
    }

    #[test]
    fn 内置的_acp_程序开成对话走通用驱动() {
        let all = builtins();
        for (id, command) in [
            ("qwen", "qwen --acp"),
            ("kimi", "kimi acp"),
            ("copilot", "copilot --acp"),
        ] {
            let preset = all.iter().find(|p| p.id == id).unwrap();
            let program = preset.chat_program().unwrap();
            assert_eq!(program.id, id);
            assert_eq!(program.driver(), Some(Driver::Acp));
            assert!(program.setup.install.is_some(), "{id}");
            assert_eq!(preset.chat_command(), command);
        }
        // 自己的驱动
        let agy = all.iter().find(|p| p.id == "agy").unwrap();
        assert_eq!(agy.chat_program(), Some(Program::AGY));
        assert_eq!(agy.chat_command(), "agy");
    }

    #[test]
    fn 不认得的程序填了_acp_命令才开成对话() {
        let mut preset = builtins().into_iter().find(|p| p.id == "qwen").unwrap();
        preset.command = "X=1 qwen --yolo".into();
        assert_eq!(preset.chat_command(), "X=1 qwen --acp", "照表拼");
        preset.acp = " OPENAI_MODEL=x qwen --acp ".into();
        assert_eq!(preset.chat_command(), "OPENAI_MODEL=x qwen --acp", "照填的");

        preset.command = "devbot".into();
        preset.acp = " ".into();
        assert_eq!(preset.chat_program(), None);
        preset.acp = "devbot --acp".into();
        assert_eq!(preset.chat_program(), Some(Program::ACP));
        assert_eq!(preset.chat_command(), "devbot --acp");
        assert_eq!(
            crate::task::program_args(&preset.acp),
            ["--acp".to_string()]
        );
        assert_eq!(
            crate::task::program_args(r#""C:\a b\kimi.exe" acp --work-dir "x y""#),
            [
                "acp".to_string(),
                "--work-dir".to_string(),
                "x y".to_string()
            ]
        );
        assert!(crate::task::program_args("").is_empty());
    }

    #[test]
    fn 去掉原来的继续参数_别的原样留着() {
        let id = "49fe8e84-b38b-4794-9ba4-5e4da514d632";
        let cases = [
            ("claude", "claude -c", "claude"),
            (
                "claude",
                &format!("claude --model opus --resume {id}") as &str,
                "claude --model opus",
            ),
            (
                "claude",
                "claude --resume --model opus",
                "claude --model opus",
            ),
            (
                "claude",
                r#"claude --settings '{"env":{"A":"B"}}' --continue --effort max"#,
                r#"claude --settings '{"env":{"A":"B"}}' --effort max"#,
            ),
            (
                "claude",
                "CLAUDE_CONFIG_DIR=~/x claude -r",
                "CLAUDE_CONFIG_DIR=~/x claude",
            ),
            (
                "codex",
                "codex resume --last --no-alt-screen",
                "codex --no-alt-screen",
            ),
            (
                "codex",
                &format!("codex resume {id} --no-alt-screen"),
                "codex --no-alt-screen",
            ),
            ("codex", "codex --no-alt-screen", "codex --no-alt-screen"),
            ("opencode", "opencode -c", "opencode"),
            (
                "opencode",
                "opencode --session ses_abc --model x",
                "opencode --model x",
            ),
            ("agy", "agy --conversation=abc -c", "agy"),
        ];
        for (program, command, want) in cases {
            assert_eq!(without_resume(program, command), want, "{command}");
        }
    }
}
