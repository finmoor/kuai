//! 新建终端的预设：开一个终端替人输入的一条命令（Claude Code、Codex，或者自己加的 `npm run dev`）。
//!
//! 存在主机上（[`crate::store::Store::presets`]）：命令是在主机上运行的，装没装、怎么写都
//! 随主机；连着这台主机的电脑、手机看到、改的是同一份。内置的那几个和界面在客户端（fr-ui 的
//! `presets.rs`）；主机上没改过时不存列表，各客户端用自己内置的。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::i18n::{tr, trc};
use crate::lack::{self, Lack};
use crate::ledger::{self, Fields};
use crate::program::{Place as ResumePlace, Program, PromptArg, moved};
use crate::runners::{self, Knot};
use crate::shell::Quote;
use crate::span::Span;
use crate::store::Store;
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
    /// 用在哪几台主机上，各台共用
    #[serde(default, skip_serializing_if = "Span::is_default")]
    pub span: Span,
    /// 在这台的「新建终端」菜单里列出来：由 [`Self::span`]、[`Self::menu_only`] 得出（[`Self::settle`]）
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub shown: bool,
    /// 这台上用不了：缺什么（[`crate::lack`]）。本来要列的才写，写了 [`Self::shown`] 就不列；不存，存的时候换回来
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lack: Option<Lack>,
    /// 还出现在哪些右键菜单里（提交、分支、文件）：命令里可以用 `$sha`、`$branch`、`$file`、`$repo`、
    /// `$remote`，点的时候换成点的那个对象
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<Place>,
    /// 只出现在这些右键菜单里，不在「新建终端」里；[`Self::places`] 空着时不算
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub menu_only: bool,
    /// 从右键菜单运行时不开终端，在后台运行、输出显示在底部的「输出」里
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
    /// 运行的是程序表里的哪家：空着按命令认（[`Program::of_command`]）；填了编号（`claude`）是指定的，
    /// 包装脚本、别名的程序名认不出来时用；[`PROGRAM_NONE`] 是只当命令运行
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub program: String,
    /// 程序的配置目录（程序表的 [`crate::program::Spec::config_env`]：`CLAUDE_CONFIG_DIR`、`CODEX_HOME`）；
    /// 空着用程序默认的。同一个程序、不同的配置目录是不同的登录
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub home: String,
    /// 在运行环境里运行（[`crate::protocol::CAP_RUNNERS`]）；命令要拆得成「变量、程序、参数」
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner: Option<runners::Picked>,
}

/// 移除了几台（机器标识 → 接替它的那台，没有的是空的）：用在哪几台里去掉它们，有接替的换成接替的。返回变没变。
pub fn hand_on(store: &mut Store, removed: &BTreeMap<String, String>, me: &str) -> bool {
    let mut changed = false;
    for preset in store.presets.iter_mut().flatten() {
        for (machine, heir) in removed {
            changed |= preset.span.hand_on(machine, heir);
        }
        preset.settle(me);
    }
    changed
}

impl Preset {
    /// 主机 `me` 上列不列，照 [`Self::span`]。
    pub fn settle(&mut self, me: &str) {
        let on = self.span.on(me) && !self.aside();
        self.lack.take_if(|_| !on);
        self.shown = on && self.lack.is_none();
    }

    /// 这台上缺 `lack`：本来要列的不列。
    fn lacking(&mut self, lack: Option<&Lack>) {
        if let Some(lack) = lack.filter(|_| self.shown) {
            (self.shown, self.lack) = (false, Some(lack.clone()));
        }
    }

    /// 存的写法：只记选没选，不记这会儿缺不缺。
    fn whole(mut self) -> Preset {
        if self.lack.take().is_some() {
            self.shown = true;
        }
        self
    }

    /// 只在右键菜单里。
    pub fn aside(&self) -> bool {
        self.menu_only && !self.places.is_empty()
    }

    /// 改成用在 `span` 这几台；`me` 是看着的这台。
    pub fn put_span(&mut self, span: Span, me: &str) {
        self.span = span;
        self.settle(me);
    }

    /// 带来它的插件不在这台上的内置预设 `id`：只存编号和用在哪几台。
    pub fn absent(id: &str) -> Preset {
        Preset {
            id: id.to_string(),
            name: String::new(),
            command: String::new(),
            resume: String::new(),
            icon: String::new(),
            hue: None,
            span: Span::default(),
            shown: true,
            lack: None,
            places: Vec::new(),
            menu_only: false,
            background: false,
            program: String::new(),
            home: String::new(),
            runner: None,
        }
    }

    /// 运行的是程序表里的哪家：指定了的照指定的，没指定的按命令认。都不是的是 None。
    pub fn program(&self) -> Option<Program> {
        match self.program.trim() {
            PROGRAM_NONE => None,
            id => Program::by_id(id)
                .filter(|program| *program != Program::OTHER)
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

    /// 「继续上次的对话」在主机 `host` 上运行的命令（同 [`Self::run`] 加了前面那一段）：填了的照填的，空着的照
    /// 那台上的程序表得出（[`default_resume`]）。这个预设没有是 None。
    pub fn run_resume(&self, host: &str) -> Option<String> {
        self.resume_command(host).map(|resume| self.wrap(&resume))
    }

    /// 「继续上次的对话」的命令，不带前面那一段：界面上显示它。
    pub fn resume_command(&self, host: &str) -> Option<String> {
        match self.resume.trim() {
            "" => default_resume(self.program()?.on(host)?, &self.command),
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

    /// 内置的预设（程序表里有的）：内容照程序表，不能改、不能删，只能选用在哪几台、挪位置。
    pub fn builtin(&self) -> bool {
        builtin_of(&self.id).is_some()
    }

    /// 在主机 `host` 上开成对话的话是哪家（有 agent 实现的，见 [`Program::talks_on`]）；别的只能开终端。
    pub fn chat_program(&self, host: &str) -> Option<Program> {
        self.program().filter(|program| program.talks_on(host))
    }

    /// 弹层、按钮上写的程序名：开成对话时内置的那几家写程序的名字（Kuai 驱动的会话不叫「Claude Code」），
    /// 自己起了名字的照写预设名。
    pub fn shown_name(&self, chat: bool) -> String {
        let builtin = || builtin_of(&self.id).is_some_and(|own| own.name == self.name);
        match self.program().filter(|program| program.talks()) {
            Some(program) if chat && builtin() => program.label().to_string(),
            _ => self.name.clone(),
        }
    }

    /// 开对话时交给 kuaid 的命令：整条预设命令（它照 agent 实现的启动计划接上参数）。
    pub fn chat_command(&self) -> String {
        self.run()
    }

    /// 开对话时交给 kuaid 的运行环境（`agent::Open::runner`）：不用的也写明。不写的由 kuaid 照命令去认预设，
    /// 两个预设的命令一样时会认错。
    pub fn chat_runner(&self) -> Option<runners::Picked> {
        Some(self.runner.clone().unwrap_or_default())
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

/// 主机 `host` 上内置的预设：程序表里、那台的插件带来的有内置预设的那几家，按表的先后
/// （[`crate::program::Spec::preset`]）。
pub fn builtins(host: &str) -> Vec<Preset> {
    Program::all_on(host).filter_map(builtin_preset).collect()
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
        span: Span::default(),
        shown: true,
        lack: None,
        places: Vec::new(),
        menu_only: false,
        background: false,
        program: String::new(),
        home: String::new(),
        runner: None,
    })
}

/// 编号是 `id` 的内置预设；哪台主机上都不是内置的是 None。
pub fn builtin_of(id: &str) -> Option<Preset> {
    let id = moved(id);
    (Program::all().find(|program| program.id == id)).and_then(builtin_preset)
}

/// 同 [`builtin_of`]，只算主机 `host` 上的。
pub fn builtin_on(host: &str, id: &str) -> Option<Preset> {
    let id = moved(id);
    (Program::all_on(host).find(|program| program.id == id)).and_then(builtin_preset)
}

/// 存着的内置预设（只有 id 和用在哪几台），带来它的插件不在主机 `host` 上、停用、卸掉了：不列出来，存着，插件
/// 回来时照旧。
fn absent(host: &str, preset: &Preset) -> bool {
    preset.command.is_empty() && builtin_on(host, &preset.id).is_none()
}

/// 主机 `host` 上存的预设 `saved`（没改过是 None）加上内置的，就是界面上列的。
///
/// 内置预设始终都在：内容照程序表（存的只有 id 和用在哪几台，命令那些空着），位置、用在哪几台照存的；
/// 程序表里新增的插在表里它前面那个内置预设后面，默认显示；程序表里的内置预设全关着的（只用自己加的），新增的也
/// 关着。各台主机因此一样，不会因为存得早而少几个；插件带来的只列在装着它的那台上，装上就显示。
///
/// 2.18 以前内置预设能改、能删，存的是整条（命令不空）。那样的一份：改过的变成自己加的预设（id 是
/// `custom-` 加原来的 id，内容不变），内置的那个关掉「显示」，免得出现两个同名的；删掉的加回来，关着。
pub fn arrange(host: &str, saved: Option<&[Preset]>) -> Vec<Preset> {
    let Some(saved) = saved else {
        return builtins(host);
    };
    let mut list = complete(host, saved, is_old(saved));
    list.retain(|preset| !absent(host, preset));
    list
}

/// 2.18 以前存的一份：一个只有 id 的内置预设都没有。
fn is_old(saved: &[Preset]) -> bool {
    !saved.iter().any(|preset| preset.command.is_empty())
}

/// `saved` 加上内置的，[`absent`] 的留着。`old`：是 2.18 以前存的一份（见 [`arrange`]）；不是的，内置预设的内容一律照程序表
/// （给的不算），漏了的补上、照常显示。
fn complete(host: &str, saved: &[Preset], old: bool) -> Vec<Preset> {
    let mut list: Vec<Preset> = Vec::with_capacity(saved.len() + 4);
    for preset in saved {
        let Some(mut builtin) = builtin_on(host, &preset.id) else {
            list.push(preset.clone());
            continue;
        };
        if list.iter().any(|one| one.id == builtin.id) {
            continue;
        }
        (builtin.shown, builtin.span) = (preset.shown, preset.span.clone());
        let edited = old && !preset.command.is_empty() && *preset != builtin;
        if edited {
            let id = format!("{CUSTOM}{}", preset.id);
            if !saved.iter().any(|other| other.id == id) {
                list.push(Preset {
                    id,
                    ..preset.clone()
                });
            }
            (builtin.shown, builtin.span) = (false, Span::none());
        }
        list.push(builtin);
    }
    let all = builtins(host);
    let own = |preset: &&Preset| Program::in_table(&preset.id);
    let closed = list.iter().any(|one| own(&one)) && !list.iter().filter(own).any(|one| one.shown);
    for (order, mut builtin) in all.iter().cloned().enumerate() {
        if list.iter().any(|preset| preset.id == builtin.id) {
            continue;
        }
        if old || (closed && Program::in_table(&builtin.id)) {
            (builtin.shown, builtin.span) = (false, Span::none());
        }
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

/// [`arrange`] 反过来：界面上列的 `list` 存进主机 `host` 的写法。内置的只存 id 和用在哪几台；和内置的全部
/// 一样（一个没加、都显示、先后没动）就不存，是 None。`before`：原来存着的，里面没列出来的（[`absent`]）
/// 接着存在它前面那个后面。
pub fn stored(host: &str, list: &[Preset], before: &[Preset]) -> Option<Vec<Preset>> {
    let list: Vec<Preset> = list.iter().cloned().map(Preset::whole).collect();
    let mut list = complete(host, &list, false);
    for (order, gone) in before.iter().enumerate() {
        if !absent(host, gone) || list.iter().any(|preset| preset.id == gone.id) {
            continue;
        }
        let at = (before[..order].iter().rev())
            .find_map(|before| list.iter().position(|preset| preset.id == before.id))
            .map_or(0, |at| at + 1);
        list.insert(at, gone.clone());
    }
    if list == builtins(host) {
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

/// 在主机 `host` 上接着 `program`（`claude` 这样）的会话 `id` 运行的命令：`command` 是平时启动它的命令，里面原来的
/// 「继续」参数、写着的第一句话先去掉（[`without_resume`]、[`without_first`]），照程序表的
/// [`crate::program::Resume`] 加上会话号。程序表里没写的是 None。归档的「继续」、定时任务的「继续对话」、
/// 休眠的终端恢复都用它。
pub fn resume_command(host: &str, program: &str, command: &str, id: &str) -> Option<String> {
    let program = Program::by_bin(program)?.on(host)?;
    let resume = program.spec().term.resume.as_ref()?;
    let command = without_resume(program, command.trim());
    let command = without_first(program, command.trim());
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
pub fn without_resume(program: Program, command: &str) -> String {
    let Some(resume) = program.spec().term.resume.as_ref() else {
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
    crate::task::drop_words(command, &words, &drop)
}

/// 去掉命令里写着的第一句话（`claude "看看改动"`、`opencode --prompt …`）：开头已经说过，继续时不再说一遍。
/// 直接写在后面的（[`PromptArg::Dashes`]）只认拿得准的：`--` 后面的；紧跟程序、写在最后的一句（带空白、
/// 不是英文），又不是前一个参数的值。
pub fn without_first(program: Program, command: &str) -> String {
    let Some(args) = program.args() else {
        return command.to_string();
    };
    let words = crate::task::word_spans(command);
    let at = crate::task::program_span(command)
        .and_then(|(_, end)| words.iter().position(|(_, word_end, _)| *word_end == end));
    let Some(first) = at.map(|at| at + 1) else {
        return command.to_string();
    };
    // `Bash(git log *)`：允许的工具，不是一句话
    let tool = |word: &str| {
        let name = word.strip_suffix(')').and_then(|word| word.split_once('('));
        name.is_some_and(|(name, _)| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    };
    let sentence =
        |word: &str| (word.contains(char::is_whitespace) || !word.is_ascii()) && !tool(word);
    // 自己就是一个参数、后面不跟值的
    let bare = |word: &str| args.confirm.iter().flatten().any(|flag| *flag == word);
    let mut drop = vec![false; words.len()];
    // 前一个参数还要几个值
    let mut values = 0;
    let mut i = first;
    while let Some((_, _, word)) = words.get(i) {
        let word = word.as_str();
        match args.prompt {
            PromptArg::Dashes if word == "--" => {
                drop[i..].fill(true);
                break;
            }
            PromptArg::Dashes => {
                let placed = i == first || i + 1 == words.len();
                drop[i] = placed && values == 0 && !word.starts_with('-') && sentence(word);
            }
            PromptArg::Equals(flag) | PromptArg::Flag(flag) if word == flag => {
                drop[i] = true;
                if let Some(next) = drop.get_mut(i + 1) {
                    *next = true;
                    i += 1;
                }
            }
            PromptArg::Equals(flag) | PromptArg::Flag(flag) => {
                drop[i] = word.split_once('=').is_some_and(|(name, _)| name == flag);
            }
        }
        values = match word.starts_with('-') {
            true if word.contains('=') || bare(word) => 0,
            true if args.many.contains(&word) => usize::MAX,
            true => 1,
            false => values.saturating_sub(1),
        };
        i += 1;
    }
    crate::task::drop_words(command, &words, &drop)
}

/// 直接给命令开的会话（`kuai session new -- claude …`）恢复、重启时照哪条命令开：写着的第一句话去掉
/// （[`without_first`]）。分不清去干净了没有的（`codex login`、`codex --search "fix it"`）只留下程序，它要写着
/// 路径；没写路径的是 None，照这个程序的预设。
pub fn reopen_command(program: Program, command: &str) -> Option<String> {
    let command = without_first(program, command);
    let words = crate::task::word_spans(&command);
    let (_, end) = crate::task::program_span(&command)?;
    let at = (words.iter()).position(|(_, word_end, _)| *word_end == end)?;
    let mut option = false;
    let sure = words[at + 1..].iter().all(|(_, _, word)| {
        let value = option && word.is_ascii() && !word.contains(char::is_whitespace);
        option = word.starts_with('-') && !word.contains('=');
        value || word.starts_with('-')
    });
    match sure {
        true => Some(command),
        false => (words[at].2.contains(['/', '\\'])).then(|| command[..end].to_string()),
    }
}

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

/// 主机 `host`（它的标识；kuaid 自己用空的，另见 [`resolved_by`]）上现在的预设：存的加上内置的（[`arrange`]），照各台共用的
/// 先后排；这台上用不了的不列。
pub fn resolved(host: &str, store: &crate::store::Store) -> Vec<Preset> {
    resolved_by(host, host, store)
}

/// 同 [`resolved`]；`me` 是这台的标识：程序表里这台的写空的，它报的缺什么照标识找。
pub fn resolved_by(host: &str, me: &str, store: &crate::store::Store) -> Vec<Preset> {
    let mut list = ordered(arrange(host, store.presets.as_deref()), &store.preset_order);
    for preset in &mut list {
        let key = ledger::key(ledger::PRESET, &preset.id);
        preset.lacking(lack::on(store, me, &key, &preset.span));
    }
    // 一家 AI 程序都没装的（刚开始用）照样列着：不然新建会话里只剩终端，不知道能做什么
    if !(list.iter()).any(|preset| preset.shown && preset.program().is_some()) {
        list = list.into_iter().map(Preset::whole).collect();
    }
    list
}

/// 同 [`resolved`]，带来它的插件不在这台上的也在：同步要的是它。
pub fn kept(store: &crate::store::Store) -> Vec<Preset> {
    let list = match store.presets.as_deref() {
        Some(saved) => complete("", saved, is_old(saved)),
        None => builtins(""),
    };
    ordered(list, &store.preset_order)
}

/// 照 `order`（编号）排；没写到的跟在它原来前面那个后面。自己加的没写到，是几台各加各的、刚合到一起：各台手里的先后不一样，
/// 放最后，照编号排。
fn ordered(list: Vec<Preset>, order: &[String]) -> Vec<Preset> {
    if order.is_empty() {
        return list;
    }
    let at = |preset: &Preset| order.iter().position(|id| *id == preset.id);
    let stray = |preset: &Preset| preset.id.starts_with(CUSTOM) && at(preset).is_none();
    let (mut strays, list): (Vec<_>, Vec<_>) = list.into_iter().partition(stray);
    strays.sort_by(|a, b| a.id.cmp(&b.id));
    let mut last = None;
    let mut ranked: Vec<(Option<usize>, Preset)> = (list.into_iter())
        .map(|preset| {
            last = at(&preset).or(last);
            (last, preset)
        })
        .collect();
    ranked.sort_by_key(|(rank, _)| *rank);
    let ranked = ranked.into_iter().map(|(_, preset)| preset);
    ranked.chain(strays).collect()
}

/// 换成 `list` 这一份以后各台共用的先后：别的主机才有的（`before` 里没有、`order` 里写着的）跟在它前面那个后面。
pub fn order_of(list: &[Preset], before: &[Preset], order: &[String]) -> Vec<String> {
    let mut all: Vec<String> = list.iter().map(|preset| preset.id.clone()).collect();
    for (at, id) in order.iter().enumerate() {
        let here = before.iter().any(|preset| preset.id == *id);
        if here || all.contains(id) {
            continue;
        }
        let after = (order[..at].iter().rev())
            .find_map(|before| all.iter().position(|one| one == before))
            .map_or(0, |at| at + 1);
        all.insert(after, id.clone());
    }
    all
}

/// 「默认运行」的那个，在 `list`（[`resolved`]）里：这台上不列它的用列着的头一个；没设的是 None，只开 shell。
pub fn default_in<'a>(list: &'a [Preset], default: &str) -> Option<&'a Preset> {
    let mut shown = list.iter().filter(|preset| preset.shown);
    let first = shown.clone().find(|preset| !preset.background);
    match default.is_empty() {
        true => None,
        false => shown.find(|preset| preset.id == default).or(first),
    }
}

/// 改过预设以后「默认运行」指着谁：`now` 指着的没了，改回只开 shell。原来就没列出来的 `was`（带来它的插件停用着）
/// 留着，插件回来时照旧。
pub fn settle_default(before: &[Preset], after: &[Preset], was: &str, now: &mut String) {
    let listed = |list: &[Preset], id: &str| list.iter().any(|preset| preset.id == id);
    if !listed(after, now) && (now != was || listed(before, was)) {
        now.clear();
    }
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

/// 命令 `line`、「继续上次的对话」的命令 `resume` 里放不进运行环境的（[`runners::parts`]）：是哪一条、为什么。
/// `windows` 是主机跑的系统。
pub fn knot(line: &str, resume: Option<&str>, windows: bool) -> Option<(String, Knot)> {
    let check = |line: &str, whose: &str| {
        let knot = runners::parts(line, "~", windows).err()?;
        Some((whose.to_string(), knot))
    };
    check(line, trc("句首", "命令")).or_else(|| check(resume?, tr("「继续上次的对话」中的命令")))
}

/// 选了运行环境的，两条命令放不放得进去（[`knot`]）；在后台运行的不经终端，也不经运行环境。各端存之前查一遍，
/// 返回原因。`host`、`windows`：预设在哪台主机上，它是不是 Windows。
pub fn check_runner(preset: &Preset, host: &str, windows: bool) -> Result<(), String> {
    if runners::chosen(None, preset.runner.as_ref()).is_none() {
        return Ok(());
    }
    if preset.background {
        return Err(tr("在后台运行的命令只能在主机上运行。").to_string());
    }
    match knot(&preset.run(), preset.run_resume(host).as_deref(), windows) {
        Some((whose, knot)) => Err(knot.refused(&whose)),
        None => Ok(()),
    }
}

impl Preset {
    /// 同步到别的主机的几个字段（[`crate::ledger`]）：编号在键里，空着的不写。在主目录 `home` 下的配置目录写成
    /// `~/…`，各台用自己的主目录。`windows`：这台是不是 Windows。内置的只有用在哪几台：内容各台照自己的程序表。
    pub fn fields(&self, home: &str, windows: bool) -> Fields {
        let mut spanned = Fields::new();
        if !self.id.starts_with(CUSTOM) {
            self.span.put(&mut spanned);
            return spanned;
        }
        self.span.settled().put(&mut spanned);
        let mut whole = match serde_json::to_value(self) {
            Ok(Value::Object(map)) => map,
            _ => return Fields::new(),
        };
        whole.remove("id");
        whole.remove("shown");
        whole.remove("span");
        whole.insert("home".into(), shared_home(&self.home, home, windows).into());
        (whole.into_iter())
            .filter(|(_, value)| match value {
                Value::Null | Value::Bool(false) => false,
                Value::String(text) => !text.is_empty(),
                Value::Array(list) => !list.is_empty(),
                _ => true,
            })
            .chain(spanned)
            .collect()
    }

    /// [`Self::fields`] 反过来，只管自己加的；在主机 `me` 上列不列照用在哪几台算。`now` 是本机现在的那个：配置目录指的是
    /// 同一处就留着它的写法。
    pub fn of_fields(
        id: &str,
        fields: &Fields,
        now: Option<&Preset>,
        me: &str,
        (home, windows): (&str, bool),
    ) -> Result<Preset, String> {
        let mut fields = fields.clone();
        let span = Span::take(&mut fields);
        let mut whole: serde_json::Map<String, Value> = fields.into_iter().collect();
        whole.insert("id".into(), id.into());
        for name in ["name", "command"] {
            whole.entry(name).or_insert_with(|| "".into());
        }
        let mut made: Preset =
            serde_json::from_value(Value::Object(whole)).map_err(|err| err.to_string())?;
        made.put_span(span, me);
        if let Some(now) = now
            && shared_home(&now.home, home, windows) == made.home
        {
            made.home = now.home.clone();
        }
        check(&made)?;
        Ok(made)
    }
}

fn shared_home(path: &str, home: &str, windows: bool) -> String {
    let path = crate::dir::tilde(path.trim(), home, windows);
    match path.starts_with('~') && windows {
        true => path.replace('\\', "/"),
        false => path,
    }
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
    let command = without_resume(program, command.trim());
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
            // 转义符后面那个字符是字面的，不改变引号状态（单引号里没有转义）
            if quote != Some('\'') && shell.def().quote.escape() == Some(c) {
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
                (None, '\'') if shell.def().quote != Quote::Cmd => quote = Some(c),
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
    let style = shell.def().quote;
    let written = match quote {
        Some(open) => style.inside(value, open),
        // 命令提示符里不加引号也会展开、截断的那几个字不在 `safe` 里
        None if safe => Some(value.to_string()),
        None => style.word(value),
    };
    written.ok_or_else(|| match style {
        Quote::Cmd => tf!(
            "命令提示符无法安全引用 ${name} 中的引号、百分号或换行，已取消运行。",
            name = name
        ),
        _ => tf!(
            "无法在此 shell 中安全引用 ${name}。请去掉命令中它两侧的引号后重试。",
            name = name
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 继续命令_环境变量和带引号的路径不拆开_原来的继续参数换掉() {
        let id = "0199a2b3-c4d5";
        assert_eq!(
            resume_command(
                "",
                "codex",
                "CODEX_HOME=~/.codex2 codex --no-alt-screen",
                id
            )
            .unwrap(),
            format!("CODEX_HOME=~/.codex2 codex resume {id} --no-alt-screen")
        );
        assert_eq!(
            resume_command("", "codex", r#""C:\Program Files\codex.cmd" -m gpt"#, id).unwrap(),
            format!(r#""C:\Program Files\codex.cmd" resume {id} -m gpt"#)
        );
        // 预设里本来带着继续参数：换成这个会话号，不叠加
        assert_eq!(
            resume_command("", "codex", "codex resume --last --no-alt-screen", id).unwrap(),
            format!("codex resume {id} --no-alt-screen")
        );
        assert_eq!(
            resume_command("", "claude", "claude -c --model opus", id).unwrap(),
            format!("claude --model opus --resume {id}")
        );
        assert_eq!(
            resume_command("", "opencode", "opencode --session abc", id).unwrap(),
            format!("opencode --session {id}")
        );
    }

    #[test]
    fn 继续时不再说一遍命令里写着的第一句话() {
        let id = "0199a2b3-c4d5";
        let claude =
            |rest: &str| resume_command("", "claude", &format!("claude{rest}"), id).unwrap();
        let bare = format!("claude --resume {id}");
        for said in [
            r#" "修 登录的 bug""#,
            " 继续做",
            r#" -c "接着 做""#,
            r#" -- "- 列表" 第二段"#,
        ] {
            assert_eq!(claude(said), bare, "{said}");
        }
        let skip = "claude --dangerously-skip-permissions";
        assert_eq!(
            claude(r#" --dangerously-skip-permissions "fix the bug""#),
            format!("{skip} --resume {id}")
        );
        assert_eq!(
            claude(r#" --model opus "fix the bug""#),
            format!("claude --model opus --resume {id}")
        );
        // 是参数的值、允许的工具、一个英文词的不动
        for kept in [
            r#" --append-system-prompt "说 中文""#,
            r#" --allowedTools "Bash(git log *)" "Bash(git diff *)""#,
            r#" --add-dir "D:\my docs" "D:\资料" "D:\文档""#,
            " fake-claude --settings x.json",
        ] {
            assert_eq!(claude(kept), format!("claude{kept} --resume {id}"));
        }
        // 值是写在等号后面的、换了别的参数以后，又是一句话了
        for (said, left) in [
            (r#" --add-dir=docs "修 登录""#, " --add-dir=docs"),
            (
                r#" --add-dir a b --model opus "修 登录""#,
                " --add-dir a b --model opus",
            ),
        ] {
            assert_eq!(
                claude(said),
                format!("claude{left} --resume {id}"),
                "{said}"
            );
        }
        let images = r#"codex -i "1 a.png" "2 b.png""#;
        assert_eq!(
            resume_command("", "codex", images, id).unwrap(),
            images.replacen("codex", &format!("codex resume {id}"), 1)
        );
        assert_eq!(
            resume_command("", "codex", r#"codex --no-alt-screen "fix it""#, id).unwrap(),
            format!(r#"codex resume {id} --no-alt-screen "fix it""#),
            "不知道前一个参数带不带值的留着"
        );
        assert_eq!(
            resume_command("", "opencode", r#"opencode ./web --prompt "看 看""#, id).unwrap(),
            format!("opencode ./web --session {id}")
        );
        assert_eq!(
            resume_command("", "opencode", r#"opencode --prompt="看 看" ./web"#, id).unwrap(),
            format!("opencode ./web --session {id}")
        );
    }

    #[test]
    fn 直接给命令开的_照什么命令恢复() {
        let claude = |command: &str| reopen_command(Program::CLAUDE, command);
        for kept in [
            "claude",
            "CLAUDE_CONFIG_DIR=~/b claude --model opus --verbose",
            r"C:\bin\claude.exe --permission-mode=plan",
        ] {
            assert_eq!(claude(kept).as_deref(), Some(kept));
        }
        let said = claude(r#"claude --dangerously-skip-permissions "fix the bug""#);
        assert_eq!(
            said.as_deref(),
            Some("claude --dangerously-skip-permissions")
        );
        // 子命令、分不清是不是参数的值的
        for unsure in [
            "claude mcp list",
            "claude hello",
            r#"claude --verbose "fix it""#,
        ] {
            assert_eq!(claude(unsure), None, "{unsure}");
        }
        let pathed = claude(r#""C:/my bin/claude.exe" fake-claude --settings a.json"#);
        assert_eq!(pathed.as_deref(), Some(r#""C:/my bin/claude.exe""#));
        assert_eq!(reopen_command(Program::CODEX, "codex login"), None);
    }

    fn preset(id: &str, name: &str, command: &str) -> Preset {
        Preset {
            id: id.into(),
            name: name.into(),
            command: command.into(),
            resume: String::new(),
            icon: String::new(),
            hue: None,
            span: Span::default(),
            shown: true,
            lack: None,
            places: Vec::new(),
            menu_only: false,
            background: false,
            program: String::new(),
            home: String::new(),
            runner: None,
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
            second.run_resume("").unwrap(),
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
        assert_eq!(wrapped.chat_program(""), None);
        assert_eq!(
            (wrapped.run(), wrapped.run_resume("")),
            ("claude-work".into(), None)
        );
        wrapped.program = "claude".into();
        wrapped.home = r"C:\Users\a b\.claude-work".into();
        assert_eq!(wrapped.program(), Some(Program::CLAUDE));
        assert_eq!(wrapped.chat_program(""), Some(Program::CLAUDE));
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
            wrapped.run_resume("").unwrap(),
            r#"KUAI_PROGRAM=claude CLAUDE_CONFIG_DIR="C:\Users\a b\.claude-work" claude-work -c"#
        );
        // 填了「继续」的照填的
        wrapped.resume = "claude-work --continue".into();
        assert!(
            wrapped
                .run_resume("")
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
            team.resume_command("").unwrap(),
            "cx-team resume --last --no-alt-screen"
        );
        // 没有配置目录变量的程序：填了也不带
        let mut open = preset("custom-4", "OpenCode", "opencode");
        open.home = "~/x".into();
        assert_eq!((open.home_env(), open.run()), (None, "opencode".into()));
        assert_eq!(open.resume_command("").unwrap(), "opencode -c");
        // 指定「无」：认得出的命令也只当命令运行
        let mut plain = preset("custom-5", "claude", "claude");
        plain.program = "none".into();
        plain.home = "~/x".into();
        assert_eq!(plain.program(), None);
        assert_eq!(plain.run(), "KUAI_PROGRAM=none claude");
        assert_eq!(Program::of_command(&plain.run()), None);
        assert_eq!(program_of(&plain.run()), "claude");
        assert_eq!(plain.run_resume(""), None);
        // 不认得的编号（更新的版本加的）：按命令认
        plain.program = "future-tool".into();
        assert_eq!(plain.program(), Some(Program::CLAUDE));
        assert_eq!(
            Program::of_command("KUAI_PROGRAM=future-tool codex"),
            Some(Program::CODEX)
        );
        // 只在终端里用的内置程序留空也有「继续」
        assert_eq!(
            default_resume(Program::PI, "pi-x --model a").unwrap(),
            "pi-x --model a -c"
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
        let all = builtins("");
        assert!(all.iter().all(Preset::builtin) && all.len() == 5);
        assert_eq!(arrange("", None), all);
        let stored = |list: &[Preset]| stored("", list, &[]);
        let arrange = |saved: Option<&[Preset]>| arrange("", saved);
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
        // 内置的全关着：新增的也关着
        fewer
            .iter_mut()
            .filter(|p| p.builtin())
            .for_each(|p| p.shown = false);
        let back = arrange(Some(&fewer));
        assert!(back.iter().all(|p| p.shown != p.builtin()));
        assert_eq!(back.iter().filter(|p| p.builtin()).count(), all.len());
        // 只剩自己加的也算新的一份吗？不算：一个内置的都没存是以前的写法，见下一条
    }

    #[test]
    fn 先后各台共用_别的主机才有的留着位置() {
        let ids = |list: &[Preset]| -> Vec<String> { list.iter().map(|p| p.id.clone()).collect() };
        let all = ["a", "b", "c", "d"].map(|id| preset(&format!("custom-{id}"), id, id));
        let order = ["custom-c", "acme/pi", "custom-a"].map(String::from);
        // 自己加的没写到：在最后，照编号，和手里的先后无关
        let now = ordered(all.to_vec(), &order);
        assert_eq!(ids(&now), ["custom-c", "custom-a", "custom-b", "custom-d"]);
        let mut other = all.to_vec();
        other.reverse();
        assert_eq!(ids(&ordered(other, &order)), ids(&now));
        // 别的没写到：跟在原来前面那个后面
        let mut more = all.to_vec();
        more.insert(3, preset("acme/new", "new", "new"));
        assert_eq!(ids(&ordered(more, &order))[..2], ["custom-c", "acme/new"]);
        assert_eq!(ids(&ordered(all.to_vec(), &[])), ids(&all));
        // 删了 a：别的主机才有的还在 c 后面
        let left = vec![all[3].clone(), all[2].clone()];
        assert_eq!(
            order_of(&left, &all, &order),
            ["custom-d", "custom-c", "acme/pi"]
        );
        // 默认的在这台上不列：用头一个
        let mut list = all.to_vec();
        list[1].shown = false;
        let of = |default: &str| default_in(&list, default).map(|preset| preset.name.as_str());
        assert_eq!(
            (of("custom-c"), of("custom-b"), of("")),
            (Some("c"), Some("a"), None)
        );
    }

    #[test]
    fn 这台上用不了的不列_存的时候照选的存() {
        use crate::lack::{Lack, Why};
        let mut store = Store::default();
        let lack = Lack::new(Why::Program, "Codex");
        let key = ledger::key(ledger::PRESET, "codex");
        let member = crate::replica::Member {
            lacks: [(key, lack.clone())].into(),
            ..Default::default()
        };
        store.replica.members.insert("me".into(), member.clone());
        let codex = |list: &[Preset]| list.iter().find(|p| p.id == "codex").cloned().unwrap();
        let list = resolved("me", &store);
        assert_eq!((codex(&list).shown, codex(&list).lack), (false, Some(lack)));
        assert!(codex(&resolved("other", &store)).shown);
        // 原样存回去：和没改过一样
        assert_eq!(stored("me", &list, &[]), None);
        // 关掉了再存：缺不缺都不列
        let mut off = list.clone();
        let at = off.iter().position(|p| p.id == "codex").unwrap();
        off[at].put_span(Span::none(), "me");
        let kept = stored("me", &off, &[]).unwrap();
        assert!(!codex(&kept).shown && codex(&kept).lack.is_none());
        // 配置目录没登录过：别的主机上登录过才不列
        let login = crate::replica::Member {
            lacks: [(
                ledger::key(ledger::PRESET, "codex"),
                Lack::new(Why::Login, "~/a"),
            )]
            .into(),
            ..member.clone()
        };
        (store.replica.members).insert("me".into(), login.clone());
        assert!(codex(&resolved("me", &store)).shown);
        (store.replica.members).insert("other".into(), login);
        assert!(codex(&resolved("me", &store)).shown);
        (store.replica.members).insert("other".into(), Default::default());
        assert!(!codex(&resolved("me", &store)).shown);
        // 一家都没装：照样列着
        let all = builtins("").into_iter().filter(|p| p.program().is_some());
        let lacks = all.map(|p| {
            let lack = Lack::new(Why::Program, p.name.clone());
            (ledger::key(ledger::PRESET, &p.id), lack)
        });
        let none = crate::replica::Member {
            lacks: lacks.collect(),
            ..member
        };
        store.replica.members.insert("me".into(), none);
        assert!(codex(&resolved("me", &store)).shown);
    }

    #[test]
    fn 插件带来的内置预设_插件停用时不列_回来时照旧() {
        let pi = crate::program::Defined {
            id: "pi-official/pi".into(),
            name: "pi".into(),
            bins: vec!["pi-preset".into()],
            resume: Some(crate::program::ResumeDef {
                last: "-c".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let tell = |extra: &[crate::program::Defined]| {
            let hosted = crate::program::Hosted {
                extra: extra.to_vec(),
                ..Default::default()
            };
            crate::program::hosted("host-preset", &hosted);
        };
        let builtins = || builtins("host-preset");
        let stored = |list: &[Preset], before: &[Preset]| stored("host-preset", list, before);
        let arrange = |saved: Option<&[Preset]>| arrange("host-preset", saved);
        tell(std::slice::from_ref(&pi));
        let mut list = builtins();
        let at = list.iter().position(|p| p.id == pi.id).unwrap();
        let resume = list[at].run_resume("host-preset");
        assert_eq!(resume.as_deref(), Some("pi-preset -c"));
        let mut moved = list.remove(at);
        moved.shown = false;
        list.insert(1, moved);
        let saved = stored(&list, &[]).unwrap();
        assert_eq!(arrange(Some(&saved)), list);
        // 停用了：不列（没有名字、命令的一行），改别的时接着存着
        tell(&[]);
        let mut fewer = arrange(Some(&saved));
        assert_eq!(fewer.len(), list.len() - 1);
        assert!(fewer.iter().all(|p| !p.command.is_empty()));
        fewer[0].shown = false;
        let after = stored(&fewer, &saved).unwrap();
        assert_eq!(after[1].id, pi.id);
        // 界面连着的别的主机有这个插件：它发来的那一行也照存
        assert_eq!(stored(&saved, &[]).unwrap(), saved);
        // 恢复成内置的样子就都不存
        assert_eq!(stored(&builtins(), &[]), None);
        // 没有这个插件的主机上不列
        assert!(super::builtins("elsewhere").iter().all(|p| p.id != pi.id));
        // 「默认运行」指着它：改别的时留着；指着的刚删掉、改成别的不在的，改回只开 shell
        let settled = |before: &[Preset], after: &[Preset], was: &str, now: &str| {
            let mut now = now.to_string();
            settle_default(before, after, was, &mut now);
            now
        };
        assert_eq!(settled(&fewer, &fewer, &pi.id, &pi.id), pi.id);
        assert_eq!(settled(&fewer, &fewer[1..], &fewer[0].id, &fewer[0].id), "");
        assert_eq!(settled(&fewer, &fewer, &pi.id, "claude"), "claude");
        assert_eq!(settled(&fewer, &fewer, "claude", &pi.id), "");
        tell(std::slice::from_ref(&pi));
        list[0].shown = false;
        assert_eq!(arrange(Some(&after)), list);
        // 内置的全关着以后才装的：照常显示
        let mut closed = super::builtins("");
        closed.iter_mut().for_each(|p| p.shown = false);
        let shown: Vec<Preset> = arrange(Some(&super::stored("", &closed, &[]).unwrap()))
            .into_iter()
            .filter(|p| p.shown)
            .collect();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].id, pi.id);
    }

    #[test]
    fn 以前存的整条内置预设_改过的变成自己的_删掉的加回来关着() {
        let all = builtins("");
        let stored = |list: &[Preset], before: &[Preset]| stored("", list, before);
        let arrange = |saved: Option<&[Preset]>| arrange("", saved);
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
        let saved = stored(&list, &old).unwrap();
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
    fn 插件带来的_shell_里_引号里会展开的值不收() {
        let nu = crate::shell::tests::install(crate::shell::tests::nu());
        let vars = |branch: &str| Vars {
            branch: branch.into(),
            ..Vars::default()
        };
        let one = |command: &str, value: &str| expand(command, &vars(value), nu);
        assert_eq!(one("git log $branch", "main").unwrap(), "git log main");
        assert_eq!(one("git log $branch", "a(b)").unwrap(), "git log 'a(b)'");
        assert_eq!(one("git log $branch", "a'b").unwrap(), "git log \"a'b\"");
        assert_eq!(
            one("echo 'on $branch'", "feat/x").unwrap(),
            "echo 'on feat/x'"
        );
        assert!(one("echo $\"on $branch\"", "a(rm x)").is_err());
        // 自己的变量留着；反斜杠在单引号外面才是转义
        assert_eq!(
            one(r"echo $env.X 'C:\' $branch", "a b").unwrap(),
            r"echo $env.X 'C:\' 'a b'"
        );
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
    fn 有_agent_实现的才开成对话() {
        let all = builtins("");
        for id in ["claude", "codex", "opencode"] {
            let preset = all.iter().find(|p| p.id == id).unwrap();
            assert_eq!(preset.chat_program("").map(|program| program.id), Some(id));
            assert_eq!(preset.chat_command(), preset.run());
        }
        for id in ["agy", "pi"] {
            let preset = all.iter().find(|p| p.id == id).unwrap();
            assert_eq!(preset.chat_program(""), None, "{id}");
            assert!(preset.program().is_some(), "{id}");
        }
    }

    /// 同步的字段变了（这里编不过、或者对不上），`sync.exchange` 的名字跟着换：见 `ledger::KINDS`。
    #[test]
    fn 同步的字段_主目录下的配置目录各台用自己的() {
        let whole = Preset {
            id: "custom-abc123".into(),
            name: "副号".into(),
            command: "claude-f".into(),
            resume: "claude-f -c".into(),
            icon: "claude".into(),
            hue: Some(2),
            span: Span::only(["m2".into()]),
            shown: false,
            lack: None,
            places: vec![Place::Commit],
            menu_only: false,
            background: true,
            program: "claude".into(),
            home: r"C:\Users\me\.claude-f".into(),
            runner: Some(runners::Picked {
                runner: "docker/container".into(),
                values: Default::default(),
                label: "node".into(),
            }),
        };
        let fields = whole.fields(r"C:\Users\me", true);
        let names = [
            "background",
            "command",
            "home",
            "hosts",
            "hue",
            "icon",
            "name",
            "places",
            "program",
            "resume",
            "runner",
        ];
        assert_eq!(fields.keys().collect::<Vec<_>>(), names);
        assert_eq!(fields["home"], "~/.claude-f");

        let back = |now: Option<&Preset>, home: &str, windows| {
            let me = if windows { "m1" } else { "m2" };
            Preset::of_fields(&whole.id, &fields, now, me, (home, windows)).unwrap()
        };
        // 别的主机上：用在它上面的列出来，配置目录在它自己的主目录下
        let there = back(None, "/home/me", false);
        assert_eq!((there.shown, there.home.as_str()), (true, "~/.claude-f"));
        assert_eq!(there.fields("/home/me", false), fields);
        // 本机的配置目录的写法不动
        assert_eq!(back(Some(&whole), r"c:\users\ME", true), whole);

        let plain = Preset {
            icon: String::new(),
            ..preset("custom-1", "a", "npm run dev")
        };
        let fields = plain.fields("/home/me", false);
        // 没选过用在哪几台的写明是所有主机
        assert_eq!(
            fields.keys().collect::<Vec<_>>(),
            ["command", "hosts", "name"]
        );
        let of = |fields: &Fields| Preset::of_fields("custom-1", fields, None, "m", ("/", false));
        let every = Preset {
            span: Span::every(),
            ..plain
        };
        assert_eq!(of(&fields), Ok(every));
        let nameless = Fields::from([("command".to_string(), "x".into())]);
        assert!(of(&nameless).is_err() && of(&Fields::new()).is_err());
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
            assert_eq!(
                without_resume(Program::by_bin(program).unwrap(), command),
                want,
                "{command}"
            );
        }
    }
}
